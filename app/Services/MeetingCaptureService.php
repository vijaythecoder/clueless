<?php

namespace App\Services;

use App\Data\MeetingCaptureStartData;
use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Exceptions\AmbiguousRecallCreateException;
use App\Exceptions\RecallApiException;
use App\Jobs\AnalyzeRecallCapture;
use App\Models\ConversationSession;
use App\Models\MeetingCaptureSession;
use App\Rules\TeamsMeetingUrl;
use App\Services\Recall\RecallCaptureProvider;
use App\Services\Recall\RecallCredentialService;
use Carbon\Exceptions\InvalidFormatException;
use DateTimeInterface;
use Illuminate\Contracts\Cache\LockTimeoutException;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\QueryException;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\Date;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Validator;
use Throwable;

final class MeetingCaptureService
{
    private const UNCONFIRMED_RECALL_CREATE = 'recall_create_ambiguous';

    public function __construct(
        private readonly RecallCredentialService $credentials,
        private readonly RecallCaptureProvider $recallProvider,
        private readonly ConversationPersistenceService $conversationPersistence,
    ) {}

    /**
     * @param  array{
     *     provider: string,
     *     meeting_url?: string|null,
     *     idempotency_key: string,
     *     template_used?: string|null,
     *     customer_name?: string|null,
     *     customer_company?: string|null
     * }  $attributes
     * @return array{capture: MeetingCaptureSession, created: bool}
     */
    public function startWithConversation(array $attributes): array
    {
        $provider = MeetingProvider::from($attributes['provider']);
        $meetingUrl = $provider === MeetingProvider::Recall
            ? $this->canonicalMeetingUrl($attributes['meeting_url'] ?? null)
            : null;
        $meetingUrlHash = $meetingUrl === null ? null : hash('sha256', $meetingUrl);
        [$capture, $created] = $this->reserveConversationCapture($attributes, $provider, $meetingUrlHash);

        // A fresh request may reuse the link of a call whose final webhook never arrived.
        if ($capture->status === MeetingCaptureStatus::Stopping && $capture->idempotency_key !== $attributes['idempotency_key']) {
            $this->reconcileStoppingRecallCapture($capture);
            [$capture, $created] = $this->reserveConversationCapture($attributes, $provider, $meetingUrlHash);

            if ($capture->status === MeetingCaptureStatus::Stopping && $capture->idempotency_key !== $attributes['idempotency_key']) {
                throw $this->recallCaptureStopping();
            }
        }

        // Provider requests happen after releasing the meeting lock. They use the original capture's key.
        $capture = $created && $meetingUrl !== null
            ? $this->startRecall($capture->conversation, $meetingUrl, $capture->idempotency_key)
            : $this->resumeExistingCapture($capture, $provider, $meetingUrl);

        return ['capture' => $capture, 'created' => $created];
    }

    /** @return array{MeetingCaptureSession, bool} */
    private function reserveConversationCapture(array $attributes, MeetingProvider $provider, ?string $meetingUrlHash): array
    {
        $reserve = fn (): array => $this->findOrCreateConversationCapture($attributes, $provider, $meetingUrlHash);

        try {
            return $meetingUrlHash === null
                ? $reserve()
                : Cache::lock("recall-meeting-capture:{$meetingUrlHash}", 30)->block(5, $reserve);
        } catch (LockTimeoutException) {
            throw new RecallApiException('Recall bot creation is busy. Please retry.', 'recall_create_busy');
        }
    }

    private function reconcileStoppingRecallCapture(MeetingCaptureSession $capture): void
    {
        $capture->refresh();
        if ($this->isTerminal($capture->status) || $this->finishUnsentRecallCapture($capture)) {
            return;
        }

        $this->ensureRecallIsConfigured();
        $fingerprint = $this->credentials->fingerprint();
        $botId = $capture->provider_bot_id;

        try {
            if ($botId === null) {
                $match = $this->recallProvider->findExisting($capture->idempotency_key);
                $matchedId = $match['id'] ?? null;
                if (! is_string($matchedId) || $matchedId === '') {
                    throw new AmbiguousRecallCreateException;
                }

                $botId = $matchedId;
                $this->openRecallCapture($capture)->whereNull('provider_bot_id')->update([
                    'provider_bot_id' => $botId,
                    'recall_create_reserved' => true,
                    'recall_credential_fingerprint' => null,
                ]);
                if ($this->isTerminal($capture->refresh()->status)) {
                    return;
                }
                if ($capture->provider_bot_id !== $botId) {
                    throw $this->recallCaptureUnverified();
                }
            }

            $bot = $this->recallProvider->retrieve($botId);
        } catch (RecallApiException|ConnectionException $exception) {
            $this->handleRecallLookupFailure($capture, $botId, $fingerprint, $exception);

            return;
        }

        if (($bot['id'] ?? null) !== $botId) {
            throw $this->recallCaptureUnverified();
        }

        $this->openRecallCapture($capture)->where('provider_bot_id', $botId)->update([
            'recall_credential_fingerprint' => $fingerprint,
        ]);

        $changes = collect($bot['status_changes'] ?? []);
        $terminalChange = $changes->firstWhere('code', 'fatal')
            ?? $changes->firstWhere('code', 'call_ended')
            ?? $changes->firstWhere('code', 'done');
        $code = $terminalChange['code'] ?? null;
        if ($code === null) {
            if ($this->isTerminal($capture->refresh()->status)) {
                return;
            }

            // Permission denial can leave the bot in the call. Retry the old stop, then wait for confirmation.
            try {
                $this->recallProvider->stop($botId);
            } catch (RecallApiException|ConnectionException $exception) {
                $this->handleRecallLookupFailure($capture, $botId, $fingerprint, $exception);

                return;
            }

            if (! $this->isTerminal($capture->refresh()->status)) {
                throw $this->recallCaptureStopping();
            }

            return;
        }

        $reportedAt = $terminalChange['created_at'] ?? null;
        try {
            $endedAt = is_string($reportedAt) ? Date::parse($reportedAt) : now();
        } catch (InvalidFormatException) {
            $endedAt = now();
        }

        $this->finishRecallCapture(
            $capture,
            $this->openRecallCapture($capture)->where('provider_bot_id', $botId),
            $this->mapStatus($code, MeetingCaptureStatus::Stopping),
            $endedAt,
            $this->terminalCreateFailure($code),
        );
    }

    private function handleRecallLookupFailure(
        MeetingCaptureSession $capture,
        ?string $botId,
        string $fingerprint,
        RecallApiException|ConnectionException $exception,
    ): void {
        if ($this->isTerminal($capture->refresh()->status)) {
            return;
        }

        if ($exception instanceof ConnectionException) {
            throw $this->recallCaptureUnverified();
        }

        if ($exception->safeCode() !== 'recall_http_404') {
            throw $exception;
        }

        // A different account or region can hide a still-live bot behind a 404.
        if ($botId === null
            || $capture->recall_credential_fingerprint !== $fingerprint
            || $this->credentials->fingerprint() !== $fingerprint) {
            throw $this->recallCaptureUnverified();
        }

        $this->finishRecallCapture(
            $capture,
            $this->openRecallCapture($capture)->where('provider_bot_id', $botId),
            MeetingCaptureStatus::Ended,
            now(),
        );
    }

    private function finishUnsentRecallCapture(MeetingCaptureSession $capture): bool
    {
        return $this->finishRecallCapture(
            $capture,
            $this->openRecallCapture($capture)->whereNull('provider_bot_id')->where('recall_create_reserved', false),
            MeetingCaptureStatus::Ended,
            now(),
        );
    }

    /** @return Builder<MeetingCaptureSession> */
    private function openRecallCapture(MeetingCaptureSession $capture): Builder
    {
        return MeetingCaptureSession::query()
            ->whereKey($capture->id)
            ->where('provider', MeetingProvider::Recall->value)
            ->whereNotIn('status', [MeetingCaptureStatus::Ended->value, MeetingCaptureStatus::Failed->value]);
    }

    /**
     * @param  Builder<MeetingCaptureSession>  $query
     * @param  array{code: string, message: string}|null  $failure
     */
    private function finishRecallCapture(
        MeetingCaptureSession $capture,
        Builder $query,
        MeetingCaptureStatus $status,
        DateTimeInterface $endedAt,
        ?array $failure = null,
    ): bool {
        return DB::transaction(function () use ($capture, $query, $status, $endedAt, $failure): bool {
            $changed = $query->update([
                'status' => $status->value,
                'ended_at' => $endedAt,
                'failure_code' => $failure['code'] ?? null,
                'failure_message' => $failure['message'] ?? null,
            ]);

            if ($changed === 1 && $status === MeetingCaptureStatus::Ended) {
                $this->conversationPersistence->finalizeFromCapture($capture->refresh());

                if (config('openai.recall_analysis.driver') === 'responses') {
                    AnalyzeRecallCapture::dispatch($capture->id);
                }
            }

            return $changed === 1;
        });
    }

    private function recallCaptureUnverified(): RecallApiException
    {
        return new RecallApiException('Recall could not verify the previous bot.', 'recall_capture_unverified');
    }

    private function recallCaptureStopping(): RecallApiException
    {
        return new RecallApiException('The previous Teams capture is still stopping.', 'recall_capture_stopping');
    }

    /** @return array{MeetingCaptureSession, bool} */
    private function findOrCreateConversationCapture(array $attributes, MeetingProvider $provider, ?string $meetingUrlHash): array
    {
        $idempotencyKey = $attributes['idempotency_key'];
        $byIdempotencyKey = MeetingCaptureSession::query()->where('idempotency_key', $idempotencyKey);
        $existing = $byIdempotencyKey->first();

        if ($existing === null && $meetingUrlHash !== null) {
            // A new desktop invocation can have a new key while the same Teams meeting is still open.
            $existing = MeetingCaptureSession::query()
                ->where('provider', MeetingProvider::Recall->value)
                ->where('meeting_url_hash', $meetingUrlHash)
                ->whereNotIn('status', [MeetingCaptureStatus::Ended->value, MeetingCaptureStatus::Failed->value])
                ->latest()
                ->orderByDesc('id')
                ->first();
        }

        if ($existing !== null) {
            return [$existing, false];
        }

        if ($provider === MeetingProvider::Recall) {
            $this->ensureRecallCaptureIsReady();
        }

        try {
            $capture = DB::transaction(function () use ($attributes, $provider, $idempotencyKey, $meetingUrlHash): MeetingCaptureSession {
                $conversation = ConversationSession::query()->create([
                    'user_id' => null,
                    'started_at' => now(),
                    'template_used' => $attributes['template_used'] ?? null,
                    'customer_name' => $attributes['customer_name'] ?? null,
                    'customer_company' => $attributes['customer_company'] ?? null,
                ]);

                return MeetingCaptureSession::query()->create([
                    'conversation_session_id' => $conversation->id,
                    'provider' => $provider,
                    'platform' => $provider === MeetingProvider::Recall ? 'teams' : 'local',
                    'status' => $provider === MeetingProvider::Recall
                        ? MeetingCaptureStatus::Creating
                        : MeetingCaptureStatus::Active,
                    'meeting_url_hash' => $meetingUrlHash,
                    'idempotency_key' => $idempotencyKey,
                    'recall_create_reserved' => $provider === MeetingProvider::Recall ? false : null,
                    'started_at' => $provider === MeetingProvider::Local ? now() : null,
                ]);
            });
        } catch (QueryException $exception) {
            $existing = $byIdempotencyKey->first();

            if ($existing === null) {
                throw $exception;
            }

            return [$existing, false];
        }

        return [$capture, true];
    }

    public function startRecall(
        ConversationSession $conversation,
        string $meetingUrl,
        string $idempotencyKey,
    ): MeetingCaptureSession {
        $meetingUrlRule = new TeamsMeetingUrl;

        Validator::make(
            ['meeting_url' => $meetingUrl],
            ['meeting_url' => ['required', 'url', 'max:2048', $meetingUrlRule]],
        )->validate();

        $meetingUrl = $meetingUrlRule->canonicalize($meetingUrl);
        $meetingUrlHash = hash('sha256', $meetingUrl);
        $this->ensureRecallIsConfigured();

        $capture = DB::transaction(function () use ($conversation, $meetingUrlHash, $idempotencyKey): MeetingCaptureSession {
            return MeetingCaptureSession::query()->firstOrCreate(
                ['idempotency_key' => $idempotencyKey],
                [
                    'conversation_session_id' => $conversation->id,
                    'provider' => MeetingProvider::Recall,
                    'platform' => 'teams',
                    'status' => MeetingCaptureStatus::Creating,
                    'meeting_url_hash' => $meetingUrlHash,
                    'recall_create_reserved' => false,
                ],
            );
        });

        if (! is_string($capture->meeting_url_hash)
            || ! hash_equals($capture->meeting_url_hash, $meetingUrlHash)) {
            throw new RecallApiException(
                'The idempotency key is already bound to another meeting.',
                'recall_idempotency_conflict',
            );
        }

        if ($capture->provider_bot_id !== null || $this->isTerminal($capture->status)) {
            return $capture;
        }

        $reserved = false;
        $acknowledged = false;
        $fingerprint = $this->credentials->fingerprint();

        try {
            $bot = $this->recallProvider->start(
                new MeetingCaptureStartData($capture->id, $meetingUrl, $idempotencyKey),
                function () use ($capture, &$reserved): bool {
                    return $reserved = $this->reserveRecallCreate($capture);
                },
                function () use (&$acknowledged): void {
                    $acknowledged = true;
                },
            );
            $botId = $bot['id'] ?? null;

            if (! is_string($botId) || $botId === '') {
                throw new RecallApiException('Recall capture returned an invalid response.', 'recall_invalid_response');
            }

            $providerStatus = $bot['status'] ?? null;
            $failure = $this->terminalCreateFailure($providerStatus);

            $this->openRecallCapture($capture)->where('status', MeetingCaptureStatus::Creating->value)->whereNull('provider_bot_id')->update([
                'provider_bot_id' => $botId,
                'recall_create_reserved' => true,
                'recall_credential_fingerprint' => $acknowledged ? $fingerprint : null,
                'status' => $this->mapStatus($providerStatus, MeetingCaptureStatus::Creating)->value,
                'failure_code' => $failure['code'] ?? null,
                'failure_message' => $failure['message'] ?? null,
            ]);
        } catch (AmbiguousRecallCreateException $exception) {
            if (! $exception->isRecoverable()) {
                $this->markFailed($capture, $exception->safeCode(), $exception->getMessage());
            }

            throw $exception;
        } catch (RecallApiException $exception) {
            if ($exception->safeCode() === 'recall_create_busy') {
                $this->unreservedRecallCreate($capture)->update([
                    'failure_code' => $exception->safeCode(),
                    'failure_message' => $exception->getMessage(),
                ]);
            } elseif (! $reserved && $capture->fresh()?->failure_code === self::UNCONFIRMED_RECALL_CREATE) {
                throw new AmbiguousRecallCreateException;
            } else {
                $this->markFailed($capture, $exception->safeCode(), $exception->getMessage());
            }

            throw $exception;
        } catch (Throwable) {
            if ($capture->fresh()?->failure_code === self::UNCONFIRMED_RECALL_CREATE) {
                throw new AmbiguousRecallCreateException;
            }

            $exception = new RecallApiException('Unable to start Recall capture.', 'recall_capture_start_failed');
            $this->markFailed($capture, $exception->safeCode(), $exception->getMessage());

            throw $exception;
        }

        return $capture->fresh();
    }

    public function stop(MeetingCaptureSession $capture): MeetingCaptureSession
    {
        $capture->refresh();
        if ($capture->provider === MeetingProvider::Recall && $capture->provider_bot_id === null && ! $this->isTerminal($capture->status)) {
            if ($this->finishUnsentRecallCapture($capture) || $this->isTerminal($capture->refresh()->status)) {
                return $capture;
            }

            if ($capture->provider_bot_id === null) {
                throw new AmbiguousRecallCreateException;
            }
        }

        $claimed = MeetingCaptureSession::query()
            ->whereKey($capture->id)
            ->whereNotIn('status', [MeetingCaptureStatus::Ended->value, MeetingCaptureStatus::Failed->value])
            ->where(fn ($query) => $query
                ->where('status', '!=', MeetingCaptureStatus::Stopping->value)
                ->orWhereNotNull('failure_code'))
            ->update([
                'status' => MeetingCaptureStatus::Stopping->value,
                'failure_code' => null,
                'failure_message' => null,
            ]);

        $capture->refresh();

        if ($claimed === 0 || $this->isTerminal($capture->status)) {
            return $capture;
        }

        try {
            if ($capture->provider === MeetingProvider::Recall && $capture->provider_bot_id !== null) {
                $this->recallProvider->stop($capture->provider_bot_id);
            }
        } catch (Throwable $cause) {
            $exception = $cause instanceof RecallApiException
                ? $cause
                : new RecallApiException('Unable to stop Recall capture.', 'recall_stop_failed');

            MeetingCaptureSession::query()
                ->whereKey($capture->id)
                ->where('status', MeetingCaptureStatus::Stopping->value)
                ->update([
                    'failure_code' => $exception->safeCode(),
                    'failure_message' => $exception->getMessage(),
                ]);

            if ($this->isTerminal($capture->refresh()->status)) {
                return $capture;
            }

            throw $exception;
        }

        return $capture->refresh();
    }

    private function reserveRecallCreate(MeetingCaptureSession $capture): bool
    {
        // Persist uncertainty before sending the POST so a restart can only reconcile it.
        $failure = new AmbiguousRecallCreateException;

        return $this->unreservedRecallCreate($capture)->update([
            'failure_code' => $failure->safeCode(),
            'failure_message' => $failure->getMessage(),
            'recall_create_reserved' => true,
        ]) === 1;
    }

    /** @return Builder<MeetingCaptureSession> */
    private function unreservedRecallCreate(MeetingCaptureSession $capture): Builder
    {
        return MeetingCaptureSession::query()
            ->whereKey($capture->id)
            ->where('status', MeetingCaptureStatus::Creating->value)
            ->whereNull('provider_bot_id')
            ->where(fn (Builder $query) => $query
                ->whereNull('recall_create_reserved')
                ->orWhere('recall_create_reserved', false))
            ->where(fn (Builder $query) => $query
                ->whereNull('failure_code')
                ->orWhere('failure_code', '!=', self::UNCONFIRMED_RECALL_CREATE));
    }

    private function ensureRecallIsConfigured(): void
    {
        if (! $this->credentials->isConfigured() || ! filled(config('services.recall.webhook_url'))) {
            throw new RecallApiException('Recall capture is not configured.', 'recall_not_configured');
        }
    }

    private function ensureRecallCaptureIsReady(): void
    {
        $this->ensureRecallIsConfigured();

        $webhookUrl = config('services.recall.webhook_url');
        $tunnelHost = $this->normalizedHost(config('services.recall.tunnel_host'));

        if (
            ! is_string($webhookUrl)
            || filter_var($webhookUrl, FILTER_VALIDATE_URL) === false
            || strtolower((string) parse_url($webhookUrl, PHP_URL_SCHEME)) !== 'https'
            || strtolower((string) parse_url($webhookUrl, PHP_URL_HOST)) !== $tunnelHost
        ) {
            throw new RecallApiException('Recall capture is not configured.', 'recall_not_configured');
        }
    }

    private function canonicalMeetingUrl(mixed $meetingUrl): string
    {
        $rule = new TeamsMeetingUrl;
        $validated = Validator::make(
            ['meeting_url' => $meetingUrl],
            ['meeting_url' => ['required', 'string', 'max:2048', $rule]],
        )->validate();

        return $rule->canonicalize($validated['meeting_url']);
    }

    private function resumeExistingCapture(
        MeetingCaptureSession $capture,
        MeetingProvider $provider,
        ?string $meetingUrl,
    ): MeetingCaptureSession {
        if ($capture->provider !== $provider) {
            throw new RecallApiException(
                'The idempotency key is already bound to another capture.',
                'meeting_capture_idempotency_conflict',
            );
        }

        if ($provider === MeetingProvider::Local) {
            return $capture;
        }

        if ($meetingUrl === null) {
            throw new RecallApiException('A Teams meeting URL is required.', 'recall_invalid_meeting_url');
        }

        $meetingUrlHash = hash('sha256', $meetingUrl);

        if (
            ! is_string($capture->meeting_url_hash)
            || ! hash_equals($capture->meeting_url_hash, $meetingUrlHash)
        ) {
            throw new RecallApiException(
                'The idempotency key is already bound to another meeting.',
                'recall_idempotency_conflict',
            );
        }

        if (
            $capture->provider_bot_id !== null
            || $this->isTerminal($capture->status)
            || $capture->status === MeetingCaptureStatus::Stopping
        ) {
            return $capture;
        }

        $this->ensureRecallCaptureIsReady();

        return $this->startRecall(
            $capture->conversation,
            $meetingUrl,
            $capture->idempotency_key,
        );
    }

    private function normalizedHost(mixed $host): string
    {
        if (! is_string($host) || trim($host) === '') {
            return '';
        }

        $candidate = str_contains($host, '://') ? $host : "https://{$host}";

        return strtolower((string) parse_url($candidate, PHP_URL_HOST));
    }

    private function markFailed(MeetingCaptureSession $capture, string $code, string $message): void
    {
        $this->openRecallCapture($capture)->where('status', MeetingCaptureStatus::Creating->value)->whereNull('provider_bot_id')->update([
            'status' => MeetingCaptureStatus::Failed->value,
            'failure_code' => $code,
            'failure_message' => $message,
        ]);
    }

    private function mapStatus(mixed $providerStatus, MeetingCaptureStatus $current): MeetingCaptureStatus
    {
        return match ($providerStatus) {
            'ready' => MeetingCaptureStatus::Creating,
            'joining_call', 'in_call_not_recording', 'recording_permission_allowed' => MeetingCaptureStatus::Joining,
            'in_waiting_room' => MeetingCaptureStatus::WaitingRoom,
            'in_call_recording' => MeetingCaptureStatus::Active,
            'call_ended', 'done' => MeetingCaptureStatus::Ended,
            'recording_permission_denied', 'fatal' => MeetingCaptureStatus::Failed,
            default => $current,
        };
    }

    /** @return array{code: string, message: string}|null */
    private function terminalCreateFailure(mixed $providerStatus): ?array
    {
        return match ($providerStatus) {
            'recording_permission_denied' => [
                'code' => 'recall_recording_permission_denied',
                'message' => 'Recall recording permission was denied.',
            ],
            'fatal' => [
                'code' => 'recall_fatal',
                'message' => 'Recall reported a fatal bot failure.',
            ],
            default => null,
        };
    }

    private function isTerminal(MeetingCaptureStatus $status): bool
    {
        return in_array($status, [MeetingCaptureStatus::Ended, MeetingCaptureStatus::Failed], true);
    }
}

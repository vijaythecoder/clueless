<?php

namespace App\Services;

use App\Enums\MeetingCaptureStatus;
use App\Models\ConversationInsight;
use App\Models\ConversationSession;
use App\Models\ConversationTranscript;
use App\Models\MeetingCaptureSession;
use Carbon\Carbon;
use DateTimeInterface;
use Illuminate\Database\DeadlockException;
use Illuminate\Database\QueryException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Throwable;

class ConversationPersistenceService
{
    private const TRANSACTION_ATTEMPTS = 3;

    private const TRANSACTION_RETRY_DELAY_MICROSECONDS = 75_000;

    public function persistTranscript(ConversationSession $session, array $data): ConversationTranscript
    {
        return DB::transaction(function () use ($session, $data) {
            $this->lockSession($session);
            $attributes = $this->transcriptAttributes($session, $data);

            if ($attributes['openai_item_id']) {
                $existing = ConversationTranscript::query()
                    ->where('session_id', $session->id)
                    ->where('source_stream', $attributes['source_stream'])
                    ->where('openai_item_id', $attributes['openai_item_id'])
                    ->first();

                if ($existing) {
                    $existing->fill(collect($attributes)->except('order_index')->all())->save();

                    return $existing;
                }
            }

            return ConversationTranscript::create($attributes);
        });
    }

    public function persistTranscripts(ConversationSession $session, array $transcripts): void
    {
        DB::transaction(function () use ($session, $transcripts) {
            $this->lockSession($session);

            $identified = [];
            $anonymous = [];
            $nextOrder = ((int) ConversationTranscript::query()
                ->where('session_id', $session->id)
                ->max('order_index')) + 1;

            foreach ($transcripts as $data) {
                $attributes = $this->transcriptAttributes($session, $data, $nextOrder++);
                $row = $this->serializeTranscript($attributes);

                if ($attributes['openai_item_id']) {
                    $identified[] = $row;
                } else {
                    $anonymous[] = $row;
                }
            }

            if ($identified) {
                ConversationTranscript::upsert(
                    $identified,
                    ['session_id', 'source_stream', 'openai_item_id'],
                    [
                        'speaker',
                        'text',
                        'spoken_at',
                        'status',
                        'group_id',
                        'system_category',
                        'metadata',
                    ],
                );
            }

            if ($anonymous) {
                ConversationTranscript::insert($anonymous);
            }
        });
    }

    public function persistInsight(ConversationSession $session, array $data): ConversationInsight
    {
        return $this->transactionWithRetry(function () use ($session, $data) {
            $this->lockSession($session);
            $insight = $this->persistInsightLocked($session, $data);
            $this->refreshFinalizedMetricsLocked($session);

            return $insight;
        });
    }

    /**
     * @return array<int, ConversationInsight>
     */
    public function persistInsights(ConversationSession $session, array $insights): array
    {
        return $this->transactionWithRetry(function () use ($session, $insights): array {
            $this->lockSession($session);
            $persisted = [];

            foreach ($insights as $data) {
                $persisted[] = $this->persistInsightLocked($session, $data);
            }

            $this->refreshFinalizedMetricsLocked($session);

            return collect($persisted)
                ->map(fn (ConversationInsight $insight): ConversationInsight => $insight->fresh())
                ->all();
        });
    }

    public function finalize(ConversationSession $session, array $data): void
    {
        $this->finalizeAt($session, $data, now());
    }

    public function finalizeFromCapture(MeetingCaptureSession $capture): void
    {
        if ($capture->status !== MeetingCaptureStatus::Ended || $capture->ended_at === null) {
            return;
        }

        $session = $capture->conversation()->firstOrFail();
        $startedAt = $capture->started_at ?? $session->started_at;
        $durationSeconds = $startedAt === null
            ? 0
            : max(0, (int) $startedAt->diffInSeconds($capture->ended_at, false));

        $this->finalizeAt(
            $session,
            ['duration_seconds' => $durationSeconds],
            $capture->ended_at,
        );
    }

    private function finalizeAt(ConversationSession $session, array $data, DateTimeInterface $endedAt): void
    {
        DB::transaction(function () use ($session, $data, $endedAt) {
            $lockedSession = ConversationSession::query()
                ->whereKey($session->id)
                ->lockForUpdate()
                ->firstOrFail();
            $isReplay = $lockedSession->ended_at !== null;

            $lockedSession->update([
                'ended_at' => $lockedSession->ended_at ?? $endedAt,
                'duration_seconds' => $isReplay
                    ? max($lockedSession->duration_seconds, $data['duration_seconds'])
                    : $data['duration_seconds'],
                'final_intent' => $this->terminalValue($lockedSession, $data, 'final_intent', $isReplay),
                'final_buying_stage' => $this->terminalValue($lockedSession, $data, 'final_buying_stage', $isReplay),
                'final_engagement_level' => $this->terminalValue(
                    $lockedSession,
                    $data,
                    'final_engagement_level',
                    $isReplay,
                ),
                'final_sentiment' => $this->terminalValue($lockedSession, $data, 'final_sentiment', $isReplay),
                'ai_summary' => $this->terminalValue($lockedSession, $data, 'ai_summary', $isReplay),
                ...$this->latestServerCustomerIntelligence($lockedSession),
                ...$this->metricAttributes($lockedSession),
            ]);

            $session->setRawAttributes($lockedSession->getAttributes(), true);
        });
    }

    private function transcriptAttributes(
        ConversationSession $session,
        array $data,
        ?int $orderIndex = null,
    ): array {
        $openAIItemId = $data['openai_item_id'] ?? null;

        return [
            'session_id' => $session->id,
            'speaker' => $data['speaker'],
            'source_stream' => $data['source_stream'] ?? ($openAIItemId ? $data['speaker'] : null),
            'text' => $data['text'],
            'spoken_at' => Carbon::createFromTimestampMs($data['spoken_at']),
            'openai_item_id' => $openAIItemId,
            'status' => $data['status'] ?? 'final',
            'group_id' => $data['group_id'] ?? null,
            'system_category' => $data['system_category'] ?? null,
            'metadata' => $data['metadata'] ?? null,
            'order_index' => $orderIndex ?? (((int) ConversationTranscript::query()
                ->where('session_id', $session->id)
                ->max('order_index')) + 1),
        ];
    }

    private function insightAttributes(ConversationSession $session, array $data): array
    {
        $isEvidenceCard = in_array(
            $data['card_type'] ?? null,
            ['pain_point', 'discussion_topic'],
            true,
        );
        $cardData = $isEvidenceCard
            ? $this->normalizeEvidenceCardData($data['card_type'], $data['data'])
            : $data['data'];
        $metadata = $data['metadata'] ?? null;
        $semanticKey = null;

        if ($isEvidenceCard) {
            $evidenceItemIds = collect($data['evidence_item_ids'])
                ->map(fn (string $itemId): string => trim($itemId))
                ->filter()
                ->unique()
                ->values()
                ->all();
            $metadata = [
                ...($metadata ?? []),
                'analysis_delivery_id' => $data['analysis_delivery_id'],
                'evidence_item_ids' => $evidenceItemIds,
            ];
            $semanticKey = $this->semanticKey(
                $data['analysis_delivery_id'],
                $data['card_type'],
                $evidenceItemIds,
                $cardData,
            );
        }

        return [
            'session_id' => $session->id,
            'insight_type' => $data['insight_type'],
            'tool_call_id' => $data['tool_call_id'] ?? null,
            'card_type' => $data['card_type'] ?? null,
            'approval_status' => $data['approval_status'] ?? null,
            'data' => $cardData,
            'metadata' => $metadata,
            'captured_at' => Carbon::createFromTimestampMs($data['captured_at']),
            'semantic_key' => $semanticKey,
        ];
    }

    private function serializeTranscript(array $attributes): array
    {
        return [
            ...$attributes,
            'metadata' => isset($attributes['metadata']) ? json_encode($attributes['metadata'], JSON_THROW_ON_ERROR) : null,
            'created_at' => now(),
            'updated_at' => now(),
        ];
    }

    private function persistInsightLocked(
        ConversationSession $session,
        array $data,
    ): ConversationInsight {
        $attributes = $this->insightAttributes($session, $data);

        if ($attributes['semantic_key']) {
            if ($attributes['tool_call_id']) {
                $byToolCall = ConversationInsight::query()
                    ->where('session_id', $session->id)
                    ->where('tool_call_id', $attributes['tool_call_id'])
                    ->first();

                if ($byToolCall) {
                    return $byToolCall;
                }
            }

            $bySemanticKey = ConversationInsight::query()
                ->where('session_id', $session->id)
                ->where('semantic_key', $attributes['semantic_key'])
                ->first();

            if ($bySemanticKey) {
                return $bySemanticKey;
            }

            $superseded = $this->canonicalMatch($session, $attributes);

            try {
                $insight = ConversationInsight::create([
                    ...$attributes,
                    'metadata' => [
                        ...($attributes['metadata'] ?? []),
                        ...($superseded ? ['supersedes_insight_id' => $superseded->id] : []),
                    ],
                ]);

                if ($superseded) {
                    $superseded->update([
                        'metadata' => [
                            ...($superseded->metadata ?? []),
                            'superseded_by_insight_id' => $insight->id,
                        ],
                    ]);
                }

                return $insight;
            } catch (QueryException $exception) {
                $winner = ConversationInsight::query()
                    ->where('session_id', $session->id)
                    ->where(function ($query) use ($attributes) {
                        $query->where('semantic_key', $attributes['semantic_key']);

                        if ($attributes['tool_call_id']) {
                            $query->orWhere('tool_call_id', $attributes['tool_call_id']);
                        }
                    })
                    ->first();

                if ($winner) {
                    return $winner;
                }

                throw $exception;
            }
        }

        if ($attributes['tool_call_id']) {
            $existing = ConversationInsight::query()
                ->where('session_id', $session->id)
                ->where('tool_call_id', $attributes['tool_call_id'])
                ->first();

            if ($existing) {
                $lineage = collect($existing->metadata ?? [])
                    ->only(['supersedes_insight_id', 'superseded_by_insight_id'])
                    ->all();
                $existing->fill([
                    ...$attributes,
                    'metadata' => [
                        ...($attributes['metadata'] ?? []),
                        ...$lineage,
                    ],
                ])->save();

                return $existing;
            }

            $superseded = $this->canonicalMatch($session, $attributes);

            try {
                $insight = ConversationInsight::create([
                    ...$attributes,
                    'metadata' => [
                        ...($attributes['metadata'] ?? []),
                        ...($superseded ? ['supersedes_insight_id' => $superseded->id] : []),
                    ],
                ]);
            } catch (QueryException $exception) {
                $winner = ConversationInsight::query()
                    ->where('session_id', $session->id)
                    ->where('tool_call_id', $attributes['tool_call_id'])
                    ->first();

                if ($winner) {
                    return $winner;
                }

                throw $exception;
            }

            if ($superseded) {
                $superseded->update([
                    'metadata' => [
                        ...($superseded->metadata ?? []),
                        'superseded_by_insight_id' => $insight->id,
                    ],
                ]);
            }

            return $insight;
        }

        return ConversationInsight::create($attributes);
    }

    private function normalizeEvidenceCardData(string $cardType, array $data): array
    {
        return match ($cardType) {
            'pain_point' => [
                'text' => Str::squish($data['text']),
                'category' => filled($data['category'] ?? null)
                    ? Str::squish($data['category'])
                    : null,
                'severity' => $data['severity'],
            ],
            'discussion_topic' => [
                'name' => Str::squish($data['name']),
                'sentiment' => $data['sentiment'],
                'context' => Str::squish($data['context']),
            ],
        };
    }

    private function semanticKey(
        int $analysisDeliveryId,
        string $cardType,
        array $evidenceItemIds,
        array $cardData,
    ): string {
        sort($evidenceItemIds, SORT_STRING);

        $canonicalData = collect($cardData)
            ->map(fn ($value) => is_string($value) ? Str::lower(Str::squish($value)) : $value)
            ->sortKeys()
            ->all();

        return hash('sha256', json_encode([
            'analysis_delivery_id' => $analysisDeliveryId,
            'card_type' => $cardType,
            'evidence_item_ids' => $evidenceItemIds,
            'data' => $canonicalData,
        ], JSON_THROW_ON_ERROR));
    }

    /**
     * @param  array<string, mixed>  $attributes
     */
    private function canonicalMatch(
        ConversationSession $session,
        array $attributes,
    ): ?ConversationInsight {
        $cardType = $attributes['card_type'] ?? null;

        if (! in_array($cardType, ['pain_point', 'discussion_topic', 'talk_track', 'customer_intelligence'], true)) {
            return null;
        }

        $analysisDriver = $attributes['metadata']['analysis_driver'] ?? null;

        $threshold = max(
            0.0,
            min(1.0, (float) config('openai.recall_analysis.semantic_similarity_threshold', 0.58)),
        );

        return ConversationInsight::query()
            ->where('session_id', $session->id)
            ->where('card_type', $cardType)
            ->latest('captured_at')
            ->latest('id')
            ->limit(50)
            ->get()
            ->first(function (ConversationInsight $candidate) use ($analysisDriver, $attributes, $cardType, $threshold): bool {
                if (is_int($candidate->metadata['superseded_by_insight_id'] ?? null)) {
                    return false;
                }

                if (($candidate->metadata['analysis_driver'] ?? null) !== $analysisDriver) {
                    return false;
                }

                return $this->canonicalSimilarity(
                    $cardType,
                    $candidate->data,
                    $attributes['data'],
                ) >= $threshold;
            });
    }

    private function canonicalSimilarity(string $cardType, array $left, array $right): float
    {
        if ($cardType === 'customer_intelligence') {
            return 1.0;
        }

        if ($cardType === 'talk_track') {
            return max(
                $this->tokenSimilarity(
                    (string) ($left['text'] ?? ''),
                    (string) ($right['text'] ?? ''),
                ),
                $this->tokenSimilarity(
                    (string) ($left['reason'] ?? ''),
                    (string) ($right['reason'] ?? ''),
                ),
            );
        }

        if ($cardType === 'discussion_topic') {
            $nameScore = $this->tokenSimilarity(
                (string) ($left['name'] ?? ''),
                (string) ($right['name'] ?? ''),
            );
            $contextScore = $this->tokenSimilarity(
                (string) ($left['context'] ?? ''),
                (string) ($right['context'] ?? ''),
            );

            return max($nameScore, ($nameScore * 0.7) + ($contextScore * 0.3));
        }

        $textScore = $this->tokenSimilarity(
            (string) ($left['text'] ?? ''),
            (string) ($right['text'] ?? ''),
        );
        $leftCategory = $this->normalizedPhrase((string) ($left['category'] ?? ''));
        $rightCategory = $this->normalizedPhrase((string) ($right['category'] ?? ''));

        if ($leftCategory !== '' && $leftCategory === $rightCategory) {
            return min(1.0, $textScore + 0.08);
        }

        return $textScore;
    }

    private function tokenSimilarity(string $left, string $right): float
    {
        $leftPhrase = $this->normalizedPhrase($left);
        $rightPhrase = $this->normalizedPhrase($right);

        if ($leftPhrase === '' || $rightPhrase === '') {
            return 0.0;
        }

        if ($leftPhrase === $rightPhrase) {
            return 1.0;
        }

        $stopWords = [
            'a', 'an', 'and', 'are', 'as', 'at', 'be', 'because', 'for', 'from',
            'has', 'have', 'in', 'is', 'it', 'of', 'on', 'or', 'that', 'the',
            'their', 'they', 'this', 'to', 'was', 'were', 'with',
        ];
        $tokens = fn (string $phrase): array => collect(explode(' ', $phrase))
            ->reject(fn (string $token): bool => in_array($token, $stopWords, true))
            ->filter()
            ->unique()
            ->values()
            ->all();
        $leftTokens = $tokens($leftPhrase);
        $rightTokens = $tokens($rightPhrase);

        if ($leftTokens === [] || $rightTokens === []) {
            return 0.0;
        }

        $intersection = count(array_intersect($leftTokens, $rightTokens));

        return (2 * $intersection) / (count($leftTokens) + count($rightTokens));
    }

    private function normalizedPhrase(string $value): string
    {
        $value = Str::lower(Str::squish($value));

        return trim((string) preg_replace('/[^\pL\pN]+/u', ' ', $value));
    }

    private function transactionWithRetry(callable $callback): mixed
    {
        for ($attempt = 1; $attempt <= self::TRANSACTION_ATTEMPTS; $attempt++) {
            try {
                return DB::transaction($callback);
            } catch (Throwable $exception) {
                if (
                    $attempt === self::TRANSACTION_ATTEMPTS
                    || ! $this->isRetryableSqliteContention($exception)
                ) {
                    throw $exception;
                }

                usleep(self::TRANSACTION_RETRY_DELAY_MICROSECONDS * $attempt);
            }
        }

        throw new \LogicException('Transaction retry loop exited unexpectedly.');
    }

    private function isRetryableSqliteContention(Throwable $exception): bool
    {
        if (
            DB::connection()->getDriverName() !== 'sqlite'
            || ! ($exception instanceof QueryException || $exception instanceof DeadlockException)
        ) {
            return false;
        }

        $message = Str::lower($exception->getMessage());

        return str_contains($message, 'database is locked')
            || str_contains($message, 'database table is locked')
            || str_contains($message, 'database is busy');
    }

    private function metricCount(
        ConversationSession $session,
        array $modernCardTypes,
        array $legacyInsightTypes,
    ): int {
        return $session->insights()
            ->get()
            ->filter(fn (ConversationInsight $insight): bool => ! is_int(
                $insight->metadata['superseded_by_insight_id'] ?? null,
            ))
            ->filter(fn (ConversationInsight $insight): bool => in_array(
                $insight->card_type,
                $modernCardTypes,
                true,
            ) || ($insight->card_type === null && in_array(
                $insight->insight_type,
                $legacyInsightTypes,
                true,
            )))
            ->count();
    }

    /**
     * @return array<string, int>
     */
    private function metricAttributes(ConversationSession $session): array
    {
        return [
            'total_transcripts' => $session->transcripts()->count(),
            'total_insights' => $this->metricCount(
                $session,
                ['knowledge_card', 'talk_track', 'objection', 'customer_intelligence'],
                ['key_insight'],
            ),
            'total_topics' => $this->metricCount(
                $session,
                ['topic', 'discussion_topic', 'local_discussion_topic'],
                ['topic'],
            ),
            'total_commitments' => $this->metricCount($session, ['commitment'], ['commitment']),
            'total_action_items' => $this->metricCount($session, ['action_item'], ['action_item']),
        ];
    }

    private function refreshFinalizedMetricsLocked(ConversationSession $session): void
    {
        $isFinalized = ConversationSession::query()
            ->whereKey($session->id)
            ->whereNotNull('ended_at')
            ->exists();

        if (! $isFinalized) {
            return;
        }

        ConversationSession::query()
            ->whereKey($session->id)
            ->update([
                ...$this->latestServerCustomerIntelligence($session),
                ...$this->metricAttributes($session),
            ]);
    }

    /**
     * @return array<string, mixed>
     */
    private function latestServerCustomerIntelligence(ConversationSession $session): array
    {
        $insights = $session->insights()
            ->where('card_type', 'customer_intelligence')
            ->reorder('captured_at', 'desc')
            ->orderByDesc('id')
            ->get()
            ->filter(fn (ConversationInsight $insight): bool => ($insight->metadata['analysis_driver'] ?? null) === 'responses'
                && ! is_int($insight->metadata['superseded_by_insight_id'] ?? null)
            );
        $mapping = [
            'final_intent' => 'intent',
            'final_buying_stage' => 'buyingStage',
            'final_engagement_level' => 'engagementLevel',
            'final_sentiment' => 'sentiment',
        ];
        $attributes = [];

        foreach ($mapping as $attribute => $dataKey) {
            $value = $insights
                ->map(fn (ConversationInsight $insight) => $insight->data[$dataKey] ?? null)
                ->first(fn (mixed $candidate): bool => $candidate !== null);

            if ($value === null) {
                continue;
            }

            $attributes[$attribute] = $attribute === 'final_engagement_level'
                ? max(0, min(100, (int) round((float) $value)))
                : $value;
        }

        return $attributes;
    }

    private function lockSession(ConversationSession $session): void
    {
        ConversationSession::query()
            ->whereKey($session->id)
            ->lockForUpdate()
            ->firstOrFail();
    }

    private function terminalValue(
        ConversationSession $session,
        array $data,
        string $attribute,
        bool $isReplay,
    ): mixed {
        if (! array_key_exists($attribute, $data) || $data[$attribute] === null) {
            return $session->getAttribute($attribute);
        }

        if (! $isReplay || $session->getAttribute($attribute) === null) {
            return $data[$attribute];
        }

        return $session->getAttribute($attribute);
    }
}

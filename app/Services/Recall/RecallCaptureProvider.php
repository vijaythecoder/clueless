<?php

namespace App\Services\Recall;

use App\Contracts\MeetingCaptureProvider;
use App\Data\MeetingCaptureStartData;
use App\Enums\MeetingProvider;
use App\Exceptions\AmbiguousRecallCreateException;
use App\Exceptions\RecallApiException;
use Closure;
use Illuminate\Contracts\Cache\LockTimeoutException;
use Illuminate\Support\Facades\Cache;

final class RecallCaptureProvider implements MeetingCaptureProvider
{
    public function __construct(private readonly RecallApiClient $client) {}

    public function provider(): MeetingProvider
    {
        return MeetingProvider::Recall;
    }

    /**
     * @param  (Closure():bool)|null  $reserveCreate
     * @param  (Closure():void)|null  $onAcknowledged
     * @return array<string, mixed>
     */
    public function start(MeetingCaptureStartData $data, ?Closure $reserveCreate = null, ?Closure $onAcknowledged = null): array
    {
        try {
            return Cache::lock("recall-bot-create:{$data->idempotencyKey}", 30)
                ->block(5, fn (): array => $this->startLocked($data, $reserveCreate, $onAcknowledged));
        } catch (LockTimeoutException) {
            throw new RecallApiException(
                'Recall bot creation is busy. Please retry.',
                'recall_create_busy',
            );
        }
    }

    /** @return array<string, mixed>|null */
    public function findExisting(string $idempotencyKey): ?array
    {
        $bots = $this->client->findByIdempotencyKey($idempotencyKey);

        return match (count($bots)) {
            0 => null,
            1 => $bots[0],
            default => throw new AmbiguousRecallCreateException(recoverable: false),
        };
    }

    /** @return array<string, mixed> */
    private function startLocked(MeetingCaptureStartData $data, ?Closure $reserveCreate, ?Closure $onAcknowledged): array
    {
        $existingBot = $this->findExisting($data->idempotencyKey);
        if ($existingBot !== null) {
            return $existingBot;
        }

        if ($reserveCreate !== null && ! $reserveCreate()) {
            throw new AmbiguousRecallCreateException;
        }

        return $this->client->create($data, $onAcknowledged);
    }

    public function stop(string $providerCaptureId): void
    {
        $this->client->leave($providerCaptureId);
    }

    /** @return array<string, mixed> */
    public function retrieve(string $providerCaptureId): array
    {
        return $this->client->retrieve($providerCaptureId);
    }
}

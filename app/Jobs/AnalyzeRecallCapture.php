<?php

namespace App\Jobs;

use App\Enums\AnalysisDeliveryStatus;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use App\Services\MeetingAnalysisDeliveryService;
use App\Services\RecallAnalysisTurnPlanner;
use App\Services\RecallCopilotAnalysisService;
use DateTimeInterface;
use Illuminate\Bus\Queueable;
use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Bus\Dispatchable;
use Illuminate\Queue\InteractsWithQueue;
use Illuminate\Queue\Middleware\WithoutOverlapping;
use Illuminate\Queue\SerializesModels;
use Illuminate\Support\Facades\Log;
use Throwable;

final class AnalyzeRecallCapture implements ShouldQueue
{
    use Dispatchable, InteractsWithQueue, Queueable, SerializesModels;

    public int $timeout = 55;

    public int $maxExceptions = 3;

    public int $backoff = 5;

    private bool $debounceFollowUp = false;

    public function __construct(public readonly string $captureId, bool $debounceFollowUp = false)
    {
        $this->debounceFollowUp = $debounceFollowUp;
        $this->onQueue('recall-analysis');
        $this->afterCommit();
    }

    public function middleware(): array
    {
        return [
            (new WithoutOverlapping("recall-analysis:{$this->captureId}"))
                ->releaseAfter(1)
                ->expireAfter(60),
        ];
    }

    public function retryUntil(): DateTimeInterface
    {
        // Lock contention consumes queue attempts, but should not count as a processing failure.
        return now()->setTimestamp(max($this->currentTime(), $this->availableAt($this->delay ?? 0)))
            ->addMinutes(5);
    }

    public function handle(
        RecallAnalysisTurnPlanner $planner,
        MeetingAnalysisDeliveryService $deliveries,
        RecallCopilotAnalysisService $analysis,
    ): void {
        if (config('openai.recall_analysis.driver') !== 'responses') {
            return;
        }

        $capture = MeetingCaptureSession::query()->find($this->captureId);

        if (! $capture) {
            return;
        }

        $plan = $planner->plan($capture, PHP_INT_MAX);

        // A newer turn already has its own wake-up. Do not carry this follow-up forward to that turn.
        if (! $this->debounceFollowUp && $plan['retry_at'] !== null) {
            self::dispatch($capture->id, debounceFollowUp: true)->delay($plan['retry_at']);
        }

        do {
            $claim = $deliveries->claim($capture, PHP_INT_MAX, maxClaims: 1);

            foreach ($claim['deliveries'] as $claimed) {
                $delivery = MeetingAnalysisDelivery::query()->find($claimed['id']);

                if (! $delivery) {
                    continue;
                }

                try {
                    $analysis->analyze($capture, $delivery, $claimed['lease_token']);
                } catch (Throwable $exception) {
                    Log::warning('Recall Responses analysis failed', [
                        'capture_id' => $capture->id,
                        'delivery_id' => $delivery->id,
                        'error_type' => $exception::class,
                    ]);

                    $delivery->refresh();
                    if ($delivery->status === AnalysisDeliveryStatus::Pending) {
                        self::dispatch($capture->id)
                            ->delay(now()->addSeconds(min(8, 2 ** $delivery->attempts)));

                        return;
                    }
                }
            }
        } while ($claim['deliveries'] !== []);
    }
}

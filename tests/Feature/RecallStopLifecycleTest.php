<?php

use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Exceptions\RecallApiException;
use App\Models\ConversationSession;
use App\Models\MeetingCaptureSession;
use App\Services\MeetingCaptureService;
use Illuminate\Support\Facades\Http;

beforeEach(function () {
    config([
        'services.recall.api_key' => 'recall-api-key-for-tests',
        'services.recall.base_url' => 'https://recall.test',
    ]);

    $this->capture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => ConversationSession::factory()->ongoing()->create()->id,
        'provider' => MeetingProvider::Recall,
        'platform' => 'teams',
        'provider_bot_id' => 'bot-to-stop',
        'status' => MeetingCaptureStatus::Active,
        'idempotency_key' => (string) str()->uuid(),
    ]);
});

it('returns the stored end state when stop receives a stale active capture', function () {
    Http::fake();

    $this->capture->fresh()->update([
        'status' => MeetingCaptureStatus::Ended,
        'ended_at' => now(),
    ]);

    $stopped = app(MeetingCaptureService::class)->stop($this->capture);

    expect($stopped->status)->toBe(MeetingCaptureStatus::Ended)
        ->and($stopped->ended_at)->not->toBeNull();
    Http::assertNothingSent();
});

it('keeps a terminal webhook result when the pending leave request fails', function () {
    $capture = $this->capture;
    Http::fake(['https://recall.test/api/v1/bot/bot-to-stop/leave_call/' => function () use ($capture) {
        $capture->fresh()->update([
            'status' => MeetingCaptureStatus::Ended,
            'ended_at' => now(),
        ]);

        return Http::response([], 500);
    }]);

    $this->postJson("/meeting-captures/{$capture->id}/stop")
        ->assertOk()
        ->assertJsonPath('capture.status', 'ended')
        ->assertJsonPath('capture.failure_code', null);

    expect($capture->fresh()->failure_code)->toBeNull();
    Http::assertSentCount(1);
});

it('claims one retry when a previous leave request failed', function () {
    $capture = $this->capture;
    $service = app(MeetingCaptureService::class);
    $requests = 0;
    Http::fake(['https://recall.test/api/v1/bot/bot-to-stop/leave_call/' => function () use ($capture, $service, &$requests) {
        $requests++;

        if ($requests === 1) {
            return Http::response([], 500);
        }

        if ($requests === 2) {
            $service->stop($capture->fresh());
        }

        return Http::response([], 200);
    }]);

    expect(fn () => $service->stop($capture))->toThrow(RecallApiException::class)
        ->and($capture->fresh()->failure_code)->toBe('recall_http_500');

    $retried = $service->stop($capture->fresh());

    expect($retried->status)->toBe(MeetingCaptureStatus::Stopping)
        ->and($retried->failure_code)->toBeNull();
    Http::assertSentCount(2);
});

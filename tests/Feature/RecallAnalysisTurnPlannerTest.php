<?php

use App\Enums\AnalysisDeliveryStatus;
use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Enums\SalesRole;
use App\Jobs\AnalyzeRecallCapture;
use App\Models\ConversationInsight;
use App\Models\ConversationSession;
use App\Models\ConversationTranscript;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use App\Models\MeetingParticipant;
use App\Models\SecureSetting;
use App\Services\ConversationPersistenceService;
use App\Services\MeetingAnalysisContextService;
use App\Services\RecallAnalysisTurnPlanner;
use App\Services\RecallCopilotInsightFeed;
use Illuminate\Queue\WorkerOptions;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\Http;
use Illuminate\Support\Facades\Queue;

beforeEach(function () {
    Carbon::setTestNow('2026-07-30 10:00:00');
    config()->set([
        'openai.recall_analysis.driver' => 'responses',
        'openai.recall_analysis.debounce_seconds' => 60,
        'openai.recall_analysis.retries' => 0,
    ]);
    $this->conversation = ConversationSession::factory()->ongoing()->create();
    $this->capture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => $this->conversation->id,
        'provider' => MeetingProvider::Recall,
        'status' => MeetingCaptureStatus::Active,
        'idempotency_key' => (string) str()->uuid(),
        'started_at' => now(),
    ]);
    $this->salesperson = recallPlannerParticipant(
        $this->capture,
        'salesperson',
        'Vijay',
        SalesRole::Salesperson,
    );
    $this->customer = recallPlannerParticipant(
        $this->capture,
        'customer',
        'Ada',
        SalesRole::Customer,
    );
});

afterEach(function () {
    Carbon::setTestNow();
});

it('groups adjacent same-speaker fragments when the speaker changes', function () {
    $first = recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'sales-1',
        'We help practices recover',
        0,
        500,
    );
    $second = recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'sales-2',
        'calls that are missed after hours.',
        550,
        1200,
    );
    $customer = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'customer-1',
        'That is a problem for our front desk.',
        1250,
        1800,
    );

    $plan = app(RecallAnalysisTurnPlanner::class)->plan($this->capture, PHP_INT_MAX, false);
    $delivery = MeetingAnalysisDelivery::query()->sole();
    $snapshot = $delivery->evidence_snapshot;

    expect($plan['planned'])->toBe(1)
        ->and($delivery->conversation_transcript_id)->toBe($second->id)
        ->and($snapshot['version'])->toBe(2)
        ->and($snapshot['current_turn']['provider_item_ids'])->toBe(['sales-1', 'sales-2'])
        ->and($snapshot['current_turn']['text'])->toBe(
            'We help practices recover calls that are missed after hours.',
        )
        ->and($first->fresh()->analysis_state)->toBe('grouped')
        ->and($second->fresh()->analysis_group_id)->toBe($first->fresh()->analysis_group_id)
        ->and($customer->fresh()->analysis_state)->toBe('pending');

    $turns = app(MeetingAnalysisContextService::class)->resolveSnapshotTurns($delivery);

    expect($turns)->toHaveCount(1)
        ->and($turns->first()['text'])->toBe($snapshot['current_turn']['text']);

    $this->postJson("/conversations/{$this->conversation->id}/insight", [
        'insight_type' => 'pain_point',
        'tool_call_id' => 'grouped-evidence-valid',
        'card_type' => 'pain_point',
        'analysis_delivery_id' => $delivery->id,
        'evidence_item_ids' => ['sales-1', 'sales-2'],
        'data' => [
            'text' => 'Practices need help recovering missed calls.',
            'category' => 'Operations',
            'severity' => 'medium',
        ],
        'captured_at' => now()->getTimestampMs(),
    ])->assertOk();

    $this->postJson("/conversations/{$this->conversation->id}/insight", [
        'insight_type' => 'pain_point',
        'tool_call_id' => 'grouped-evidence-invalid',
        'card_type' => 'pain_point',
        'analysis_delivery_id' => $delivery->id,
        'evidence_item_ids' => ['customer-1'],
        'data' => [
            'text' => 'This evidence is outside the immutable group.',
            'category' => 'Operations',
            'severity' => 'medium',
        ],
        'captured_at' => now()->getTimestampMs(),
    ])->assertUnprocessable()
        ->assertJsonValidationErrors(['evidence_item_ids']);
});

it('waits across staggered same-speaker finals and closes them at the next speaker boundary', function () {
    config()->set('openai.recall_analysis.debounce_seconds', 8);
    $planner = app(RecallAnalysisTurnPlanner::class);
    $first = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'customer-staggered-1',
        'Our team is not always available',
        0,
        900,
    );

    expect($planner->plan($this->capture, PHP_INT_MAX)['planned'])->toBe(0);

    Carbon::setTestNow(now()->addSeconds(4));
    $second = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'customer-staggered-2',
        'and busy staff sometimes miss calls.',
        950,
        1800,
    );

    expect($planner->plan($this->capture, PHP_INT_MAX)['planned'])->toBe(0)
        ->and(MeetingAnalysisDelivery::query()->count())->toBe(0);

    Carbon::setTestNow(now()->addSeconds(2));
    recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'sales-boundary',
        'How many calls are missed in a typical week?',
        1900,
        2700,
    );

    expect($planner->plan($this->capture, PHP_INT_MAX)['planned'])->toBe(1);

    $delivery = MeetingAnalysisDelivery::query()->sole();
    expect($delivery->conversation_transcript_id)->toBe($second->id)
        ->and($delivery->evidence_snapshot['current_turn']['provider_item_ids'])
        ->toBe(['customer-staggered-1', 'customer-staggered-2'])
        ->and($first->fresh()->analysis_group_id)
        ->toBe($second->fresh()->analysis_group_id);
});

it('keeps raw acknowledgements but skips them during a meeting-end flush', function () {
    $acknowledgement = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'customer-ack',
        'Yeah.',
        0,
        200,
    );
    $meaningful = recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'sales-final',
        'How many calls are missed during lunch?',
        250,
        900,
    );
    $this->capture->update([
        'status' => MeetingCaptureStatus::Ended,
        'ended_at' => now()->addSecond(),
    ]);

    $plan = app(RecallAnalysisTurnPlanner::class)->plan($this->capture->fresh(), PHP_INT_MAX, true);

    expect($plan['planned'])->toBe(1)
        ->and(ConversationTranscript::query()->count())->toBe(2)
        ->and($acknowledgement->fresh()->analysis_state)->toBe('skipped')
        ->and($acknowledgement->fresh()->analysis_skip_reason)->toBe('low_signal')
        ->and($meaningful->fresh()->analysis_state)->toBe('grouped')
        ->and(MeetingAnalysisDelivery::query()->sole()->conversation_transcript_id)
        ->toBe($meaningful->id);
});

it('withholds the last active turn and flushes it when the meeting ends', function () {
    $transcript = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'customer-final',
        'We lose patients when nobody answers after hours.',
        0,
        900,
    );
    $planner = app(RecallAnalysisTurnPlanner::class);

    expect($planner->plan($this->capture, PHP_INT_MAX, false)['planned'])->toBe(0)
        ->and($transcript->fresh()->analysis_state)->toBe('pending');

    $this->capture->update([
        'status' => MeetingCaptureStatus::Ended,
        'ended_at' => now()->addSecond(),
    ]);

    expect($planner->plan($this->capture->fresh(), PHP_INT_MAX, true)['planned'])->toBe(1)
        ->and(MeetingAnalysisDelivery::query()->count())->toBe(1)
        ->and($transcript->fresh()->analysis_state)->toBe('grouped');
});

it('fails closed when grouped raw evidence changes after snapshot creation', function () {
    $transcript = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'immutable-1',
        'Manual scheduling consumes several hours each day.',
        0,
        900,
    );
    app(RecallAnalysisTurnPlanner::class)->plan($this->capture, PHP_INT_MAX, true);
    $delivery = MeetingAnalysisDelivery::query()->sole();

    expect(app(MeetingAnalysisContextService::class)->resolveSnapshotTranscripts(
        $delivery,
        $delivery->evidence_snapshot,
    ))->not->toBeNull();

    $transcript->update(['text' => 'Changed after the immutable snapshot.']);

    expect(app(MeetingAnalysisContextService::class)->resolveSnapshotTranscripts(
        $delivery->fresh(),
        $delivery->fresh()->evidence_snapshot,
    ))->toBeNull();
});

it('plans coherent groups before the queue claims and analyzes them', function () {
    SecureSetting::query()->create([
        'key' => SecureSetting::OPENAI_API_KEY,
        'value' => mockApiKey(),
    ]);
    recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'queued-sales-1',
        'We can route missed calls',
        0,
        400,
    );
    recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'queued-sales-2',
        'to an AI receptionist.',
        450,
        900,
    );
    recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'queued-customer-1',
        'We currently miss ten calls a day.',
        950,
        1500,
    );
    $this->capture->update([
        'status' => MeetingCaptureStatus::Ended,
        'ended_at' => now()->addSeconds(2),
    ]);
    Http::fake(fn () => Http::response([
        'id' => (string) str()->uuid(),
        'model' => 'gpt-test',
        'status' => 'completed',
        'output' => [],
        'usage' => ['input_tokens' => 10, 'output_tokens' => 0],
    ]));

    AnalyzeRecallCapture::dispatchSync($this->capture->id);

    $deliveries = MeetingAnalysisDelivery::query()->orderBy('id')->get();
    $requests = Http::recorded();

    expect($deliveries)->toHaveCount(2)
        ->and($deliveries->every(
            fn (MeetingAnalysisDelivery $delivery): bool => $delivery->status === AnalysisDeliveryStatus::Completed,
        ))->toBeTrue()
        ->and($requests)->toHaveCount(2)
        ->and(ConversationTranscript::query()->count())->toBe(3)
        ->and(ConversationTranscript::query()->where('analysis_state', 'grouped')->count())->toBe(3);

    $firstPrompt = data_get($requests[0][0]->data(), 'input.0.content.0.text');

    expect($firstPrompt)->toContain('We can route missed calls to an AI receptionist.')
        ->and($firstPrompt)->toContain('"itemIds":["queued-sales-1","queued-sales-2"]');
});

it('drains a trailing speaker after debounce even when its job overlaps another worker', function () {
    config()->set([
        'queue.default' => 'database',
        'openai.recall_analysis.debounce_seconds' => 8,
    ]);
    SecureSetting::query()->create([
        'key' => SecureSetting::OPENAI_API_KEY,
        'value' => mockApiKey(),
    ]);
    Http::fake(fn () => Http::response([
        'id' => (string) str()->uuid(),
        'model' => 'gpt-test',
        'status' => 'completed',
        'output' => [],
    ]));

    recallPlannerTranscript($this->capture, $this->salesperson, 'question', 'How many calls does your team miss?', 0, 500);
    $reply = recallPlannerTranscript($this->capture, $this->customer, 'reply', 'We miss about ten calls a day.', 550, 900);
    $readyAt = now()->addSeconds(8);

    $job = new AnalyzeRecallCapture($this->capture->id);
    $lock = Cache::lock($job->middleware()[0]->getLockKey($job), 60);
    expect($lock->get())->toBeTrue();
    AnalyzeRecallCapture::dispatch($this->capture->id);

    $queue = Queue::connection('database');
    $worker = app('queue.worker');
    $options = new WorkerOptions(maxTries: 1);

    try {
        foreach ([1, 2] as $attempt) {
            $queuedJob = $queue->pop('recall-analysis');
            expect($queuedJob?->attempts())->toBe($attempt);
            $worker->process('database', $queuedJob, $options);
            expect($queuedJob->isReleased())->toBeTrue();
            Carbon::setTestNow(now()->addSeconds(2));
        }
    } finally {
        $lock->release();
    }

    $worker->process('database', $queue->pop('recall-analysis'), $options);
    expect(MeetingAnalysisDelivery::query()->sole()->status)->toBe(AnalysisDeliveryStatus::Completed)
        ->and($reply->fresh()->analysis_state)->toBe('pending')
        ->and($queue->pop('recall-analysis'))->toBeNull();

    Carbon::setTestNow($readyAt);
    $worker->process('database', $queue->pop('recall-analysis'), $options);

    expect($reply->fresh()->analysis_state)->toBe('grouped')
        ->and(MeetingAnalysisDelivery::query()->where('status', AnalysisDeliveryStatus::Completed)->count())->toBe(2)
        ->and($queue->size('recall-analysis'))->toBe(0);
});

it('leaves later deliveries available when an earlier Responses request fails', function () {
    config()->set('queue.default', 'database');
    SecureSetting::query()->create([
        'key' => SecureSetting::OPENAI_API_KEY,
        'value' => mockApiKey(),
    ]);
    Http::fakeSequence()->pushStatus(500)->pushStatus(500)->pushStatus(500)->push([
        'id' => 'response-recovered-sibling',
        'model' => 'gpt-test',
        'status' => 'completed',
        'output' => [],
    ]);

    $first = recallPlannerTranscript($this->capture, $this->salesperson, 'first', 'What happens when a call is missed?', 0, 500);
    $second = recallPlannerTranscript($this->capture, $this->customer, 'second', 'We call them back when we can.', 550, 900);
    $this->capture->update(['status' => MeetingCaptureStatus::Ended, 'ended_at' => now()]);
    AnalyzeRecallCapture::dispatch($this->capture->id);

    $queue = Queue::connection('database');
    $worker = app('queue.worker');
    $options = new WorkerOptions(maxTries: 1);
    $worker->process('database', $queue->pop('recall-analysis'), $options);

    $laterDelivery = MeetingAnalysisDelivery::query()->where('conversation_transcript_id', $second->id)->sole();
    expect($laterDelivery->status)->toBe(AnalysisDeliveryStatus::Pending)
        ->and($laterDelivery->attempts)->toBe(0);

    Carbon::setTestNow(now()->addSeconds(2));
    $worker->process('database', $queue->pop('recall-analysis'), $options);
    Carbon::setTestNow(now()->addSeconds(4));
    $worker->process('database', $queue->pop('recall-analysis'), $options);

    $failed = MeetingAnalysisDelivery::query()->where('conversation_transcript_id', $first->id)->sole();
    expect($failed->status)->toBe(AnalysisDeliveryStatus::Failed)
        ->and($failed->attempts)->toBe(3)
        ->and($laterDelivery->fresh()->status)->toBe(AnalysisDeliveryStatus::Completed)
        ->and($laterDelivery->fresh()->attempts)->toBe(1)
        ->and($queue->size('recall-analysis'))->toBe(0);
});

it('supersedes an evolved pain point without changing either evidence record', function () {
    $firstTranscript = recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'pain-1',
        'Limited staffing causes missed calls after hours.',
        0,
        800,
    );
    $secondTranscript = recallPlannerTranscript(
        $this->capture,
        $this->salesperson,
        'pain-2',
        'Those missed calls also lead to lost patients.',
        900,
        1600,
    );
    app(RecallAnalysisTurnPlanner::class)->plan($this->capture, PHP_INT_MAX, true);
    $deliveries = MeetingAnalysisDelivery::query()->orderBy('id')->get();
    $persistence = app(ConversationPersistenceService::class);

    $first = $persistence->persistInsight($this->conversation, recallPainInsight(
        $deliveries[0],
        'pain-call-1',
        [$firstTranscript->provider_item_id],
        'Limited staffing causes missed calls after hours.',
    ));
    $second = $persistence->persistInsight($this->conversation, recallPainInsight(
        $deliveries[1],
        'pain-call-2',
        [$firstTranscript->provider_item_id, $secondTranscript->provider_item_id],
        'Limited staffing causes missed calls and lost patients after hours.',
    ));

    expect(ConversationInsight::query()->count())->toBe(2)
        ->and($first->fresh()->metadata['superseded_by_insight_id'])->toBe($second->id)
        ->and($second->fresh()->metadata['supersedes_insight_id'])->toBe($first->id)
        ->and($first->fresh()->metadata['evidence_item_ids'])->toBe(['pain-1'])
        ->and($second->fresh()->metadata['evidence_item_ids'])->toBe(['pain-1', 'pain-2']);

    $feed = app(RecallCopilotInsightFeed::class)->page($this->capture, 0, 100);

    expect($feed['ui_tools'])->toHaveCount(1)
        ->and($feed['ui_tools'][0]['call_id'])->toBe('pain-call-2');

    $replay = $persistence->persistInsight($this->conversation, [
        ...recallPainInsight(
            $deliveries[1],
            'pain-call-replay',
            ['pain-1', 'pain-2'],
            'Limited staffing causes missed calls and lost patients after hours.',
        ),
    ]);

    expect($replay->id)->toBe($second->id)
        ->and(ConversationInsight::query()->count())->toBe(2);

    recallPlannerTranscript(
        $this->capture,
        $this->customer,
        'pain-3',
        'The missed-call volume is highest during lunch.',
        1700,
        2200,
    );
    app(RecallAnalysisTurnPlanner::class)->plan($this->capture, PHP_INT_MAX, true);
    $latestDelivery = MeetingAnalysisDelivery::query()->latest('id')->firstOrFail();

    expect($latestDelivery->evidence_snapshot['canonical_insights'])->toHaveCount(1)
        ->and($latestDelivery->evidence_snapshot['canonical_insights'][0]['id'])->toBe($second->id);
});

it('updates the finalized session from the latest persisted server intelligence', function () {
    $this->capture->update([
        'status' => MeetingCaptureStatus::Ended,
        'ended_at' => now()->addMinute(),
    ]);
    $persistence = app(ConversationPersistenceService::class);
    $persistence->finalizeFromCapture($this->capture->fresh());

    $first = $persistence->persistInsight($this->conversation, recallCustomerIntelligence(
        'intelligence-1',
        45,
        'research',
        'Discovery',
        'neutral',
        now()->getTimestampMs(),
    ));
    $second = $persistence->persistInsight($this->conversation, recallCustomerIntelligence(
        'intelligence-2',
        78,
        'evaluation',
        'Evaluation',
        'positive',
        now()->addSecond()->getTimestampMs(),
    ));

    $session = $this->conversation->fresh();
    $persistedEngagement = $this->conversation->insights()
        ->reorder('captured_at', 'desc')
        ->orderByDesc('id')
        ->get()
        ->map(fn (ConversationInsight $insight) => [
            $insight->data['engagementLevel'],
            $insight->captured_at->format('H:i:s.u'),
        ])
        ->all();

    expect($persistedEngagement[0][0])->toBe(78)
        ->and($first->fresh()->metadata['superseded_by_insight_id'])->toBe($second->id)
        ->and($second->fresh()->metadata['supersedes_insight_id'])->toBe($first->id)
        ->and($session->final_engagement_level)->toBe(78)
        ->and($session->final_intent)->toBe('evaluation')
        ->and($session->final_buying_stage)->toBe('Evaluation')
        ->and($session->final_sentiment)->toBe('positive')
        ->and($session->total_insights)->toBe(1);
});

it('keeps only the latest evolving talk track active in finalized metrics', function () {
    $this->capture->update([
        'status' => MeetingCaptureStatus::Ended,
        'ended_at' => now()->addMinute(),
    ]);
    $persistence = app(ConversationPersistenceService::class);
    $persistence->finalizeFromCapture($this->capture->fresh());

    $first = $persistence->persistInsight($this->conversation, recallTalkTrack(
        'talk-track-1',
        'Ask how missed calls affect front desk capacity.',
        'Connect the operational pain to staffing pressure.',
        now()->getTimestampMs(),
    ));
    $second = $persistence->persistInsight($this->conversation, recallTalkTrack(
        'talk-track-2',
        'Ask how missed calls affect front desk staffing capacity.',
        'Connect the operational pain to staffing pressure and patient loss.',
        now()->addSecond()->getTimestampMs(),
    ));

    expect($first->fresh()->metadata['superseded_by_insight_id'])->toBe($second->id)
        ->and($second->fresh()->metadata['supersedes_insight_id'])->toBe($first->id)
        ->and($this->conversation->fresh()->total_insights)->toBe(1);
});

function recallPlannerParticipant(
    MeetingCaptureSession $capture,
    string $providerId,
    string $displayName,
    SalesRole $role,
): MeetingParticipant {
    return MeetingParticipant::query()->create([
        'meeting_capture_session_id' => $capture->id,
        'provider_participant_id' => $providerId,
        'display_name' => $displayName,
        'is_bot' => false,
        'sales_role' => $role,
    ]);
}

function recallPlannerTranscript(
    MeetingCaptureSession $capture,
    MeetingParticipant $participant,
    string $itemId,
    string $text,
    int $start,
    int $end,
): ConversationTranscript {
    return ConversationTranscript::query()->create([
        'session_id' => $capture->conversation_session_id,
        'speaker' => $participant->sales_role->value,
        'source_stream' => 'recall',
        'text' => $text,
        'spoken_at' => now()->addMilliseconds($start),
        'status' => 'final',
        'order_index' => $start + 1,
        'meeting_capture_session_id' => $capture->id,
        'meeting_participant_id' => $participant->id,
        'provider' => MeetingProvider::Recall,
        'provider_item_id' => $itemId,
        'started_offset_ms' => $start,
        'ended_offset_ms' => $end,
        'analysis_state' => 'pending',
    ]);
}

function recallPainInsight(
    MeetingAnalysisDelivery $delivery,
    string $callId,
    array $evidenceItemIds,
    string $text,
): array {
    return [
        'insight_type' => 'pain_point',
        'tool_call_id' => $callId,
        'card_type' => 'pain_point',
        'analysis_delivery_id' => $delivery->id,
        'evidence_item_ids' => $evidenceItemIds,
        'data' => [
            'text' => $text,
            'category' => 'Operations',
            'severity' => 'high',
        ],
        'metadata' => [
            'analysis_delivery_id' => $delivery->id,
            'analysis_driver' => 'responses',
        ],
        'captured_at' => now()->getTimestampMs(),
    ];
}

function recallCustomerIntelligence(
    string $callId,
    int $engagement,
    string $intent,
    string $stage,
    string $sentiment,
    int $capturedAt,
): array {
    return [
        'insight_type' => 'customer_intelligence',
        'tool_call_id' => $callId,
        'card_type' => 'customer_intelligence',
        'data' => [
            'intent' => $intent,
            'buyingStage' => $stage,
            'sentiment' => $sentiment,
            'engagementLevel' => $engagement,
        ],
        'metadata' => ['analysis_driver' => 'responses'],
        'captured_at' => $capturedAt,
    ];
}

function recallTalkTrack(
    string $callId,
    string $text,
    string $reason,
    int $capturedAt,
): array {
    return [
        'insight_type' => 'talk_track',
        'tool_call_id' => $callId,
        'card_type' => 'talk_track',
        'data' => [
            'text' => $text,
            'reason' => $reason,
            'priority' => 'high',
        ],
        'metadata' => ['analysis_driver' => 'responses'],
        'captured_at' => $capturedAt,
    ];
}

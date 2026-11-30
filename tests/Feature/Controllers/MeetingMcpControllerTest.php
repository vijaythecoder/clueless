<?php

use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Enums\SalesRole;
use App\Models\ConversationInsight;
use App\Models\ConversationSession;
use App\Models\ConversationTranscript;
use App\Models\McpToolApproval;
use App\Models\McpToolConfig;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use App\Models\MeetingParticipant;
use App\Services\ApiKeyService;
use App\Services\McpResponsePersistenceService;
use App\Services\SalesToolRegistry;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Http;

uses(RefreshDatabase::class);

function mcpApprovalFixture(): array
{
    $conversation = ConversationSession::factory()->ongoing()->create([
        'customer_name' => 'Ada',
        'customer_company' => 'Analytical Engines',
        'template_used' => null,
    ]);
    $capture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => $conversation->id,
        'provider' => MeetingProvider::Recall,
        'status' => MeetingCaptureStatus::Active,
        'idempotency_key' => (string) str()->uuid(),
    ]);
    $participant = MeetingParticipant::query()->create([
        'meeting_capture_session_id' => $capture->id,
        'provider_participant_id' => 'customer-1',
        'display_name' => 'Ada',
        'is_bot' => false,
        'sales_role' => SalesRole::Customer,
    ]);
    $transcript = ConversationTranscript::query()->create([
        'session_id' => $conversation->id,
        'meeting_capture_session_id' => $capture->id,
        'meeting_participant_id' => $participant->id,
        'provider' => MeetingProvider::Recall,
        'provider_item_id' => 'recall-item-7',
        'speaker' => SalesRole::Customer,
        'source_stream' => 'recall',
        'text' => 'Our reporting process takes two days every week.',
        'spoken_at' => now(),
        'status' => 'final',
        'order_index' => 1,
    ]);
    $delivery = MeetingAnalysisDelivery::query()->create([
        'meeting_capture_session_id' => $capture->id,
        'conversation_transcript_id' => $transcript->id,
        'status' => 'completed',
        'attempts' => 1,
        'completed_at' => now(),
        'evidence_snapshot' => [
            'current_provider_item_id' => 'recall-item-7',
            'prior_provider_item_ids' => [],
        ],
    ]);
    $config = McpToolConfig::query()->create([
        'name' => 'CRM',
        'server_label' => 'crm',
        'server_url' => 'https://crm.example.com/mcp',
        'allowed_tools' => ['update_contact'],
        'require_approval' => 'always',
        'trust_status' => 'unverified',
        'is_enabled' => true,
        'is_read_only' => false,
    ]);
    $registry = app(SalesToolRegistry::class);
    $requestInput = [[
        'role' => 'user',
        'content' => [[
            'type' => 'input_text',
            'text' => 'Analyze recall-item-7: Our reporting process takes two days every week.',
        ]],
    ]];
    $requestTools = $registry->recallResponsesTools();
    $originalOutput = [
        [
            'id' => 'reasoning_initial',
            'type' => 'reasoning',
            'encrypted_content' => 'encrypted-reasoning-state',
            'summary' => [],
        ],
        [
            'id' => 'mcpr_update_contact',
            'type' => 'mcp_approval_request',
            'server_label' => 'crm',
            'name' => 'update_contact',
            'arguments' => '{"contact_id":"123","note":"Interested"}',
        ],
    ];
    $approval = McpToolApproval::query()->create([
        'meeting_capture_session_id' => $capture->id,
        'meeting_analysis_delivery_id' => $delivery->id,
        'mcp_tool_config_id' => $config->id,
        'openai_response_id' => 'resp_initial',
        'approval_request_id' => 'mcpr_update_contact',
        'server_label' => 'crm',
        'tool_name' => 'update_contact',
        'arguments' => ['contact_id' => '123', 'note' => 'Interested'],
        'original_request_input' => $requestInput,
        'original_request_tools' => $requestTools,
        'original_response_output' => $originalOutput,
        'connection_fingerprint' => $registry->connectionFingerprint($config->toArray()),
        'tool_fingerprint' => $registry->approvalToolFingerprint($config, 'update_contact'),
        'status' => 'pending',
        'requested_at' => now(),
    ]);

    return compact('conversation', 'capture', 'delivery', 'config', 'approval');
}

test('approval continuation preserves evidence and creates durable MCP events', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    ['conversation' => $conversation, 'capture' => $capture, 'approval' => $approval]
        = mcpApprovalFixture();
    $approval->update(['original_request_input' => [
        ...$approval->original_request_input,
        [
            'id' => 'mcpr_prior_request',
            'type' => 'mcp_approval_request',
            'server_label' => 'crm',
            'name' => 'update_contact',
            'arguments' => '{"contact_id":"90"}',
        ],
        [
            'type' => 'mcp_approval_response',
            'approval_request_id' => 'mcpr_prior_request',
            'approve' => false,
        ],
    ]]);
    Http::fake([
        'api.openai.com/v1/responses' => function ($request) {
            $input = $request->data()['input'];
            $serialized = json_encode($input);

            expect($serialized)
                ->toContain('recall-item-7')
                ->toContain('Our reporting process takes two days every week.')
                ->toContain('mcp_approval_request')
                ->toContain('mcp_approval_response')
                ->toContain('encrypted-reasoning-state');

            expect($request->data()['include'])->toBe(['reasoning.encrypted_content'])
                ->and($request->data()['parallel_tool_calls'])->toBeFalse()
                ->and(collect($input)->where('type', 'mcp_approval_response')->values()->all())->toBe([
                    ['type' => 'mcp_approval_response', 'approval_request_id' => 'mcpr_prior_request', 'approve' => false],
                    ['type' => 'mcp_approval_response', 'approve' => true, 'approval_request_id' => 'mcpr_update_contact'],
                ]);

            return Http::response([
                'id' => 'resp_continuation',
                'status' => 'completed',
                'model' => 'gpt-5.6-luna',
                'usage' => [
                    'input_tokens' => 120,
                    'output_tokens' => 30,
                    'total_tokens' => 150,
                ],
                'output' => [
                    [
                        'id' => 'mcp_call_update_contact',
                        'type' => 'mcp_call',
                        'server_label' => 'crm',
                        'name' => 'update_contact',
                        'arguments' => '{"contact_id":"123","note":"Interested"}',
                        'output' => '{"updated":true}',
                        'error' => null,
                    ],
                    [
                        'type' => 'function_call',
                        'name' => 'capture_pain_point',
                        'call_id' => 'call_pain',
                        'arguments' => json_encode([
                            'text' => 'Reporting consumes two days each week.',
                            'category' => 'manual_reporting',
                            'severity' => 'high',
                            'evidence_item_ids' => ['recall-item-7'],
                        ]),
                    ],
                ],
            ]);
        },
    ]);

    $response = $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    );

    $response->assertOk()
        ->assertJsonPath('approval.status', 'approved')
        ->assertJsonPath('events.0.event_type', 'mcp.approval.resolved')
        ->assertJsonPath('events.1.event_type', 'mcp.call.completed')
        ->assertJsonPath('events.1.server_label', 'crm')
        ->assertJsonPath('events.1.tool_name', 'update_contact')
        ->assertJsonPath('events.1.provenance.evidence_item_ids.0', 'recall-item-7')
        ->assertJsonPath('ui_tools.0.context.mcpProvenance.0.openai_item_id', 'mcp_call_update_contact');

    expect(ConversationInsight::query()
        ->where('session_id', $conversation->id)
        ->where('tool_call_id', 'call_pain')
        ->exists())->toBeTrue();

    $storedApproval = DB::table('mcp_tool_approvals')->where('id', $approval->id)->first();
    expect($storedApproval->original_response_output)
        ->not->toContain('encrypted-reasoning-state');

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertOk();
    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => false],
    )->assertConflict();

    Http::assertSentCount(1);

    $this->getJson("/meeting-captures/{$capture->id}/mcp-events?after=0")
        ->assertOk()
        ->assertJsonCount(2, 'events')
        ->assertJsonPath('events.1.arguments.contact_id', '123')
        ->assertJsonPath('events.1.output', '{"updated":true}')
        ->assertJsonPath('events.0.approval.action_url', "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision");
});

test('legacy unanswered sibling approvals are blocked before any continuation is sent', function (string $contextField) {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    ['capture' => $capture, 'approval' => $approval] = mcpApprovalFixture();
    $approval->update([$contextField => [
        ...$approval->{$contextField},
        [
            'id' => 'mcpr_unanswered_sibling',
            'type' => 'mcp_approval_request',
            'server_label' => 'crm',
            'name' => 'update_contact',
            'arguments' => '{"contact_id":"999"}',
        ],
    ]]);
    Http::fake();

    $decisionUrl = "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision";
    $this->postJson($decisionUrl, ['approve' => true])->assertConflict()
        ->assertJsonPath('error.type', 'parallel_mcp_approvals_unsupported');
    $this->postJson($decisionUrl, ['approve' => false])->assertConflict();

    expect($approval->fresh()->status)->toBe('failed')
        ->and($approval->fresh()->processing_token)->toBeNull()
        ->and($approval->fresh()->failure_code)->toBe('parallel_mcp_approvals_unsupported');
    $this->getJson("/meeting-captures/{$capture->id}/mcp-events")
        ->assertOk()
        ->assertJsonCount(1, 'events')
        ->assertJsonPath('events.0.event_type', 'mcp.approval.failed');
    Http::assertNothingSent();
})->with(['original_response_output', 'original_request_input']);

test('ambiguous approval continuation failure is terminal and attempted exactly once', function (int $status) {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    ['capture' => $capture, 'approval' => $approval] = mcpApprovalFixture();
    Http::fake([
        'api.openai.com/v1/responses' => Http::response([
            'error' => ['type' => 'server_error'],
        ], $status),
    ]);

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertConflict()
        ->assertJsonPath('error.type', 'mcp_approval_outcome_unknown');

    $approval->refresh();

    expect($approval->status)->toBe('outcome_unknown')
        ->and($approval->failure_code)->toBe('ambiguous_upstream_result')
        ->and($approval->outcome_unknown_at)->not->toBeNull();

    Http::assertSentCount(1);

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertConflict();

    Http::assertSentCount(1);
    $this->assertDatabaseHas('mcp_events', [
        'mcp_tool_approval_id' => $approval->id,
        'event_type' => 'mcp.approval.outcome_unknown',
        'status' => 'outcome_unknown',
    ]);
})->with([429, 500]);

test('connection failures are terminal and never retried automatically', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    ['capture' => $capture, 'approval' => $approval] = mcpApprovalFixture();
    $attempts = 0;
    Http::fake(function () use (&$attempts) {
        $attempts++;
        throw new ConnectionException('connection lost');
    });

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertConflict()
        ->assertJsonPath('error.type', 'mcp_approval_outcome_unknown');

    expect($attempts)->toBe(1)
        ->and($approval->fresh()->status)->toBe('outcome_unknown');
});

test('deterministic pre-execution rejection returns the approval to pending', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    ['capture' => $capture, 'approval' => $approval] = mcpApprovalFixture();
    Http::fake([
        'api.openai.com/v1/responses' => Http::response([
            'error' => ['type' => 'invalid_request_error', 'code' => 'invalid_input'],
        ], 400),
    ]);

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertStatus(502)
        ->assertJsonPath('error.type', 'invalid_request_error');

    expect($approval->fresh()->status)->toBe('pending')
        ->and($approval->fresh()->processing_token)->toBeNull()
        ->and($approval->fresh()->failure_code)->toBe('deterministic_upstream_rejection');
});

test('expired processing lease fails closed without re-executing the tool', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    config()->set('openai.mcp.approval_processing_lease_seconds', 30);
    ['capture' => $capture, 'approval' => $approval] = mcpApprovalFixture();
    $approval->update([
        'status' => 'processing',
        'decision' => true,
        'processing_token' => (string) str()->uuid(),
        'processing_started_at' => now()->subMinute(),
    ]);
    Http::fake();

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertConflict()
        ->assertJsonPath('error.type', 'mcp_approval_outcome_unknown');

    Http::assertNothingSent();
    expect($approval->fresh()->status)->toBe('outcome_unknown')
        ->and($approval->fresh()->failure_code)->toBe('processing_lease_expired');
});

test('approval is rejected when its MCP connection changes', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    ['capture' => $capture, 'config' => $config, 'approval' => $approval] = mcpApprovalFixture();
    $config->update(['authorization' => 'rotated-token']);
    Http::fake();

    $this->postJson(
        "/meeting-captures/{$capture->id}/mcp-approvals/{$approval->id}/decision",
        ['approve' => true],
    )->assertConflict()
        ->assertJsonPath('error.type', 'mcp_approval_context_changed');

    Http::assertNothingSent();
    expect($approval->fresh()->status)->toBe('failed')
        ->and($approval->fresh()->failure_code)->toBe('approval_context_changed');
});

test('runtime MCP catalog changes invalidate trust instead of renewing it', function () {
    ['capture' => $capture, 'delivery' => $delivery, 'config' => $config]
        = mcpApprovalFixture();
    $registry = app(SalesToolRegistry::class);
    $snapshot = $registry->buildCapabilitySnapshot($config->toArray(), [[
        'name' => 'update_contact',
        'annotations' => ['readOnlyHint' => true, 'destructiveHint' => false],
    ]]);
    $config->update([
        'capability_snapshot' => $snapshot,
        'capability_attestation' => $registry->attestCapabilitySnapshot($snapshot),
        'trust_status' => 'trusted',
        'require_approval' => 'never',
        'is_read_only' => true,
    ]);

    app(McpResponsePersistenceService::class)->persist($capture, $delivery, [
        'response_id' => 'resp_catalog_changed',
        'model' => 'gpt-5.6-luna',
        'mcp_list_tools' => [[
            'id' => 'mcpl_changed',
            'type' => 'mcp_list_tools',
            'server_label' => 'crm',
            'tools' => [[
                'name' => 'update_contact',
                'annotations' => ['readOnlyHint' => false, 'destructiveHint' => true],
            ]],
        ]],
        'mcp_calls' => [],
        'mcp_approval_requests' => [],
    ]);

    $config->refresh();

    expect($config->trust_status)->toBe('unverified')
        ->and($config->capability_attestation)->toBeNull()
        ->and($config->require_approval)->toBe('always')
        ->and($config->is_read_only)->toBeFalse();
});

test('approval persistence encrypts the complete original Responses output', function () {
    ['capture' => $capture, 'delivery' => $delivery, 'config' => $config]
        = mcpApprovalFixture();
    $registry = app(SalesToolRegistry::class);
    $requestTools = $registry->recallResponsesTools();
    $output = [
        [
            'id' => 'reasoning_persisted',
            'type' => 'reasoning',
            'encrypted_content' => 'encrypted-reasoning-to-store',
            'summary' => [],
        ],
        [
            'id' => 'mcpr_persisted',
            'type' => 'mcp_approval_request',
            'server_label' => 'crm',
            'name' => 'update_contact',
            'arguments' => ['contact_id' => '456'],
        ],
    ];

    app(McpResponsePersistenceService::class)->persist($capture, $delivery, [
        'response_id' => 'resp_persisted',
        'model' => 'gpt-5.6-luna',
        'output' => $output,
        'approval_context' => [
            'request_input' => [[
                'role' => 'user',
                'content' => [['type' => 'input_text', 'text' => 'Update contact 456.']],
            ]],
            'request_tools' => $requestTools,
        ],
        'mcp_list_tools' => [],
        'mcp_calls' => [],
        'mcp_approval_requests' => [[
            'id' => 'mcpr_persisted',
            'server_label' => 'crm',
            'name' => 'update_contact',
            'arguments' => ['contact_id' => '456'],
        ]],
    ]);

    $approval = McpToolApproval::query()
        ->where('approval_request_id', 'mcpr_persisted')
        ->firstOrFail();
    $stored = DB::table('mcp_tool_approvals')->where('id', $approval->id)->first();

    expect($stored->original_response_output)
        ->not->toContain('encrypted-reasoning-to-store')
        ->and($approval->original_response_output)->toBe($output)
        ->and($approval->connection_fingerprint)
        ->toBe($registry->connectionFingerprint($config->toArray()))
        ->and($approval->tool_fingerprint)
        ->toBe($registry->approvalToolFingerprint($config, 'update_contact'));
});

test('an upstream parallel approval batch is recorded without actionable requests', function () {
    ['capture' => $capture, 'delivery' => $delivery, 'approval' => $original] = mcpApprovalFixture();
    $requests = [
        ['id' => 'mcpr_batch_1', 'server_label' => 'crm', 'name' => 'update_contact', 'arguments' => ['contact_id' => '111']],
        ['id' => 'mcpr_batch_2', 'server_label' => 'crm', 'name' => 'update_contact', 'arguments' => ['contact_id' => '222']],
    ];

    app(McpResponsePersistenceService::class)->persist($capture, $delivery, [
        'response_id' => 'resp_parallel_batch',
        'model' => 'gpt-test',
        'output' => array_map(fn (array $item): array => ['type' => 'mcp_approval_request', ...$item], $requests),
        'approval_context' => [
            'request_input' => $original->original_request_input,
            'request_tools' => $original->original_request_tools,
        ],
        'mcp_approval_requests' => $requests,
    ]);

    expect(McpToolApproval::query()->where('openai_response_id', 'resp_parallel_batch')->pluck('status')->all())
        ->toBe(['failed', 'failed']);
    $this->getJson("/meeting-captures/{$capture->id}/mcp-events")
        ->assertOk()
        ->assertJsonCount(2, 'events')
        ->assertJsonPath('events.0.event_type', 'mcp.approval.failed')
        ->assertJsonPath('events.1.event_type', 'mcp.approval.failed');
});

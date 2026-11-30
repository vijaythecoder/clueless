<?php

use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Enums\SalesRole;
use App\Exceptions\MissingOpenAIKeyException;
use App\Exceptions\OpenAIResponsesException;
use App\Models\ConversationSession;
use App\Models\ConversationTranscript;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use App\Models\MeetingParticipant;
use App\Services\ApiKeyService;
use App\Services\CopilotSessionService;
use App\Services\McpAnalysisContextService;
use App\Services\MeetingAnalysisContextService;
use App\Services\OpenAIResponsesService;
use App\Services\SalesToolRegistry;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Http;

uses(RefreshDatabase::class);

function responsesServiceForTest(?string $apiKey = null, ?array $responseTools = null): array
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
        'provider_item_id' => 'item-1',
        'speaker' => SalesRole::Customer,
        'source_stream' => 'recall',
        'text' => 'Our reporting is entirely manual.',
        'spoken_at' => now(),
        'status' => 'final',
        'order_index' => 1,
        'started_offset_ms' => 100,
        'ended_offset_ms' => 200,
    ]);
    $delivery = MeetingAnalysisDelivery::query()->create([
        'meeting_capture_session_id' => $capture->id,
        'conversation_transcript_id' => $transcript->id,
        'status' => 'processing',
        'lease_token' => (string) str()->uuid(),
        'leased_at' => now(),
        'attempts' => 1,
        'evidence_snapshot' => [
            'current_provider_item_id' => 'item-1',
            'prior_provider_item_ids' => [],
        ],
    ]);

    $keys = Mockery::mock(ApiKeyService::class);
    $keys->shouldReceive('getApiKey')->andReturn($apiKey);
    $sessions = Mockery::mock(CopilotSessionService::class);
    $sessions->shouldReceive('instructionsFor')->andReturn('Silent copilot instructions.');
    $tools = Mockery::mock(SalesToolRegistry::class);
    $tools->shouldReceive('recallResponsesTools')->andReturn($responseTools ?? [[
        'type' => 'function',
        'name' => 'capture_pain_point',
        'description' => 'Capture pain.',
        'parameters' => [
            'type' => 'object',
            'properties' => [],
            'required' => [],
            'additionalProperties' => false,
        ],
    ]]);
    $context = new MeetingAnalysisContextService;

    return [
        new OpenAIResponsesService(
            $keys,
            $sessions,
            $tools,
            $context,
            new McpAnalysisContextService,
        ),
        $delivery,
    ];
}

it('requires a server-side OpenAI key for Recall Responses analysis', function () {
    [$service, $delivery] = responsesServiceForTest();

    expect(fn () => $service->analyze($delivery))
        ->toThrow(MissingOpenAIKeyException::class);
});

it('only keeps parallel tool calls when the analysis cannot require approval', function (array $tools, bool $parallel) {
    Http::fake(fn () => Http::response([
        'id' => 'resp_serial_policy',
        'status' => 'completed',
        'model' => 'gpt-test',
        'output' => [],
    ]));
    [$service, $delivery] = responsesServiceForTest(mockApiKey(), $tools);

    $service->analyze($delivery);

    Http::assertSent(fn ($request) => $request->data()['parallel_tool_calls'] === $parallel);
})->with([
    'no remote tools' => [[], true],
    'trusted read-only tools' => [[[
        'type' => 'mcp',
        'server_label' => 'docs',
        'server_url' => 'https://example.com/mcp',
        'allowed_tools' => ['search_docs'],
        'require_approval' => 'never',
    ]], true],
    'selective approvals' => [[[
        'type' => 'mcp',
        'server_label' => 'crm',
        'server_url' => 'https://example.com/mcp',
        'allowed_tools' => ['search_contacts', 'update_contact'],
        'require_approval' => ['never' => ['tool_names' => ['search_contacts']]],
    ]], false],
]);

it('round trips MCP list and hosted tool search items across stateless Recall turns', function () {
    $responseTools = [
        ['type' => 'tool_search'],
        [
            'type' => 'mcp',
            'server_label' => 'sales_docs',
            'server_description' => 'Search sales documentation.',
            'server_url' => 'https://example.com/mcp',
            'defer_loading' => true,
            'allowed_tools' => ['search_docs'],
            'require_approval' => 'always',
        ],
    ];
    Http::fakeSequence()
        ->push([
            'id' => 'resp_first',
            'status' => 'completed',
            'model' => 'gpt-5.6-luna',
            'output' => [
                [
                    'id' => 'mcpl_docs',
                    'type' => 'mcp_list_tools',
                    'server_label' => 'sales_docs',
                    'tools' => [[
                        'name' => 'search_docs',
                        'description' => 'Search docs.',
                        'input_schema' => ['type' => 'object'],
                        'annotations' => ['readOnlyHint' => true],
                    ]],
                ],
                [
                    'type' => 'tool_search_call',
                    'execution' => 'server',
                    'call_id' => null,
                    'status' => 'completed',
                    'arguments' => ['paths' => ['sales_docs']],
                ],
                [
                    'type' => 'tool_search_output',
                    'execution' => 'server',
                    'call_id' => null,
                    'status' => 'completed',
                    'tools' => [[
                        'type' => 'mcp',
                        'server_label' => 'sales_docs',
                        'server_description' => 'Search sales documentation.',
                        'server_url' => 'https://example.com/mcp',
                        'defer_loading' => true,
                    ]],
                ],
            ],
            'usage' => [],
        ])
        ->push([
            'id' => 'resp_second',
            'status' => 'completed',
            'model' => 'gpt-5.6-luna',
            'output' => [],
            'usage' => [],
        ]);
    [$service, $delivery] = responsesServiceForTest(mockApiKey(), $responseTools);

    $service->analyze($delivery);
    $service->analyze($delivery);

    $requests = Http::recorded();
    $secondInput = $requests[1][0]->data()['input'];

    expect(collect($secondInput)->pluck('type')->filter()->values()->all())
        ->toBe([
            'mcp_list_tools',
            'tool_search_call',
            'tool_search_output',
        ]);
});

it('requests encrypted reasoning and returns complete stateless approval history', function () {
    Http::fake([
        'api.openai.com/v1/responses' => function ($request) {
            expect($request->data()['include'])->toBe(['reasoning.encrypted_content'])
                ->and($request->data()['parallel_tool_calls'])->toBeFalse()
                ->and($request->data()['store'])->toBeFalse();

            return Http::response([
                'id' => 'resp_approval_request',
                'status' => 'completed',
                'model' => 'gpt-5.6-luna',
                'output' => [
                    [
                        'id' => 'reasoning_1',
                        'type' => 'reasoning',
                        'encrypted_content' => 'encrypted-reasoning-state',
                        'summary' => [],
                    ],
                    [
                        'id' => 'mcpr_1',
                        'type' => 'mcp_approval_request',
                        'server_label' => 'crm',
                        'name' => 'update_contact',
                        'arguments' => '{"contact_id":"123"}',
                    ],
                ],
                'usage' => [],
            ]);
        },
    ]);
    [$service, $delivery] = responsesServiceForTest(mockApiKey(), [[
        'type' => 'mcp',
        'server_label' => 'crm',
        'server_url' => 'https://crm.example.com/mcp',
        'allowed_tools' => ['update_contact'],
        'require_approval' => 'always',
    ]]);

    $result = $service->analyze($delivery);

    expect($result['output'][0]['encrypted_content'])->toBe('encrypted-reasoning-state')
        ->and($result['output'][1]['id'])->toBe('mcpr_1')
        ->and($result['approval_context']['request_input'])->toBeArray()
        ->and($result['approval_context']['request_tools'][0]['server_label'])->toBe('crm');
});

it('sanitizes Responses API errors without retaining provider messages', function () {
    config()->set('openai.recall_analysis.retries', 0);
    Http::fake([
        '*' => Http::response([
            'error' => [
                'type' => 'invalid_request_error',
                'code' => 'invalid_tool',
                'param' => 'tools.0',
                'message' => 'Rejected secret credential',
            ],
            'secret' => 'provider-secret',
        ], 400),
    ]);
    [$service, $delivery] = responsesServiceForTest(mockApiKey());

    try {
        $service->analyze($delivery);
        $this->fail('Expected OpenAIResponsesException.');
    } catch (OpenAIResponsesException $exception) {
        expect($exception->statusCode())->toBe(400)
            ->and($exception->safePayload())->toBe([
                'error' => [
                    'type' => 'invalid_request_error',
                    'code' => 'invalid_tool',
                    'param' => 'tools.0',
                ],
            ])
            ->and(json_encode($exception->safePayload()))->not->toContain('secret');
    }
});

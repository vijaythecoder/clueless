<?php

use App\Models\McpToolConfig;
use App\Services\ApiKeyService;
use Illuminate\Support\Facades\Http;

test('sales tool test issues a short-lived client secret without exposing long-lived credentials', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());

    config()->set([
        'openai.realtime.tool_test_timeout' => 3,
        'openai.realtime.tool_test_connect_timeout' => 2,
        'openai.realtime.tool_test_client_secret_ttl' => 60,
    ]);

    $tool = McpToolConfig::create([
        'name' => 'Private Sales Docs',
        'server_label' => 'private_sales_docs',
        'server_url' => 'https://example.com/mcp',
        'authorization' => 'oauth-secret-token',
        'headers' => ['X-Private-Key' => 'private-header-secret'],
        'allowed_tools' => ['search_docs'],
        'require_approval' => 'never',
        'is_enabled' => true,
        'is_read_only' => true,
    ]);

    $seenOptions = [];
    Http::globalMiddleware(function (callable $handler) use (&$seenOptions) {
        return function ($request, array $options) use ($handler, &$seenOptions) {
            $seenOptions = $options;

            return $handler($request, $options);
        };
    });

    Http::fake([
        'api.openai.com/v1/realtime/client_secrets' => function ($request) {
            $configuredTool = $request->data()['session']['tools'][0];

            expect($configuredTool['authorization'])->toBe('oauth-secret-token')
                ->and($configuredTool['headers']['X-Private-Key'])->toBe('private-header-secret')
                ->and($configuredTool['allowed_tools'])->toBe(['search_docs'])
                ->and($request->data()['expires_after']['seconds'])->toBe(60);

            return Http::response(mockRealtimeClientSecretResponse([
                'value' => 'ek_test_secret',
                'expires_at' => 1735689600,
                'session' => [
                    'id' => 'sess_test',
                ],
            ]));
        },
    ]);

    $response = $this->postJson("/api/sales-tools/{$tool->id}/test");

    $response->assertOk()
        ->assertExactJson([
            'clientSecret' => 'ek_test_secret',
            'expiresAt' => 1735689600,
            'session' => [
                'id' => 'sess_test',
                'model' => 'gpt-realtime-2.1',
                'object' => 'realtime.session',
                'output_modalities' => ['text'],
                'type' => 'realtime',
            ],
        ]);

    expect($seenOptions['timeout'])->toBe(3)
        ->and($seenOptions['connect_timeout'])->toBe(2)
        ->and($response->json('clientSecret'))->toStartWith('ek_')
        ->and($response->getContent())->not->toContain(mockApiKey())
        ->and($response->getContent())->not->toContain('oauth-secret-token')
        ->and($response->getContent())->not->toContain('private-header-secret');
});

test('sales tool test returns a concise sanitized upstream failure', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());

    $tool = McpToolConfig::create([
        'name' => 'Rejected Tool',
        'server_label' => 'rejected_tool',
        'server_url' => 'https://example.com/mcp',
        'authorization' => 'oauth-secret-token',
        'allowed_tools' => ['search_docs'],
        'require_approval' => 'never',
        'is_enabled' => true,
        'is_read_only' => true,
    ]);

    Http::fake([
        '*' => Http::response([
            'error' => [
                'type' => 'invalid_request_error',
                'message' => 'Rejected oauth-secret-token',
            ],
        ], 400),
    ]);

    $response = $this->postJson("/api/sales-tools/{$tool->id}/test");

    $response->assertStatus(502)
        ->assertExactJson([
            'success' => false,
            'message' => 'Unable to prepare this sales tool test.',
        ]);

    expect($response->getContent())->not->toContain('oauth-secret-token');
});

test('sales tool test rejects unsafe saved configs before making a request', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());

    $tool = McpToolConfig::create([
        'name' => 'Unbounded Tool',
        'server_label' => 'unbounded_tool',
        'server_url' => 'https://example.com/mcp',
        'allowed_tools' => [],
        'require_approval' => 'always',
        'is_enabled' => true,
        'is_read_only' => true,
    ]);

    Http::fake();

    $this->postJson("/api/sales-tools/{$tool->id}/test")
        ->assertStatus(422)
        ->assertExactJson([
            'success' => false,
            'message' => 'This sales tool configuration is not safe to test.',
        ]);

    Http::assertNothingSent();
});

test('sales tool test requires an OpenAI API key', function () {
    config()->set('openai.api_key', null);

    $tool = McpToolConfig::create([
        'name' => 'Sales Docs',
        'server_label' => 'sales_docs',
        'server_url' => 'https://example.com/mcp',
        'allowed_tools' => ['search_docs'],
        'require_approval' => 'never',
        'is_enabled' => true,
        'is_read_only' => true,
    ]);

    $this->postJson("/api/sales-tools/{$tool->id}/test")
        ->assertStatus(422)
        ->assertExactJson([
            'success' => false,
            'message' => 'Configure an OpenAI API key before testing sales tools.',
        ]);
});

test('draft MCP discovery uses Responses and never echoes credentials', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    Http::fake([
        'api.openai.com/v1/responses' => function ($request) {
            $tool = $request->data()['tools'][0];

            expect($tool)->toMatchArray([
                'type' => 'mcp',
                'server_label' => 'savvy_intelligence',
                'server_description' => 'Search company knowledge.',
                'server_url' => 'https://intelligence.example.com/mcp',
                'authorization' => 'external-oauth-secret',
                'require_approval' => 'always',
            ])->not->toHaveKey('defer_loading');

            return Http::response([
                'id' => 'resp_discovery',
                'status' => 'completed',
                'output' => [[
                    'id' => 'mcpl_discovery',
                    'type' => 'mcp_list_tools',
                    'server_label' => 'savvy_intelligence',
                    'tools' => [[
                        'name' => 'search_knowledge',
                        'description' => 'Search approved knowledge.',
                        'input_schema' => ['type' => 'object'],
                        'annotations' => [
                            'readOnlyHint' => true,
                            'destructiveHint' => false,
                        ],
                    ]],
                ]],
            ]);
        },
    ]);

    $response = $this->postJson('/api/sales-tools/discover', [
        'server_label' => 'savvy_intelligence',
        'server_description' => 'Search company knowledge.',
        'server_url' => 'https://intelligence.example.com/mcp',
        'authorization' => 'external-oauth-secret',
    ]);

    $response->assertOk()
        ->assertJsonPath('success', true)
        ->assertJsonPath('tools.0.name', 'search_knowledge');

    expect($response->getContent())
        ->not->toContain('external-oauth-secret')
        ->and($response->json('capability_attestation'))->toHaveLength(64);
});

test('saved MCP Responses test persists discovered capabilities and eligibility', function () {
    app(ApiKeyService::class)->setApiKey(mockApiKey());
    $tool = McpToolConfig::create([
        'name' => 'HubSpot',
        'server_label' => 'hubspot',
        'connector_id' => 'connector_hubspot',
        'authorization' => 'hubspot-token',
        'allowed_tools' => ['search_contacts', 'update_contact'],
        'require_approval' => 'always',
        'trust_status' => 'trusted',
        'is_enabled' => true,
        'is_read_only' => false,
    ]);
    Http::fake([
        'api.openai.com/v1/responses' => Http::response([
            'id' => 'resp_hubspot_discovery',
            'status' => 'completed',
            'output' => [[
                'id' => 'mcpl_hubspot',
                'type' => 'mcp_list_tools',
                'server_label' => 'hubspot',
                'tools' => [
                    [
                        'name' => 'search_contacts',
                        'annotations' => [
                            'readOnlyHint' => true,
                            'destructiveHint' => false,
                        ],
                    ],
                    [
                        'name' => 'update_contact',
                        'annotations' => [
                            'readOnlyHint' => false,
                            'destructiveHint' => true,
                        ],
                    ],
                ],
            ]],
        ]),
    ]);

    $response = $this->postJson("/api/sales-tools/{$tool->id}/test-responses");

    $response->assertOk()
        ->assertJsonPath('recall_eligibility.automatic_tools.0', 'search_contacts')
        ->assertJsonPath('recall_eligibility.approval_required_tools.0', 'update_contact');

    $tool->refresh();

    expect($tool->capability_snapshot['tools'])->toHaveCount(2)
        ->and($tool->capability_attestation)->toHaveLength(64)
        ->and($tool->capabilities_discovered_at)->not->toBeNull()
        ->and($tool->is_read_only)->toBeFalse()
        ->and($response->getContent())->not->toContain('hubspot-token');
});

test('changing MCP endpoint identity clears preserved credentials and trust', function () {
    $tool = McpToolConfig::query()->create([
        'name' => 'Original CRM',
        'server_label' => 'original_crm',
        'server_url' => 'https://old.example.com/mcp',
        'authorization' => 'old-access-token',
        'headers' => ['X-Secret' => 'old-header-secret'],
        'oauth_refresh_token' => 'old-refresh-token',
        'oauth_scopes' => ['crm.write'],
        'oauth_metadata' => ['provider' => 'old-provider'],
        'allowed_tools' => ['update_contact'],
        'require_approval' => 'always',
        'trust_status' => 'trusted',
        'is_enabled' => true,
        'is_read_only' => false,
        'capability_snapshot' => ['fingerprint' => str_repeat('a', 64)],
        'capability_attestation' => str_repeat('b', 64),
        'capabilities_discovered_at' => now(),
    ]);

    $this->putJson("/api/sales-tools/{$tool->id}", [
        'name' => 'New CRM',
        'server_label' => 'new_crm',
        'server_url' => 'https://new.example.com/mcp',
        'allowed_tools' => ['update_contact'],
        'require_approval' => 'always',
        'trust_status' => 'unverified',
        'is_enabled' => true,
    ])->assertOk();

    $tool->refresh();

    expect($tool->authorization)->toBeNull()
        ->and($tool->headers)->toBe([])
        ->and($tool->oauth_refresh_token)->toBeNull()
        ->and($tool->oauth_scopes)->toBe([])
        ->and($tool->oauth_metadata)->toBeNull()
        ->and($tool->capability_snapshot)->toBeNull()
        ->and($tool->capability_attestation)->toBeNull()
        ->and($tool->capabilities_discovered_at)->toBeNull()
        ->and($tool->trust_status)->toBe('unverified')
        ->and($tool->require_approval)->toBe('always')
        ->and($tool->is_read_only)->toBeFalse();
});

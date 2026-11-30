<?php

use App\Models\McpToolConfig;
use Illuminate\Support\Facades\Artisan;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

test('MCP adapter tables and configuration columns exist', function () {
    expect(Schema::hasColumns('mcp_tool_configs', [
        'server_description',
        'defer_loading',
        'trust_status',
        'oauth_refresh_token',
        'oauth_token_expires_at',
        'oauth_scopes',
        'oauth_metadata',
        'capability_snapshot',
        'capability_attestation',
        'capabilities_discovered_at',
    ]))->toBeTrue()
        ->and(Schema::hasTable('meeting_mcp_contexts'))->toBeTrue()
        ->and(Schema::hasTable('mcp_tool_executions'))->toBeTrue()
        ->and(Schema::hasTable('mcp_tool_approvals'))->toBeTrue()
        ->and(Schema::hasTable('mcp_events'))->toBeTrue()
        ->and(Schema::hasColumns('mcp_tool_approvals', [
            'original_request_input',
            'original_request_tools',
            'original_response_output',
            'connection_fingerprint',
            'tool_fingerprint',
            'processing_token',
            'processing_started_at',
            'outcome_unknown_at',
            'failure_code',
        ]))->toBeTrue();
});

test('MCP OAuth secrets remain encrypted at rest', function () {
    $config = McpToolConfig::query()->create([
        'name' => 'Encrypted OAuth',
        'server_label' => 'encrypted_oauth',
        'server_url' => 'https://example.com/mcp',
        'authorization' => 'oauth-access-secret',
        'oauth_refresh_token' => 'oauth-refresh-secret',
        'allowed_tools' => ['search'],
        'require_approval' => 'always',
    ]);
    $stored = DB::table('mcp_tool_configs')->where('id', $config->id)->first();

    expect($stored->authorization)->not->toBe('oauth-access-secret')
        ->and($stored->oauth_refresh_token)->not->toBe('oauth-refresh-secret')
        ->and($config->fresh()->authorization)->toBe('oauth-access-secret')
        ->and($config->fresh()->oauth_refresh_token)->toBe('oauth-refresh-secret');
});

test('MCP adapter migration applies to the nativephp SQLite connection', function () {
    $originalDefault = DB::getDefaultConnection();
    $originalDatabase = config('database.connections.nativephp.database');

    try {
        config(['database.connections.nativephp.database' => ':memory:']);
        DB::purge('nativephp');

        expect(Artisan::call('migrate', [
            '--database' => 'nativephp',
            '--force' => true,
        ]))->toBe(0)
            ->and(Schema::connection('nativephp')->hasColumn(
                'mcp_tool_configs',
                'capability_snapshot',
            ))->toBeTrue()
            ->and(Schema::connection('nativephp')->hasTable('meeting_mcp_contexts'))->toBeTrue()
            ->and(Schema::connection('nativephp')->hasTable('mcp_tool_executions'))->toBeTrue()
            ->and(Schema::connection('nativephp')->hasTable('mcp_tool_approvals'))->toBeTrue()
            ->and(Schema::connection('nativephp')->hasTable('mcp_events'))->toBeTrue()
            ->and(Schema::connection('nativephp')->hasColumn(
                'mcp_tool_approvals',
                'original_response_output',
            ))->toBeTrue()
            ->and(Schema::connection('nativephp')->hasColumn(
                'mcp_tool_approvals',
                'outcome_unknown_at',
            ))->toBeTrue();
    } finally {
        DB::setDefaultConnection($originalDefault);
        DB::purge('nativephp');
        config(['database.connections.nativephp.database' => $originalDatabase]);
    }
});

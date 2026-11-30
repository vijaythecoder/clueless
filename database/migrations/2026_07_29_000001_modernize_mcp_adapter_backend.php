<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('mcp_tool_configs', function (Blueprint $table) {
            $table->text('server_description')->nullable();
            $table->boolean('defer_loading')->default(false);
            $table->string('trust_status')->default('unverified');
            $table->text('oauth_refresh_token')->nullable();
            $table->timestamp('oauth_token_expires_at')->nullable();
            $table->json('oauth_scopes')->nullable();
            $table->text('oauth_metadata')->nullable();
            $table->json('capability_snapshot')->nullable();
            $table->char('capability_attestation', 64)->nullable();
            $table->timestamp('capabilities_discovered_at')->nullable();

            $table->index(['is_enabled', 'trust_status']);
        });

        Schema::create('meeting_mcp_contexts', function (Blueprint $table) {
            $table->uuid('id')->primary();
            $table->foreignUuid('meeting_capture_session_id')->unique()->constrained()->cascadeOnDelete();
            $table->char('tool_fingerprint', 64);
            $table->json('context_items')->nullable();
            $table->string('last_response_id')->nullable();
            $table->timestamp('last_response_at')->nullable();
            $table->timestamps();
        });

        Schema::create('mcp_tool_executions', function (Blueprint $table) {
            $table->uuid('id')->primary();
            $table->foreignUuid('meeting_capture_session_id')->constrained()->cascadeOnDelete();
            $table->foreignId('meeting_analysis_delivery_id')->nullable()->constrained()->nullOnDelete();
            $table->foreignUuid('mcp_tool_config_id')->nullable()->constrained()->nullOnDelete();
            $table->string('openai_response_id');
            $table->string('openai_item_id')->unique();
            $table->string('server_label');
            $table->string('tool_name');
            $table->string('call_id')->nullable();
            $table->string('status');
            $table->text('arguments')->nullable();
            $table->longText('output')->nullable();
            $table->json('error')->nullable();
            $table->json('provenance');
            $table->timestamp('started_at')->nullable();
            $table->timestamp('completed_at')->nullable();
            $table->timestamps();

            $table->index(['meeting_capture_session_id', 'status']);
            $table->index(['server_label', 'tool_name']);
        });

        Schema::create('mcp_tool_approvals', function (Blueprint $table) {
            $table->uuid('id')->primary();
            $table->foreignUuid('meeting_capture_session_id')->constrained()->cascadeOnDelete();
            $table->foreignId('meeting_analysis_delivery_id')->nullable()->constrained()->nullOnDelete();
            $table->foreignUuid('mcp_tool_config_id')->nullable()->constrained()->nullOnDelete();
            $table->string('openai_response_id');
            $table->string('approval_request_id')->unique();
            $table->string('server_label');
            $table->string('tool_name');
            $table->text('arguments')->nullable();
            $table->string('status')->default('pending');
            $table->boolean('decision')->nullable();
            $table->string('continuation_response_id')->nullable();
            $table->longText('continuation_payload')->nullable();
            $table->timestamp('requested_at');
            $table->timestamp('decided_at')->nullable();
            $table->timestamps();

            $table->index(['meeting_capture_session_id', 'status']);
        });

        Schema::create('mcp_events', function (Blueprint $table) {
            $table->id();
            $table->foreignUuid('meeting_capture_session_id')->constrained()->cascadeOnDelete();
            $table->foreignUuid('mcp_tool_execution_id')->nullable()->constrained()->nullOnDelete();
            $table->foreignUuid('mcp_tool_approval_id')->nullable()->constrained()->nullOnDelete();
            $table->foreignId('meeting_analysis_delivery_id')->nullable()->constrained()->nullOnDelete();
            $table->char('deduplication_key', 64)->unique();
            $table->string('event_type');
            $table->string('server_label');
            $table->string('tool_name')->nullable();
            $table->string('call_id')->nullable();
            $table->text('arguments')->nullable();
            $table->longText('output')->nullable();
            $table->json('error')->nullable();
            $table->string('status');
            $table->json('provenance');
            $table->timestamp('occurred_at');
            $table->timestamps();

            $table->index(['meeting_capture_session_id', 'id']);
            $table->index(['event_type', 'status']);
        });
    }

    public function down(): void
    {
        Schema::dropIfExists('mcp_events');
        Schema::dropIfExists('mcp_tool_approvals');
        Schema::dropIfExists('mcp_tool_executions');
        Schema::dropIfExists('meeting_mcp_contexts');

        Schema::table('mcp_tool_configs', function (Blueprint $table) {
            $table->dropIndex(['is_enabled', 'trust_status']);
            $table->dropColumn([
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
            ]);
        });
    }
};

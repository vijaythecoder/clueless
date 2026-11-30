<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('mcp_tool_approvals', function (Blueprint $table) {
            $table->longText('original_request_input')->nullable();
            $table->longText('original_request_tools')->nullable();
            $table->longText('original_response_output')->nullable();
            $table->char('connection_fingerprint', 64)->nullable();
            $table->char('tool_fingerprint', 64)->nullable();
            $table->uuid('processing_token')->nullable();
            $table->timestamp('processing_started_at')->nullable();
            $table->timestamp('outcome_unknown_at')->nullable();
            $table->string('failure_code')->nullable();

            $table->index(['status', 'processing_started_at']);
        });
    }

    public function down(): void
    {
        Schema::table('mcp_tool_approvals', function (Blueprint $table) {
            $table->dropIndex(['status', 'processing_started_at']);
            $table->dropColumn([
                'original_request_input',
                'original_request_tools',
                'original_response_output',
                'connection_fingerprint',
                'tool_fingerprint',
                'processing_token',
                'processing_started_at',
                'outcome_unknown_at',
                'failure_code',
            ]);
        });
    }
};

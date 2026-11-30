<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Concerns\HasUuids;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

class McpToolApproval extends Model
{
    use HasUuids;

    protected $fillable = [
        'meeting_capture_session_id',
        'meeting_analysis_delivery_id',
        'mcp_tool_config_id',
        'openai_response_id',
        'approval_request_id',
        'server_label',
        'tool_name',
        'arguments',
        'original_request_input',
        'original_request_tools',
        'original_response_output',
        'connection_fingerprint',
        'tool_fingerprint',
        'status',
        'decision',
        'processing_token',
        'processing_started_at',
        'outcome_unknown_at',
        'failure_code',
        'continuation_response_id',
        'continuation_payload',
        'requested_at',
        'decided_at',
    ];

    protected $casts = [
        'arguments' => 'encrypted:array',
        'original_request_input' => 'encrypted:array',
        'original_request_tools' => 'encrypted:array',
        'original_response_output' => 'encrypted:array',
        'decision' => 'boolean',
        'continuation_payload' => 'encrypted:array',
        'processing_started_at' => 'datetime',
        'outcome_unknown_at' => 'datetime',
        'requested_at' => 'datetime',
        'decided_at' => 'datetime',
    ];

    public function capture(): BelongsTo
    {
        return $this->belongsTo(MeetingCaptureSession::class, 'meeting_capture_session_id');
    }

    public function delivery(): BelongsTo
    {
        return $this->belongsTo(MeetingAnalysisDelivery::class, 'meeting_analysis_delivery_id');
    }

    public function toolConfig(): BelongsTo
    {
        return $this->belongsTo(McpToolConfig::class, 'mcp_tool_config_id');
    }
}

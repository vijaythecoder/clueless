<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Concerns\HasUuids;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

class McpToolExecution extends Model
{
    use HasUuids;

    protected $fillable = [
        'meeting_capture_session_id',
        'meeting_analysis_delivery_id',
        'mcp_tool_config_id',
        'openai_response_id',
        'openai_item_id',
        'server_label',
        'tool_name',
        'call_id',
        'status',
        'arguments',
        'output',
        'error',
        'provenance',
        'started_at',
        'completed_at',
    ];

    protected $casts = [
        'arguments' => 'encrypted:array',
        'output' => 'encrypted',
        'error' => 'array',
        'provenance' => 'array',
        'started_at' => 'datetime',
        'completed_at' => 'datetime',
    ];

    public function capture(): BelongsTo
    {
        return $this->belongsTo(MeetingCaptureSession::class, 'meeting_capture_session_id');
    }
}

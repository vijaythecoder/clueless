<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

class McpEvent extends Model
{
    protected $fillable = [
        'meeting_capture_session_id',
        'mcp_tool_execution_id',
        'mcp_tool_approval_id',
        'meeting_analysis_delivery_id',
        'deduplication_key',
        'event_type',
        'server_label',
        'tool_name',
        'call_id',
        'arguments',
        'output',
        'error',
        'status',
        'provenance',
        'occurred_at',
    ];

    protected $casts = [
        'arguments' => 'encrypted:array',
        'output' => 'encrypted',
        'error' => 'array',
        'provenance' => 'array',
        'occurred_at' => 'datetime',
    ];

    public function approval(): BelongsTo
    {
        return $this->belongsTo(McpToolApproval::class, 'mcp_tool_approval_id');
    }
}

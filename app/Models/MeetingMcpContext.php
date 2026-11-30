<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Concerns\HasUuids;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

class MeetingMcpContext extends Model
{
    use HasUuids;

    protected $fillable = [
        'meeting_capture_session_id',
        'tool_fingerprint',
        'context_items',
        'last_response_id',
        'last_response_at',
    ];

    protected $casts = [
        'context_items' => 'array',
        'last_response_at' => 'datetime',
    ];

    public function capture(): BelongsTo
    {
        return $this->belongsTo(MeetingCaptureSession::class, 'meeting_capture_session_id');
    }
}

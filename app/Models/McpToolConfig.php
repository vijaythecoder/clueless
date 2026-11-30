<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Concerns\HasUuids;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;

class McpToolConfig extends Model
{
    use HasFactory, HasUuids;

    protected $fillable = [
        'name',
        'server_label',
        'server_url',
        'connector_id',
        'server_description',
        'defer_loading',
        'trust_status',
        'authorization',
        'headers',
        'oauth_refresh_token',
        'oauth_token_expires_at',
        'oauth_scopes',
        'oauth_metadata',
        'allowed_tools',
        'require_approval',
        'is_enabled',
        'is_read_only',
        'capability_snapshot',
        'capability_attestation',
        'capabilities_discovered_at',
        'metadata',
    ];

    protected $casts = [
        'authorization' => 'encrypted',
        'headers' => 'encrypted:array',
        'oauth_refresh_token' => 'encrypted',
        'oauth_token_expires_at' => 'datetime',
        'oauth_scopes' => 'array',
        'oauth_metadata' => 'encrypted:array',
        'allowed_tools' => 'array',
        'defer_loading' => 'boolean',
        'is_enabled' => 'boolean',
        'is_read_only' => 'boolean',
        'capability_snapshot' => 'array',
        'capabilities_discovered_at' => 'datetime',
        'metadata' => 'array',
    ];
}

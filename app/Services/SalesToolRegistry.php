<?php

namespace App\Services;

use App\Models\McpToolConfig;
use Illuminate\Support\Collection;
use Illuminate\Validation\Rule;
use Illuminate\Validation\ValidationException;

class SalesToolRegistry
{
    public function remoteTools(): array
    {
        return McpToolConfig::query()
            ->where('is_enabled', true)
            ->where('trust_status', '!=', 'blocked')
            ->orderBy('name')
            ->get()
            ->map(fn (McpToolConfig $config) => $this->toRealtimeTool($config))
            ->filter()
            ->values()
            ->all();
    }

    public function uiTools(): array
    {
        return [
            $this->functionTool('show_knowledge_card', 'Show a relevant sales knowledge card in the copilot UI.', [
                'title' => ['type' => 'string'],
                'content' => ['type' => 'string'],
                'source' => ['type' => 'string'],
                'confidence' => ['type' => 'number', 'minimum' => 0, 'maximum' => 1],
            ], ['title', 'content']),
            $this->functionTool(
                'suggest_talk_track',
                'Suggest one concise talk track only when an immediate response to a customer question, objection, correction, risk, or stalled next step would materially help.',
                [
                    'text' => ['type' => 'string'],
                    'reason' => ['type' => 'string'],
                    'priority' => ['type' => 'string', 'enum' => ['low', 'medium', 'high']],
                ],
                ['text'],
            ),
            $this->functionTool('capture_objection', 'Capture a customer objection or concern.', [
                'text' => ['type' => 'string'],
                'category' => ['type' => 'string'],
                'severity' => ['type' => 'string', 'enum' => ['low', 'medium', 'high']],
            ], ['text']),
            $this->functionTool('capture_pain_point', 'Capture an evidence-backed customer pain point.', [
                'text' => ['type' => 'string', 'minLength' => 1, 'pattern' => '\S'],
                'category' => ['type' => 'string', 'minLength' => 1, 'pattern' => '\S'],
                'severity' => ['type' => 'string', 'enum' => ['high', 'medium', 'low']],
                'evidence_item_ids' => [
                    'type' => 'array',
                    'items' => ['type' => 'string', 'minLength' => 1, 'pattern' => '\S'],
                    'minItems' => 1,
                    'uniqueItems' => true,
                ],
            ], ['text', 'severity', 'evidence_item_ids']),
            $this->functionTool('capture_discussion_topic', 'Capture an evidence-backed discussion topic.', [
                'name' => ['type' => 'string', 'minLength' => 1, 'pattern' => '\S'],
                'sentiment' => [
                    'type' => 'string',
                    'enum' => ['positive', 'negative', 'neutral', 'mixed'],
                ],
                'context' => ['type' => 'string', 'minLength' => 1, 'pattern' => '\S'],
                'evidence_item_ids' => [
                    'type' => 'array',
                    'items' => ['type' => 'string', 'minLength' => 1, 'pattern' => '\S'],
                    'minItems' => 1,
                    'uniqueItems' => true,
                ],
            ], ['name', 'sentiment', 'context', 'evidence_item_ids']),
            $this->functionTool('capture_commitment', 'Capture a commitment made by the salesperson or customer.', [
                'speaker' => ['type' => 'string', 'enum' => ['salesperson', 'customer']],
                'text' => ['type' => 'string'],
                'deadline' => ['type' => 'string'],
            ], ['speaker', 'text']),
            $this->functionTool('create_follow_up', 'Create a post-call follow-up action item.', [
                'text' => ['type' => 'string'],
                'owner' => ['type' => 'string', 'enum' => ['salesperson', 'customer', 'both']],
                'deadline' => ['type' => 'string'],
            ], ['text', 'owner']),
            $this->functionTool('update_customer_intelligence', 'Update customer intent, stage, sentiment, and engagement.', [
                'intent' => ['type' => 'string', 'enum' => ['research', 'evaluation', 'decision', 'implementation', 'unknown']],
                'buyingStage' => ['type' => 'string'],
                'sentiment' => ['type' => 'string', 'enum' => ['positive', 'negative', 'neutral']],
                'engagementLevel' => ['type' => 'number', 'minimum' => 0, 'maximum' => 100],
            ], []),
        ];
    }

    public function allTools(): array
    {
        return array_values(array_merge($this->remoteTools(), $this->uiTools()));
    }

    public function recallResponsesTools(): array
    {
        $remoteTools = McpToolConfig::query()
            ->where('is_enabled', true)
            ->where('trust_status', '!=', 'blocked')
            ->orderBy('name')
            ->get()
            ->map(fn (McpToolConfig $config) => $this->toResponsesTool($config))
            ->filter()
            ->values()
            ->all();

        $hostedTools = collect($remoteTools)->contains(
            fn (array $tool): bool => ($tool['defer_loading'] ?? false) === true,
        )
            ? [['type' => 'tool_search']]
            : [];

        return array_values(array_merge($hostedTools, $remoteTools, $this->uiTools()));
    }

    public function recallResponsesMcpTools(): array
    {
        return collect($this->recallResponsesTools())
            ->where('type', 'mcp')
            ->values()
            ->all();
    }

    public function realtimeTool(McpToolConfig $config): ?array
    {
        return $this->toRealtimeTool($config);
    }

    public function responsesTool(McpToolConfig $config): ?array
    {
        return $this->toResponsesTool($config);
    }

    public function responsesDiscoveryTool(array $data): array
    {
        $tool = [
            'type' => 'mcp',
            'server_label' => $data['server_label'],
            'require_approval' => 'always',
        ];

        $this->addConnectionFields($tool, $data);

        if (filled($data['server_description'] ?? null)) {
            $tool['server_description'] = $data['server_description'];
        }

        return $tool;
    }

    public function validateDiscoveryConfig(array $data): array
    {
        $validator = validator($data, $this->connectionRules());
        $validated = $validator->validate();
        $this->assertConnectionIsSafe($validated);

        return $validated;
    }

    public function validateConfig(array $data, ?McpToolConfig $ignore = null): array
    {
        $validator = validator($data, [
            'name' => 'required|string|max:255',
            ...$this->connectionRules(
                Rule::unique('mcp_tool_configs', 'server_label')->ignore($ignore?->getKey()),
            ),
            'allowed_tools' => 'required|array|min:1',
            'allowed_tools.*' => 'string|max:255|regex:/^[A-Za-z0-9_.:-]+$/',
            'require_approval' => 'required|in:always,never,selective',
            'is_enabled' => 'boolean',
            'is_read_only' => 'boolean',
            'defer_loading' => 'boolean',
            'trust_status' => 'sometimes|in:unverified,trusted,blocked',
            'capability_snapshot' => 'nullable|array',
            'capability_attestation' => 'nullable|string|size:64',
            'capabilities_discovered_at' => 'nullable|date',
            'metadata' => 'nullable|array',
        ]);

        $validated = $validator->validate();
        $validated['trust_status'] ??= 'unverified';
        $validated['defer_loading'] ??= false;
        $validated['is_enabled'] ??= true;
        $validated['allowed_tools'] = array_values(array_unique($validated['allowed_tools']));
        $this->assertConnectionIsSafe($validated);

        if (
            $validated['trust_status'] === 'trusted'
            && ! $this->hasVerifiedCapabilities($validated)
        ) {
            throw ValidationException::withMessages([
                'trust_status' => 'Discover this server successfully before marking it trusted.',
            ]);
        }

        $safeTools = $this->readOnlyToolNames($validated['capability_snapshot'] ?? []);
        $allSelectedToolsAreSafe = collect($validated['allowed_tools'])
            ->every(fn (string $name): bool => in_array($name, $safeTools, true));

        if (
            $validated['require_approval'] === 'never'
            && ($validated['trust_status'] !== 'trusted' || ! $allSelectedToolsAreSafe)
        ) {
            throw ValidationException::withMessages([
                'require_approval' => 'Approval can be disabled only for trusted tools discovered as read-only.',
            ]);
        }

        if (
            $validated['require_approval'] === 'selective'
            && ($validated['trust_status'] !== 'trusted' || $safeTools === [])
        ) {
            throw ValidationException::withMessages([
                'require_approval' => 'Selective approval requires a trusted capability snapshot with read-only tools.',
            ]);
        }

        $validated['is_read_only'] = $allSelectedToolsAreSafe;

        return $validated;
    }

    public function publicConfigs(): Collection
    {
        return McpToolConfig::query()
            ->orderBy('name')
            ->get()
            ->map(fn (McpToolConfig $config) => [
                'id' => $config->id,
                'name' => $config->name,
                'server_label' => $config->server_label,
                'server_description' => $config->server_description,
                'server_url' => $config->server_url,
                'connector_id' => $config->connector_id,
                'allowed_tools' => $config->allowed_tools,
                'require_approval' => $config->require_approval,
                'defer_loading' => $config->defer_loading,
                'trust_status' => $config->trust_status,
                'is_enabled' => $config->is_enabled,
                'is_read_only' => $config->is_read_only,
                'has_authorization' => ! empty($config->authorization),
                'has_headers' => ! empty($config->headers),
                'has_oauth_refresh_token' => ! empty($config->oauth_refresh_token),
                'oauth_token_expires_at' => $config->oauth_token_expires_at,
                'oauth_scopes' => $config->oauth_scopes,
                'oauth_metadata' => collect($config->oauth_metadata ?? [])
                    ->only(['provider', 'account_label', 'tenant_id', 'subject', 'token_type'])
                    ->all(),
                'capability_snapshot' => $config->capability_snapshot,
                'capabilities_discovered_at' => $config->capabilities_discovered_at,
                'verified_read_only_tools' => $this->readOnlyToolNames(
                    $config->capability_snapshot ?? [],
                ),
                'metadata' => $config->metadata,
                'created_at' => $config->created_at,
                'updated_at' => $config->updated_at,
            ]);
    }

    private function toRealtimeTool(McpToolConfig $config): ?array
    {
        if (
            empty($config->allowed_tools)
            || $config->trust_status === 'blocked'
            || ! $this->configurationCanBeSerialized($config)
        ) {
            return null;
        }

        if ($config->authorization && $this->hasAuthorizationHeader($config->headers ?? [])) {
            return null;
        }

        $tool = [
            'type' => 'mcp',
            'server_label' => $config->server_label,
            'require_approval' => $this->approvalPolicy($config),
        ];

        $this->addConnectionFields($tool, $config->toArray(), $config);

        $tool['allowed_tools'] = $config->allowed_tools;

        return $tool;
    }

    private function toResponsesTool(McpToolConfig $config): ?array
    {
        $tool = $this->toRealtimeTool($config);

        if ($tool === null) {
            return null;
        }

        if (filled($config->server_description)) {
            $tool['server_description'] = $config->server_description;
        }

        if ($config->defer_loading) {
            $tool['defer_loading'] = true;
        }

        return $tool;
    }

    private function functionTool(string $name, string $description, array $properties, array $required): array
    {
        foreach ($properties as $propertyName => &$property) {
            if (! in_array($propertyName, $required, true) && is_string($property['type'] ?? null)) {
                $property['type'] = [$property['type'], 'null'];
            }
        }
        unset($property);

        return [
            'type' => 'function',
            'name' => $name,
            'description' => $description,
            'parameters' => [
                'type' => 'object',
                'properties' => $properties,
                'required' => array_keys($properties),
                'additionalProperties' => false,
            ],
        ];
    }

    private function hasAuthorizationHeader(array $headers): bool
    {
        return collect(array_keys($headers))
            ->contains(fn (string $header): bool => strtolower($header) === 'authorization');
    }

    private function connectionRules(mixed $serverLabelUniqueRule = null): array
    {
        $serverLabelRules = [
            'required',
            'string',
            'max:255',
            'regex:/^[A-Za-z0-9_-]+$/',
        ];

        if ($serverLabelUniqueRule !== null) {
            $serverLabelRules[] = $serverLabelUniqueRule;
        }

        return [
            'server_label' => $serverLabelRules,
            'server_description' => 'nullable|string|max:2000',
            'server_url' => 'nullable|url|required_without:connector_id',
            'connector_id' => 'nullable|string|max:255|regex:/^connector_[a-z0-9_]+$/|required_without:server_url',
            'authorization' => 'nullable|string|max:20000',
            'headers' => 'nullable|array|max:25',
            'headers.*' => 'string|max:20000',
            'oauth_refresh_token' => 'nullable|string|max:20000',
            'oauth_token_expires_at' => 'nullable|date',
            'oauth_scopes' => 'nullable|array|max:100',
            'oauth_scopes.*' => 'string|max:255',
            'oauth_metadata' => 'nullable|array',
        ];
    }

    private function assertConnectionIsSafe(array $data): void
    {
        if (! empty($data['server_url']) && ! empty($data['connector_id'])) {
            throw ValidationException::withMessages([
                'server_url' => 'Use either server_url or connector_id, not both.',
            ]);
        }

        if (filled($data['server_url'] ?? null)) {
            $parts = parse_url($data['server_url']);

            if (
                ! is_array($parts)
                || strtolower((string) ($parts['scheme'] ?? '')) !== 'https'
                || filled($parts['user'] ?? null)
                || filled($parts['pass'] ?? null)
            ) {
                throw ValidationException::withMessages([
                    'server_url' => 'Remote MCP servers must use HTTPS without embedded credentials.',
                ]);
            }
        }

        if (! empty($data['authorization']) && $this->hasAuthorizationHeader($data['headers'] ?? [])) {
            throw ValidationException::withMessages([
                'authorization' => 'Use either authorization or headers.Authorization, not both.',
            ]);
        }

        if (
            filled($data['connector_id'] ?? null)
            && $this->hasAuthorizationHeader($data['headers'] ?? [])
        ) {
            throw ValidationException::withMessages([
                'headers' => 'OpenAI connectors accept OAuth through authorization, not headers.Authorization.',
            ]);
        }

        if (($data['trust_status'] ?? null) === 'blocked' && ($data['is_enabled'] ?? false)) {
            throw ValidationException::withMessages([
                'is_enabled' => 'Blocked MCP servers cannot be enabled.',
            ]);
        }
    }

    private function addConnectionFields(
        array &$tool,
        array $data,
        ?McpToolConfig $config = null,
    ): void {
        foreach (['server_url', 'connector_id', 'authorization', 'headers'] as $field) {
            $value = $config?->{$field} ?? ($data[$field] ?? null);

            if (filled($value)) {
                $tool[$field] = $value;
            }
        }
    }

    private function approvalPolicy(McpToolConfig $config): string|array
    {
        if (
            $config->trust_status !== 'trusted'
            || ($config->capability_snapshot['connection_fingerprint'] ?? null)
                !== $this->connectionFingerprint($config->toArray())
            || ! $this->isCapabilityAttested(
                $config->capability_snapshot ?? [],
                (string) $config->capability_attestation,
            )
        ) {
            return 'always';
        }

        $safeTools = array_values(array_intersect(
            $config->allowed_tools ?? [],
            $this->readOnlyToolNames($config->capability_snapshot ?? []),
        ));

        if ($config->require_approval === 'never' && $safeTools === ($config->allowed_tools ?? [])) {
            return 'never';
        }

        if ($config->require_approval === 'selective' && $safeTools !== []) {
            return ['never' => ['tool_names' => $safeTools]];
        }

        return 'always';
    }

    public function buildCapabilitySnapshot(array $connection, array $tools): array
    {
        $normalizedTools = collect($tools)
            ->filter(fn ($tool): bool => is_array($tool) && is_string($tool['name'] ?? null))
            ->map(fn (array $tool): array => [
                'name' => $tool['name'],
                'description' => is_string($tool['description'] ?? null)
                    ? $tool['description']
                    : null,
                'input_schema' => is_array($tool['input_schema'] ?? null)
                    ? $tool['input_schema']
                    : [],
                'annotations' => is_array($tool['annotations'] ?? null)
                    ? $tool['annotations']
                    : [],
            ])
            ->sortBy('name')
            ->values()
            ->all();
        $snapshot = [
            'server_label' => $connection['server_label'],
            'connection_fingerprint' => $this->connectionFingerprint($connection),
            'tools' => $normalizedTools,
        ];
        $snapshot['fingerprint'] = hash(
            'sha256',
            json_encode($this->canonicalize($snapshot), JSON_THROW_ON_ERROR),
        );

        return $snapshot;
    }

    public function attestCapabilitySnapshot(array $snapshot): string
    {
        return hash_hmac(
            'sha256',
            json_encode($this->canonicalize($snapshot), JSON_THROW_ON_ERROR),
            (string) config('app.key'),
        );
    }

    public function readOnlyToolNames(array $snapshot): array
    {
        return collect($snapshot['tools'] ?? [])
            ->filter(function ($tool): bool {
                if (! is_array($tool) || ! is_string($tool['name'] ?? null)) {
                    return false;
                }

                $annotations = is_array($tool['annotations'] ?? null)
                    ? $tool['annotations']
                    : [];

                return ($annotations['readOnlyHint'] ?? false) === true
                    && ($annotations['destructiveHint'] ?? false) !== true;
            })
            ->pluck('name')
            ->values()
            ->all();
    }

    public function connectionFingerprint(array $connection): string
    {
        $headers = collect($connection['headers'] ?? [])
            ->mapWithKeys(fn ($value, $name): array => [
                strtolower((string) $name) => (string) $value,
            ])
            ->sortKeys()
            ->all();
        $scopes = collect($connection['oauth_scopes'] ?? [])
            ->filter(fn ($scope): bool => is_string($scope))
            ->sort()
            ->values()
            ->all();

        return hash_hmac(
            'sha256',
            json_encode([
                'server_label' => $connection['server_label'] ?? null,
                'server_url' => $connection['server_url'] ?? null,
                'connector_id' => $connection['connector_id'] ?? null,
                'authorization' => $connection['authorization'] ?? null,
                'headers' => $headers,
                'oauth_scopes' => $scopes,
            ], JSON_THROW_ON_ERROR),
            (string) config('app.key'),
        );
    }

    public function approvalToolFingerprint(
        McpToolConfig $config,
        string $toolName,
    ): string {
        $allowedTools = collect($config->allowed_tools ?? [])
            ->filter(fn ($name): bool => is_string($name))
            ->sort()
            ->values()
            ->all();
        $toolDefinition = collect($config->capability_snapshot['tools'] ?? [])
            ->first(fn ($tool): bool => is_array($tool)
                && ($tool['name'] ?? null) === $toolName);

        return hash_hmac(
            'sha256',
            json_encode($this->canonicalize([
                'mcp_tool_config_id' => $config->id,
                'connection_fingerprint' => $this->connectionFingerprint($config->toArray()),
                'server_label' => $config->server_label,
                'tool_name' => $toolName,
                'allowed_tools' => $allowedTools,
                'tool_definition' => is_array($toolDefinition) ? $toolDefinition : null,
                'is_enabled' => $config->is_enabled,
                'trust_status' => $config->trust_status,
                'require_approval' => $config->require_approval,
            ]), JSON_THROW_ON_ERROR),
            (string) config('app.key'),
        );
    }

    public function capabilitySnapshotIsAttested(
        array $snapshot,
        ?string $attestation,
    ): bool {
        return $this->isCapabilityAttested($snapshot, (string) $attestation);
    }

    private function hasVerifiedCapabilities(array $data): bool
    {
        $snapshot = $data['capability_snapshot'] ?? [];

        return is_array($snapshot)
            && ($snapshot['connection_fingerprint'] ?? null) === $this->connectionFingerprint($data)
            && $this->isCapabilityAttested(
                $snapshot,
                (string) ($data['capability_attestation'] ?? ''),
            );
    }

    private function isCapabilityAttested(array $snapshot, string $attestation): bool
    {
        return strlen($attestation) === 64
            && hash_equals($this->attestCapabilitySnapshot($snapshot), $attestation);
    }

    private function canonicalize(array $value): array
    {
        foreach ($value as $key => $item) {
            if (is_array($item)) {
                $value[$key] = $this->canonicalize($item);
            }
        }

        if (! array_is_list($value)) {
            ksort($value);
        }

        return $value;
    }

    private function configurationCanBeSerialized(McpToolConfig $config): bool
    {
        if ((bool) $config->server_url === (bool) $config->connector_id) {
            return false;
        }

        try {
            $this->assertConnectionIsSafe([
                'server_url' => $config->server_url,
                'connector_id' => $config->connector_id,
                'authorization' => $config->authorization,
                'headers' => $config->headers,
                'trust_status' => $config->trust_status,
                'is_enabled' => $config->is_enabled,
            ]);
        } catch (ValidationException) {
            return false;
        }

        return true;
    }
}

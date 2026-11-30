<?php

namespace App\Services;

use App\Exceptions\MissingOpenAIKeyException;
use App\Exceptions\OpenAIResponsesException;
use App\Models\McpToolConfig;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Http\Client\RequestException;
use Illuminate\Support\Arr;
use Illuminate\Support\Facades\Http;

final class OpenAIMcpDiscoveryService
{
    public function __construct(
        private readonly ApiKeyService $apiKeyService,
        private readonly SalesToolRegistry $tools,
    ) {}

    public function discoverDraft(array $input): array
    {
        $connection = $this->tools->validateDiscoveryConfig($input);

        return $this->discover($connection);
    }

    public function testSaved(McpToolConfig $config): array
    {
        $connection = [
            'server_label' => $config->server_label,
            'server_description' => $config->server_description,
            'server_url' => $config->server_url,
            'connector_id' => $config->connector_id,
            'authorization' => $config->authorization,
            'headers' => $config->headers,
            'oauth_scopes' => $config->oauth_scopes,
        ];
        $result = $this->discover($connection);
        $safeTools = $this->tools->readOnlyToolNames($result['capability_snapshot']);
        $selectedTools = $config->allowed_tools ?? [];
        $allSelectedToolsAreSafe = collect($selectedTools)
            ->every(fn (string $name): bool => in_array($name, $safeTools, true));

        $config->update([
            'capability_snapshot' => $result['capability_snapshot'],
            'capability_attestation' => $result['capability_attestation'],
            'capabilities_discovered_at' => $result['tested_at'],
            'is_read_only' => $allSelectedToolsAreSafe,
            'require_approval' => (
                ($config->require_approval === 'never' && ! $allSelectedToolsAreSafe)
                || ($config->require_approval === 'selective' && $safeTools === [])
            ) ? 'always' : $config->require_approval,
        ]);

        return [
            ...$result,
            'recall_eligibility' => [
                'selected_tools' => $selectedTools,
                'automatic_tools' => $config->trust_status === 'trusted'
                    ? array_values(array_intersect($selectedTools, $safeTools))
                    : [],
                'approval_required_tools' => $config->trust_status === 'trusted'
                    ? array_values(array_diff($selectedTools, $safeTools))
                    : $selectedTools,
            ],
        ];
    }

    private function discover(array $connection): array
    {
        $apiKey = $this->apiKeyService->getApiKey();

        if (! $apiKey) {
            throw new MissingOpenAIKeyException;
        }

        $response = Http::timeout(config('openai.mcp.discovery_timeout'))
            ->connectTimeout(config('openai.mcp.discovery_connect_timeout'))
            ->retry(
                config('openai.mcp.discovery_retries') + 1,
                config('openai.mcp.discovery_retry_delay_ms'),
                fn (\Exception $exception): bool => $exception instanceof ConnectionException
                    || ($exception instanceof RequestException
                        && ($exception->response->status() === 429
                            || $exception->response->serverError())),
                throw: false,
            )
            ->withToken($apiKey)
            ->acceptJson()
            ->asJson()
            ->post($this->responsesUrl(), [
                'model' => config('openai.mcp.discovery_model'),
                'input' => 'Inspect the attached MCP server. Do not call any tool. Return no substantive answer.',
                'tools' => [$this->tools->responsesDiscoveryTool($connection)],
                'tool_choice' => 'auto',
                'max_output_tokens' => 64,
                'store' => false,
                'metadata' => ['source' => 'clueless_mcp_discovery'],
            ]);

        if (! $response->successful()) {
            throw new OpenAIResponsesException(
                'OpenAI MCP discovery failed.',
                $response->status(),
                $this->sanitizedError($response->json()),
            );
        }

        $payload = $response->json();
        $listItem = collect($payload['output'] ?? [])->first(
            fn ($item): bool => is_array($item)
                && ($item['type'] ?? null) === 'mcp_list_tools'
                && ($item['server_label'] ?? null) === $connection['server_label'],
        );

        if (
            ! is_array($payload)
            || ($payload['status'] ?? null) !== 'completed'
            || ! is_array($listItem)
            || ! is_array($listItem['tools'] ?? null)
        ) {
            throw new OpenAIResponsesException(
                'OpenAI did not return an MCP capability list.',
                502,
                ['error' => ['type' => 'invalid_mcp_discovery_response']],
            );
        }

        $snapshot = $this->tools->buildCapabilitySnapshot(
            $connection,
            $listItem['tools'],
        );
        $tools = $snapshot['tools'];
        $unannotated = collect($tools)
            ->filter(fn (array $tool): bool => ($tool['annotations'] ?? []) === [])
            ->pluck('name')
            ->values()
            ->all();

        return [
            'success' => true,
            'server_label' => $connection['server_label'],
            'tested_at' => now()->toISOString(),
            'tools' => $tools,
            'capability_snapshot' => $snapshot,
            'capability_attestation' => $this->tools->attestCapabilitySnapshot($snapshot),
            'warnings' => $unannotated === []
                ? []
                : ['Tools without read-only annotations will require approval.'],
        ];
    }

    private function responsesUrl(): string
    {
        return rtrim((string) config('openai.recall_analysis.base_url'), '/').'/responses';
    }

    private function sanitizedError(mixed $payload): array
    {
        if (! is_array($payload) || ! is_array($payload['error'] ?? null)) {
            return ['error' => ['type' => 'upstream_error']];
        }

        return [
            'error' => Arr::only($payload['error'], ['type', 'code', 'param']),
        ];
    }
}

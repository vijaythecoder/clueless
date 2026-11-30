<?php

namespace App\Http\Controllers;

use App\Exceptions\MissingOpenAIKeyException;
use App\Exceptions\OpenAIResponsesException;
use App\Exceptions\RealtimeClientSecretException;
use App\Exceptions\UnsafeSalesToolConfigurationException;
use App\Models\McpToolConfig;
use App\Services\OpenAIMcpDiscoveryService;
use App\Services\SalesToolRegistry;
use App\Services\SalesToolTestService;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Log;
use Inertia\Inertia;

class McpToolConfigController extends Controller
{
    public function __construct(
        private SalesToolRegistry $salesToolRegistry,
        private SalesToolTestService $salesToolTestService,
        private OpenAIMcpDiscoveryService $discoveryService,
    ) {}

    public function edit()
    {
        return Inertia::render('settings/SalesTools', [
            'tools' => $this->salesToolRegistry->publicConfigs(),
        ]);
    }

    public function index()
    {
        return response()->json([
            'tools' => $this->salesToolRegistry->publicConfigs(),
        ]);
    }

    public function store(Request $request)
    {
        $validated = $this->salesToolRegistry->validateConfig($request->all());

        $tool = McpToolConfig::create($validated);

        return response()->json([
            'tool' => $this->salesToolRegistry->publicConfigs()->firstWhere('id', $tool->id),
        ], 201);
    }

    public function update(Request $request, McpToolConfig $mcpToolConfig)
    {
        $data = $request->all();

        if (filled($data['server_url'] ?? null) && ! array_key_exists('connector_id', $data)) {
            $data['connector_id'] = null;
        } elseif (filled($data['connector_id'] ?? null) && ! array_key_exists('server_url', $data)) {
            $data['server_url'] = null;
        }

        foreach (['server_label', 'server_url', 'connector_id'] as $identityField) {
            if (! array_key_exists($identityField, $data)) {
                $data[$identityField] = $mcpToolConfig->{$identityField};
            }
        }

        $identityChanged = collect(['server_label', 'server_url', 'connector_id'])
            ->contains(fn (string $field): bool => ($data[$field] ?? null)
                !== $mcpToolConfig->{$field});

        $credentialFields = [
            'authorization',
            'headers',
            'oauth_refresh_token',
            'oauth_token_expires_at',
            'oauth_scopes',
            'oauth_metadata',
        ];
        $capabilityFields = [
            'capability_snapshot',
            'capability_attestation',
            'capabilities_discovered_at',
        ];

        if ($identityChanged) {
            foreach ($credentialFields as $field) {
                if (! array_key_exists($field, $data)) {
                    $data[$field] = in_array($field, ['headers', 'oauth_scopes'], true)
                        ? []
                        : null;
                }
            }

            foreach ($capabilityFields as $field) {
                $data[$field] = null;
            }

            $data['oauth_metadata'] = null;
            $data['trust_status'] = 'unverified';
            $data['require_approval'] = 'always';
            $data['is_read_only'] = false;
        } else {
            foreach ([...$credentialFields, ...$capabilityFields] as $preservedField) {
                if (! array_key_exists($preservedField, $data)) {
                    $data[$preservedField] = $mcpToolConfig->{$preservedField};
                }
            }
        }

        $validated = $this->salesToolRegistry->validateConfig($data, $mcpToolConfig);
        $mcpToolConfig->update($validated);

        return response()->json([
            'tool' => $this->salesToolRegistry->publicConfigs()->firstWhere('id', $mcpToolConfig->id),
        ]);
    }

    public function test(McpToolConfig $mcpToolConfig)
    {
        try {
            return response()->json(
                $this->salesToolTestService->createClientSecret($mcpToolConfig),
            );
        } catch (UnsafeSalesToolConfigurationException) {
            return response()->json([
                'success' => false,
                'message' => 'This sales tool configuration is not safe to test.',
            ], 422);
        } catch (MissingOpenAIKeyException) {
            return response()->json([
                'success' => false,
                'message' => 'Configure an OpenAI API key before testing sales tools.',
            ], 422);
        } catch (RealtimeClientSecretException $exception) {
            Log::warning('Sales tool validation failed', [
                'config_id' => $mcpToolConfig->id,
                'status' => $exception->statusCode(),
            ]);

            return response()->json([
                'success' => false,
                'message' => 'Unable to prepare this sales tool test.',
            ], 502);
        } catch (\Throwable $exception) {
            Log::warning('Unexpected sales tool validation failure', [
                'config_id' => $mcpToolConfig->id,
                'exception' => $exception::class,
            ]);

            return response()->json([
                'success' => false,
                'message' => 'Unable to prepare this sales tool test.',
            ], 502);
        }
    }

    public function discover(Request $request)
    {
        return $this->discoveryResponse(
            fn (): array => $this->discoveryService->discoverDraft($request->all()),
        );
    }

    public function testResponses(McpToolConfig $mcpToolConfig)
    {
        return $this->discoveryResponse(
            fn (): array => $this->discoveryService->testSaved($mcpToolConfig),
        );
    }

    public function destroy(McpToolConfig $mcpToolConfig)
    {
        $mcpToolConfig->delete();

        return response()->json(['success' => true]);
    }

    private function discoveryResponse(callable $callback)
    {
        try {
            return response()->json($callback());
        } catch (MissingOpenAIKeyException) {
            return response()->json([
                'success' => false,
                'message' => 'Configure an OpenAI API key before discovering MCP tools.',
            ], 422);
        } catch (OpenAIResponsesException $exception) {
            Log::warning('MCP Responses discovery failed', [
                'status' => $exception->statusCode(),
                'error_type' => $exception->safePayload()['error']['type'] ?? 'unknown',
            ]);

            return response()->json([
                'success' => false,
                'message' => 'Unable to discover tools from this MCP connection.',
                ...$exception->safePayload(),
            ], $exception->statusCode() === 429 ? 429 : 502);
        }
    }
}

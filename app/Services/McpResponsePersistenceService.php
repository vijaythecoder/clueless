<?php

namespace App\Services;

use App\Models\McpEvent;
use App\Models\McpToolApproval;
use App\Models\McpToolConfig;
use App\Models\McpToolExecution;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use Illuminate\Support\Facades\DB;

final class McpResponsePersistenceService
{
    public const PARALLEL_APPROVAL_FAILURE = 'parallel_mcp_approvals_unsupported';

    public function __construct(
        private readonly SalesToolRegistry $tools,
        private readonly MeetingAnalysisContextService $analysisContext,
    ) {}

    /**
     * @return array<int, McpEvent>
     */
    public function persist(
        MeetingCaptureSession $capture,
        MeetingAnalysisDelivery $delivery,
        array $response,
    ): array {
        return DB::transaction(function () use ($capture, $delivery, $response): array {
            $events = [];

            foreach ($response['mcp_list_tools'] ?? [] as $item) {
                $config = $this->configFor($item['server_label']);
                $snapshot = $this->tools->buildCapabilitySnapshot(
                    [
                        'server_label' => $item['server_label'],
                        'server_url' => $config?->server_url,
                        'connector_id' => $config?->connector_id,
                        'authorization' => $config?->authorization,
                        'headers' => $config?->headers,
                        'oauth_scopes' => $config?->oauth_scopes,
                    ],
                    $item['tools'],
                );

                if ($config) {
                    $this->reconcileRuntimeCapabilities($config, $snapshot);
                    $config->refresh();
                }

                $events[] = $this->event([
                    'capture' => $capture,
                    'delivery' => $delivery,
                    'deduplication_key' => $this->deduplicationKey(
                        'mcp.tools_listed',
                        $response['response_id'],
                        $item['id'],
                    ),
                    'event_type' => 'mcp.tools_listed',
                    'server_label' => $item['server_label'],
                    'tool_name' => null,
                    'call_id' => $item['id'],
                    'arguments' => null,
                    'output' => json_encode($item['tools'], JSON_THROW_ON_ERROR),
                    'error' => null,
                    'status' => 'completed',
                    'provenance' => $this->provenance(
                        $capture,
                        $delivery,
                        $response,
                        $item['id'],
                        $config,
                    ),
                ]);
            }

            foreach ($response['mcp_calls'] ?? [] as $item) {
                $config = $this->configFor($item['server_label']);
                $status = $item['error'] === null ? 'completed' : 'failed';
                $execution = McpToolExecution::query()->updateOrCreate(
                    ['openai_item_id' => $item['id']],
                    [
                        'meeting_capture_session_id' => $capture->id,
                        'meeting_analysis_delivery_id' => $delivery->id,
                        'mcp_tool_config_id' => $config?->id,
                        'openai_response_id' => $response['response_id'],
                        'server_label' => $item['server_label'],
                        'tool_name' => $item['name'],
                        'call_id' => $item['call_id'],
                        'status' => $status,
                        'arguments' => $item['arguments'],
                        'output' => $item['output'],
                        'error' => $item['error'],
                        'provenance' => $this->provenance(
                            $capture,
                            $delivery,
                            $response,
                            $item['id'],
                            $config,
                        ),
                        'started_at' => now(),
                        'completed_at' => now(),
                    ],
                );

                $events[] = $this->event([
                    'capture' => $capture,
                    'delivery' => $delivery,
                    'execution' => $execution,
                    'deduplication_key' => $this->deduplicationKey(
                        $status === 'completed' ? 'mcp.call.completed' : 'mcp.call.failed',
                        $response['response_id'],
                        $item['id'],
                    ),
                    'event_type' => $status === 'completed'
                        ? 'mcp.call.completed'
                        : 'mcp.call.failed',
                    'server_label' => $item['server_label'],
                    'tool_name' => $item['name'],
                    'call_id' => $item['call_id'],
                    'arguments' => $item['arguments'],
                    'output' => $item['output'],
                    'error' => $item['error'],
                    'status' => $status,
                    'provenance' => $execution->provenance,
                ]);
            }

            $requests = $response['mcp_approval_requests'] ?? [];
            $hasParallelApprovals = count($requests) > 1;

            foreach ($requests as $item) {
                $config = $this->configFor($item['server_label']);
                $approvalContext = is_array($response['approval_context'] ?? null)
                    ? $response['approval_context']
                    : [];
                $approval = McpToolApproval::query()->firstOrCreate(
                    ['approval_request_id' => $item['id']],
                    [
                        'meeting_capture_session_id' => $capture->id,
                        'meeting_analysis_delivery_id' => $delivery->id,
                        'mcp_tool_config_id' => $config?->id,
                        'openai_response_id' => $response['response_id'],
                        'server_label' => $item['server_label'],
                        'tool_name' => $item['name'],
                        'arguments' => $item['arguments'],
                        'original_request_input' => is_array($approvalContext['request_input'] ?? null)
                            ? $approvalContext['request_input']
                            : null,
                        'original_request_tools' => is_array($approvalContext['request_tools'] ?? null)
                            ? $approvalContext['request_tools']
                            : null,
                        'original_response_output' => is_array($response['output'] ?? null)
                            ? $response['output']
                            : null,
                        'connection_fingerprint' => $config
                            ? $this->tools->connectionFingerprint($config->toArray())
                            : null,
                        'tool_fingerprint' => $config
                            ? $this->tools->approvalToolFingerprint($config, $item['name'])
                            : null,
                        'status' => 'pending',
                        'requested_at' => now(),
                    ],
                );

                if ($hasParallelApprovals) {
                    if ($approval->status === 'pending') {
                        $events[] = $this->failParallelApproval($approval);
                    }

                    continue;
                }

                $events[] = $this->event([
                    'capture' => $capture,
                    'delivery' => $delivery,
                    'approval' => $approval,
                    'deduplication_key' => $this->deduplicationKey(
                        'mcp.approval.requested',
                        $response['response_id'],
                        $item['id'],
                    ),
                    'event_type' => 'mcp.approval.requested',
                    'server_label' => $item['server_label'],
                    'tool_name' => $item['name'],
                    'call_id' => $item['id'],
                    'arguments' => $item['arguments'],
                    'output' => null,
                    'error' => null,
                    'status' => $approval->status,
                    'provenance' => $this->provenance(
                        $capture,
                        $delivery,
                        $response,
                        $item['id'],
                        $config,
                    ),
                ]);
            }

            return array_values(array_filter($events));
        });
    }

    public function failParallelApproval(McpToolApproval $approval): McpEvent
    {
        $approval->update([
            'status' => 'failed',
            'processing_token' => null,
            'processing_started_at' => null,
            'failure_code' => self::PARALLEL_APPROVAL_FAILURE,
            'decided_at' => now(),
        ]);

        return $this->recordApprovalTerminalEvent(
            $approval,
            'mcp.approval.failed',
            'failed',
            self::PARALLEL_APPROVAL_FAILURE,
        );
    }

    public function recordApprovalResolution(
        McpToolApproval $approval,
        array $response,
    ): McpEvent {
        $delivery = $approval->delivery()->firstOrFail();
        $capture = $approval->capture()->firstOrFail();
        $config = $approval->mcp_tool_config_id
            ? McpToolConfig::query()->find($approval->mcp_tool_config_id)
            : null;

        return $this->event([
            'capture' => $capture,
            'delivery' => $delivery,
            'approval' => $approval,
            'deduplication_key' => $this->deduplicationKey(
                'mcp.approval.resolved',
                $response['response_id'],
                $approval->approval_request_id,
            ),
            'event_type' => 'mcp.approval.resolved',
            'server_label' => $approval->server_label,
            'tool_name' => $approval->tool_name,
            'call_id' => $approval->approval_request_id,
            'arguments' => $approval->arguments,
            'output' => null,
            'error' => null,
            'status' => $approval->status,
            'provenance' => $this->provenance(
                $capture,
                $delivery,
                $response,
                $approval->approval_request_id,
                $config,
            ),
        ]);
    }

    public function recordApprovalTerminalEvent(
        McpToolApproval $approval,
        string $eventType,
        string $status,
        string $failureCode,
    ): McpEvent {
        $delivery = $approval->delivery()->firstOrFail();
        $capture = $approval->capture()->firstOrFail();
        $config = $approval->mcp_tool_config_id
            ? McpToolConfig::query()->find($approval->mcp_tool_config_id)
            : null;
        $response = [
            'response_id' => $approval->openai_response_id,
            'model' => (string) config('openai.recall_analysis.model'),
        ];

        return $this->event([
            'capture' => $capture,
            'delivery' => $delivery,
            'approval' => $approval,
            'deduplication_key' => $this->deduplicationKey(
                $eventType,
                $approval->openai_response_id,
                $approval->approval_request_id,
            ),
            'event_type' => $eventType,
            'server_label' => $approval->server_label,
            'tool_name' => $approval->tool_name,
            'call_id' => $approval->approval_request_id,
            'arguments' => $approval->arguments,
            'output' => null,
            'error' => ['type' => $failureCode],
            'status' => $status,
            'provenance' => $this->provenance(
                $capture,
                $delivery,
                $response,
                $approval->approval_request_id,
                $config,
            ),
        ]);
    }

    private function event(array $data): McpEvent
    {
        return McpEvent::query()->firstOrCreate(
            ['deduplication_key' => $data['deduplication_key']],
            [
                'meeting_capture_session_id' => $data['capture']->id,
                'mcp_tool_execution_id' => $data['execution']->id ?? null,
                'mcp_tool_approval_id' => $data['approval']->id ?? null,
                'meeting_analysis_delivery_id' => $data['delivery']->id,
                'event_type' => $data['event_type'],
                'server_label' => $data['server_label'],
                'tool_name' => $data['tool_name'],
                'call_id' => $data['call_id'],
                'arguments' => $data['arguments'],
                'output' => $data['output'],
                'error' => $data['error'],
                'status' => $data['status'],
                'provenance' => $data['provenance'],
                'occurred_at' => now(),
            ],
        );
    }

    private function provenance(
        MeetingCaptureSession $capture,
        MeetingAnalysisDelivery $delivery,
        array $response,
        string $openAIItemId,
        ?McpToolConfig $config,
    ): array {
        return [
            'source' => 'responses',
            'analysis_delivery_id' => $delivery->id,
            'openai_response_id' => $response['response_id'],
            'openai_item_id' => $openAIItemId,
            'openai_model' => $response['model'],
            'mcp_tool_config_id' => $config?->id,
            'conversation_session_id' => $capture->conversation_session_id,
            'evidence_item_ids' => $this->analysisContext
                ->snapshotEvidenceItemIds($delivery)
                ?->values()
                ->all() ?? [],
        ];
    }

    private function configFor(string $serverLabel): ?McpToolConfig
    {
        return McpToolConfig::query()
            ->where('server_label', $serverLabel)
            ->first();
    }

    private function reconcileRuntimeCapabilities(
        McpToolConfig $config,
        array $runtimeSnapshot,
    ): void {
        $savedSnapshot = $config->capability_snapshot ?? [];
        $savedFingerprint = $savedSnapshot['fingerprint'] ?? null;
        $runtimeFingerprint = $runtimeSnapshot['fingerprint'] ?? null;
        $unchanged = is_string($savedFingerprint)
            && is_string($runtimeFingerprint)
            && hash_equals($savedFingerprint, $runtimeFingerprint)
            && $this->tools->capabilitySnapshotIsAttested(
                $savedSnapshot,
                $config->capability_attestation,
            );

        if (! $unchanged) {
            $config->update([
                'capability_snapshot' => $runtimeSnapshot,
                'capability_attestation' => null,
                'capabilities_discovered_at' => now(),
                'trust_status' => $config->trust_status === 'blocked'
                    ? 'blocked'
                    : 'unverified',
                'is_read_only' => false,
                'require_approval' => 'always',
            ]);

            return;
        }

        $safeTools = $this->tools->readOnlyToolNames($runtimeSnapshot);
        $allSelectedToolsAreSafe = collect($config->allowed_tools ?? [])
            ->every(fn (string $name): bool => in_array($name, $safeTools, true));

        $config->update([
            'capabilities_discovered_at' => now(),
            'is_read_only' => $allSelectedToolsAreSafe,
        ]);
    }

    private function deduplicationKey(
        string $eventType,
        string $responseId,
        string $itemId,
    ): string {
        return hash('sha256', implode(':', [$eventType, $responseId, $itemId]));
    }
}

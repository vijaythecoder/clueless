<?php

namespace App\Services;

use App\Exceptions\McpApprovalOutcomeUnknownException;
use App\Exceptions\McpParallelApprovalsException;
use App\Exceptions\MissingOpenAIKeyException;
use App\Exceptions\OpenAIResponsesException;
use App\Models\McpToolApproval;
use App\Models\MeetingCaptureSession;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;
use Symfony\Component\HttpKernel\Exception\NotFoundHttpException;
use Throwable;

final class McpApprovalWorkflowService
{
    public function __construct(
        private readonly OpenAIResponsesService $responses,
        private readonly McpResponsePersistenceService $mcpPersistence,
        private readonly RecallCopilotAnalysisService $analysis,
        private readonly McpEventFeedService $feed,
        private readonly SalesToolRegistry $tools,
    ) {}

    public function decide(
        MeetingCaptureSession $capture,
        McpToolApproval $approval,
        bool $approve,
    ): array {
        if ($approval->meeting_capture_session_id !== $capture->id) {
            throw new NotFoundHttpException;
        }

        $claim = DB::transaction(function () use ($approval, $approve): array {
            $locked = McpToolApproval::query()
                ->whereKey($approval->id)
                ->lockForUpdate()
                ->firstOrFail();

            if (in_array($locked->status, ['approved', 'denied'], true)) {
                if ($locked->decision !== $approve) {
                    throw new ConflictHttpException('This MCP approval has already been resolved.');
                }

                return ['approval' => $locked, 'token' => null, 'execute' => false];
            }

            if ($locked->status === 'outcome_unknown') {
                throw new ConflictHttpException(
                    'This MCP approval has an unknown outcome and cannot be retried.',
                );
            }

            if ($locked->status === 'failed') {
                throw new ConflictHttpException('This MCP approval can no longer be executed.');
            }

            if ($locked->status === 'processing') {
                if (! $this->processingLeaseExpired($locked)) {
                    throw new ConflictHttpException('This MCP approval decision is already in progress.');
                }

                $this->markOutcomeUnknown($locked, 'processing_lease_expired');
                $this->mcpPersistence->recordApprovalTerminalEvent(
                    $locked->fresh(),
                    'mcp.approval.outcome_unknown',
                    'outcome_unknown',
                    'processing_lease_expired',
                );

                return [
                    'approval' => $locked->fresh(),
                    'token' => null,
                    'execute' => false,
                    'outcome_unknown' => true,
                ];
            }

            if ($locked->status !== 'pending') {
                throw new ConflictHttpException('This MCP approval decision is already in progress.');
            }

            if (! $this->approvalContextIsCurrent($locked)) {
                $locked->update([
                    'status' => 'failed',
                    'decision' => $approve,
                    'failure_code' => 'approval_context_changed',
                    'decided_at' => now(),
                ]);
                $this->mcpPersistence->recordApprovalTerminalEvent(
                    $locked->fresh(),
                    'mcp.approval.failed',
                    'failed',
                    'approval_context_changed',
                );

                return [
                    'approval' => $locked->fresh(),
                    'token' => null,
                    'execute' => false,
                    'context_changed' => true,
                ];
            }

            $token = (string) Str::uuid();
            $locked->update([
                'status' => 'processing',
                'decision' => $approve,
                'processing_token' => $token,
                'processing_started_at' => now(),
                'failure_code' => null,
            ]);

            return ['approval' => $locked->fresh(), 'token' => $token, 'execute' => true];
        });
        $approval = $claim['approval'];

        if (($claim['outcome_unknown'] ?? false) === true) {
            throw $this->outcomeUnknownResponse();
        }

        if (($claim['context_changed'] ?? false) === true) {
            throw new OpenAIResponsesException(
                'The MCP connection changed after this approval was requested.',
                409,
                ['error' => ['type' => 'mcp_approval_context_changed']],
            );
        }

        if (($claim['execute'] ?? false) !== true) {
            return $this->finalizeContinuation($capture, $approval);
        }

        try {
            $result = $this->responses->continueApproval($approval, $approve);
        } catch (McpParallelApprovalsException) {
            DB::transaction(function () use ($approval, $claim): void {
                $locked = McpToolApproval::query()
                    ->whereKey($approval->id)
                    ->where('status', 'processing')
                    ->where('processing_token', $claim['token'])
                    ->lockForUpdate()
                    ->first();

                if ($locked !== null) {
                    $this->mcpPersistence->failParallelApproval($locked);
                }
            });

            throw new OpenAIResponsesException(
                'This response requested multiple MCP approvals and cannot be continued safely.',
                409,
                ['error' => ['type' => McpResponsePersistenceService::PARALLEL_APPROVAL_FAILURE]],
            );
        } catch (MissingOpenAIKeyException|OpenAIResponsesException $exception) {
            $this->releaseDeterministicFailure($approval, (string) $claim['token']);

            throw $exception;
        } catch (McpApprovalOutcomeUnknownException $exception) {
            $approval = $this->recordUnknownOutcome(
                $approval,
                (string) $claim['token'],
                'ambiguous_upstream_result',
            );

            throw $this->outcomeUnknownResponse($exception);
        } catch (Throwable $exception) {
            $approval = $this->recordUnknownOutcome(
                $approval,
                (string) $claim['token'],
                'unexpected_continuation_failure',
            );

            throw $this->outcomeUnknownResponse($exception);
        }

        $approval = DB::transaction(function () use (
            $approval,
            $approve,
            $claim,
            $result,
        ): McpToolApproval {
            $locked = McpToolApproval::query()
                ->whereKey($approval->id)
                ->lockForUpdate()
                ->firstOrFail();

            if (
                $locked->status !== 'processing'
                || ! hash_equals(
                    (string) $locked->processing_token,
                    (string) $claim['token'],
                )
            ) {
                throw new ConflictHttpException('The MCP approval lease was lost.');
            }

            $locked->update([
                'status' => $approve ? 'approved' : 'denied',
                'decision' => $approve,
                'processing_token' => null,
                'processing_started_at' => null,
                'failure_code' => null,
                'continuation_response_id' => $result['response_id'],
                'continuation_payload' => $result,
                'decided_at' => now(),
            ]);

            return $locked->fresh();
        });

        return $this->finalizeContinuation($capture, $approval);
    }

    private function processingLeaseExpired(McpToolApproval $approval): bool
    {
        if ($approval->processing_started_at === null) {
            return true;
        }

        return $approval->processing_started_at->lte(
            now()->subSeconds((int) config('openai.mcp.approval_processing_lease_seconds', 60)),
        );
    }

    private function approvalContextIsCurrent(McpToolApproval $approval): bool
    {
        $config = $approval->toolConfig()->first();

        if (! $config || ! $approval->connection_fingerprint || ! $approval->tool_fingerprint) {
            return false;
        }

        return hash_equals(
            $approval->connection_fingerprint,
            $this->tools->connectionFingerprint($config->toArray()),
        ) && hash_equals(
            $approval->tool_fingerprint,
            $this->tools->approvalToolFingerprint($config, $approval->tool_name),
        );
    }

    private function releaseDeterministicFailure(
        McpToolApproval $approval,
        string $token,
    ): void {
        McpToolApproval::query()
            ->whereKey($approval->id)
            ->where('status', 'processing')
            ->where('processing_token', $token)
            ->update([
                'status' => 'pending',
                'decision' => null,
                'processing_token' => null,
                'processing_started_at' => null,
                'failure_code' => 'deterministic_upstream_rejection',
            ]);
    }

    private function markOutcomeUnknown(
        McpToolApproval $approval,
        string $failureCode,
    ): void {
        $approval->update([
            'status' => 'outcome_unknown',
            'processing_token' => null,
            'processing_started_at' => null,
            'outcome_unknown_at' => now(),
            'failure_code' => $failureCode,
            'decided_at' => now(),
        ]);
    }

    private function recordUnknownOutcome(
        McpToolApproval $approval,
        string $token,
        string $failureCode,
    ): McpToolApproval {
        DB::transaction(function () use ($approval, $token, $failureCode): void {
            $locked = McpToolApproval::query()
                ->whereKey($approval->id)
                ->lockForUpdate()
                ->firstOrFail();

            if (
                $locked->status === 'processing'
                && hash_equals((string) $locked->processing_token, $token)
            ) {
                $this->markOutcomeUnknown($locked, $failureCode);
                $this->mcpPersistence->recordApprovalTerminalEvent(
                    $locked->fresh(),
                    'mcp.approval.outcome_unknown',
                    'outcome_unknown',
                    $failureCode,
                );
            }
        });

        return $approval->fresh();
    }

    private function outcomeUnknownResponse(?Throwable $previous = null): OpenAIResponsesException
    {
        return new OpenAIResponsesException(
            'The MCP tool outcome could not be confirmed.',
            409,
            ['error' => ['type' => 'mcp_approval_outcome_unknown']],
        );
    }

    private function finalizeContinuation(
        MeetingCaptureSession $capture,
        McpToolApproval $approval,
    ): array {
        $result = $approval->continuation_payload;
        $delivery = $approval->delivery()->firstOrFail();

        if (! is_array($result)) {
            throw new ConflictHttpException('The MCP approval continuation is unavailable.');
        }

        $resolutionEvent = $this->mcpPersistence->recordApprovalResolution(
            $approval,
            $result,
        );
        $events = [
            $resolutionEvent,
            ...$this->mcpPersistence->persist($capture, $delivery, $result),
        ];
        $uiTools = $this->analysis->persistResponseToolCalls(
            $capture,
            $delivery,
            $result,
            $result['tool_calls'] ?? [],
        );

        return [
            'approval' => [
                'id' => $approval->id,
                'status' => $approval->status,
                'decision' => $approval->decision,
                'decided_at' => $approval->decided_at?->toISOString(),
            ],
            'events' => collect($events)
                ->unique('id')
                ->sortBy('id')
                ->map(fn ($event): array => $this->feed->serialize($event, $capture))
                ->values()
                ->all(),
            'ui_tools' => $uiTools,
        ];
    }
}

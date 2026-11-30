<?php

namespace App\Http\Controllers;

use App\Exceptions\MissingOpenAIKeyException;
use App\Exceptions\OpenAIResponsesException;
use App\Http\Requests\DecideMcpApprovalRequest;
use App\Models\McpToolApproval;
use App\Models\MeetingCaptureSession;
use App\Services\McpApprovalWorkflowService;
use App\Services\McpEventFeedService;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

final class MeetingMcpController extends Controller
{
    public function __construct(
        private readonly McpEventFeedService $feed,
        private readonly McpApprovalWorkflowService $approvals,
    ) {}

    public function events(
        Request $request,
        MeetingCaptureSession $capture,
    ): JsonResponse {
        $validated = $request->validate([
            'after' => ['sometimes', 'integer', 'min:0'],
            'limit' => ['sometimes', 'integer', 'min:1', 'max:200'],
        ]);

        return response()->json($this->feed->page(
            $capture,
            (int) ($validated['after'] ?? 0),
            (int) ($validated['limit'] ?? 100),
        ));
    }

    public function decide(
        DecideMcpApprovalRequest $request,
        MeetingCaptureSession $capture,
        McpToolApproval $approval,
    ): JsonResponse {
        abort_unless(config('openai.recall_analysis.driver') === 'responses', 404);

        try {
            return response()->json($this->approvals->decide(
                $capture,
                $approval,
                (bool) $request->validated('approve'),
            ));
        } catch (MissingOpenAIKeyException) {
            return response()->json([
                'error' => ['type' => 'openai_not_configured'],
            ], 503);
        } catch (OpenAIResponsesException $exception) {
            $status = match ($exception->statusCode()) {
                409, 429 => $exception->statusCode(),
                default => 502,
            };

            return response()->json(
                $exception->safePayload(),
                $status,
            );
        }
    }
}

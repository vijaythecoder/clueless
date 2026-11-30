<?php

namespace App\Services;

use App\Models\McpEvent;
use App\Models\MeetingCaptureSession;

final class McpEventFeedService
{
    public function page(
        MeetingCaptureSession $capture,
        int $after,
        int $limit,
    ): array {
        $limit = max(1, min(200, $limit));
        $records = $capture->mcpEvents()
            ->with('approval')
            ->where('id', '>', $after)
            ->orderBy('id')
            ->limit($limit + 1)
            ->get();
        $hasMore = $records->count() > $limit;
        $page = $records->take($limit);

        return [
            'events' => $page
                ->map(fn (McpEvent $event): array => $this->serialize($event, $capture))
                ->values()
                ->all(),
            'next_cursor' => (int) ($page->last()?->id ?? $after),
            'has_more' => $hasMore,
        ];
    }

    public function serialize(
        McpEvent $event,
        MeetingCaptureSession $capture,
    ): array {
        $approval = $event->approval;

        return [
            'id' => $event->id,
            'event_type' => $event->event_type,
            'server_label' => $event->server_label,
            'tool_name' => $event->tool_name,
            'call_id' => $event->call_id,
            'arguments' => $event->arguments,
            'output' => $event->output,
            'error' => $event->error,
            'status' => $event->status,
            'provenance' => $event->provenance,
            'approval' => $approval ? [
                'id' => $approval->id,
                'status' => $approval->status,
                'action_url' => route(
                    'meeting-captures.mcp-approvals.decision',
                    [$capture, $approval],
                    false,
                ),
            ] : null,
            'occurred_at' => $event->occurred_at?->toISOString(),
        ];
    }
}

<?php

namespace App\Services;

use App\Models\MeetingCaptureSession;
use App\Models\MeetingMcpContext;
use Illuminate\Support\Facades\DB;

final class McpAnalysisContextService
{
    public function inputItems(MeetingCaptureSession $capture, array $mcpTools): array
    {
        $fingerprint = $this->toolFingerprint($mcpTools);
        $context = MeetingMcpContext::query()
            ->where('meeting_capture_session_id', $capture->id)
            ->first();

        if (! $context || $context->tool_fingerprint !== $fingerprint) {
            return [];
        }

        return is_array($context->context_items) ? $context->context_items : [];
    }

    public function remember(
        MeetingCaptureSession $capture,
        array $mcpTools,
        array $listItems,
        array $toolSearchItems,
        string $responseId,
    ): void {
        $fingerprint = $this->toolFingerprint($mcpTools);
        $sanitizedItems = collect($listItems)
            ->filter(fn ($item): bool => is_array($item)
                && ($item['type'] ?? null) === 'mcp_list_tools'
                && is_string($item['server_label'] ?? null)
            )
            ->map(fn (array $item): array => [
                'id' => $item['id'],
                'type' => 'mcp_list_tools',
                'server_label' => $item['server_label'],
                'tools' => $item['tools'],
            ])
            ->keyBy('server_label');
        $sanitizedSearchItems = collect($toolSearchItems)
            ->filter(fn ($item): bool => is_array($item)
                && in_array(
                    $item['type'] ?? null,
                    ['tool_search_call', 'tool_search_output'],
                    true,
                )
            )
            ->values();

        DB::transaction(function () use (
            $capture,
            $fingerprint,
            $sanitizedItems,
            $sanitizedSearchItems,
            $responseId,
        ): void {
            $context = MeetingMcpContext::query()
                ->where('meeting_capture_session_id', $capture->id)
                ->lockForUpdate()
                ->first();
            $existingItems = $context?->tool_fingerprint === $fingerprint
                ? collect($context->context_items ?? [])
                : collect();
            $existingLists = $existingItems
                ->where('type', 'mcp_list_tools')
                ->keyBy('server_label');
            $existingSearchItems = $existingItems
                ->filter(fn (array $item): bool => in_array(
                    $item['type'] ?? null,
                    ['tool_search_call', 'tool_search_output'],
                    true,
                ));
            $searchItems = $existingSearchItems
                ->concat($sanitizedSearchItems)
                ->unique(fn (array $item): string => hash(
                    'sha256',
                    json_encode($this->canonicalize($item), JSON_THROW_ON_ERROR),
                ))
                ->take(-50)
                ->values();
            $items = $existingLists
                ->merge($sanitizedItems)
                ->values()
                ->concat($searchItems)
                ->all();

            MeetingMcpContext::query()->updateOrCreate(
                ['meeting_capture_session_id' => $capture->id],
                [
                    'tool_fingerprint' => $fingerprint,
                    'context_items' => $items,
                    'last_response_id' => $responseId,
                    'last_response_at' => now(),
                ],
            );
        });
    }

    public function toolFingerprint(array $mcpTools): string
    {
        $normalized = collect($mcpTools)
            ->map(function (array $tool): array {
                if (isset($tool['authorization'])) {
                    $tool['authorization'] = hash('sha256', (string) $tool['authorization']);
                }

                if (isset($tool['headers'])) {
                    $tool['headers'] = collect($tool['headers'])
                        ->map(fn ($value): string => hash('sha256', (string) $value))
                        ->sortKeys()
                        ->all();
                }

                return $this->canonicalize($tool);
            })
            ->sortBy('server_label')
            ->values()
            ->all();

        return hash('sha256', json_encode($normalized, JSON_THROW_ON_ERROR));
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
}

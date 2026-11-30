import type { McpLifecycleEvent } from '@/types/realtimeAgent';

export type NormalizedRealtimeEvent =
    | { type: 'transcript.delta'; itemId: string; delta: string }
    | { type: 'transcript.completed'; itemId: string; transcript: string }
    | { type: 'function.call'; callId: string; name: string; arguments: Record<string, unknown>; responseId?: string }
    | {
          type: 'mcp.approval';
          id: string;
          name: string;
          arguments: Record<string, unknown>;
          serverLabel?: string;
          responseId?: string;
          itemId?: string;
      }
    | { type: 'mcp.lifecycle'; event: McpLifecycleEvent }
    | {
          type: 'mcp.status';
          status: 'loading' | 'ready' | 'failed' | 'running';
          message: string;
          serverLabel?: string;
          itemId?: string;
      }
    | { type: 'response.text'; text: string; final: boolean }
    | {
          type: 'response.done';
          responseId?: string;
          status: 'completed' | 'cancelled' | 'failed' | 'incomplete' | 'unknown';
      }
    | { type: 'rate_limits.updated'; remainingRequests?: number; remainingTokens?: number }
    | {
          type: 'error';
          message: string;
          clientEventId?: string;
          serverEventId?: string;
          responseId?: string;
      }
    | { type: 'session.ready'; sessionId?: string };

export function parseRealtimeEvent(raw: MessageEvent | string): Record<string, any> | null {
    try {
        const payload = typeof raw === 'string' ? raw : raw.data;
        return JSON.parse(payload);
    } catch {
        return null;
    }
}

export function normalizeRealtimeEvents(event: any): NormalizedRealtimeEvent[] {
    switch (event?.type) {
        case 'session.created':
        case 'session.updated':
            return [{ type: 'session.ready', sessionId: event.session?.id }];

        case 'conversation.item.input_audio_transcription.delta':
            return [
                {
                    type: 'transcript.delta',
                    itemId: event.item_id,
                    delta: event.delta ?? '',
                },
            ];

        case 'conversation.item.input_audio_transcription.completed': {
            const transcript = String(event.transcript ?? '').trim();
            if (!transcript) return [];
            return [
                {
                    type: 'transcript.completed',
                    itemId: event.item_id,
                    transcript,
                },
            ];
        }

        case 'response.output_text.delta':
            return [
                {
                    type: 'response.text',
                    text: event.delta ?? '',
                    final: false,
                },
            ];

        case 'response.output_text.done':
            return [
                {
                    type: 'response.text',
                    text: event.text ?? '',
                    final: true,
                },
            ];

        case 'response.function_call_arguments.done':
            return [
                {
                    type: 'function.call',
                    callId: event.call_id,
                    name: event.name,
                    arguments: safeJson(event.arguments),
                    responseId: event.response_id,
                },
            ];

        case 'response.done': {
            const status = normalizeResponseStatus(event.response?.status);
            const normalized: NormalizedRealtimeEvent[] =
                status === 'completed'
                    ? (event.response?.output ?? []).flatMap((item: any): NormalizedRealtimeEvent[] => {
                          if (item.type === 'function_call') {
                              return [
                                  {
                                      type: 'function.call',
                                      callId: item.call_id,
                                      name: item.name,
                                      arguments: safeJson(item.arguments),
                                      responseId: event.response?.id,
                                  },
                              ];
                          }

                          return normalizeMcpOutputItem(item, event.response?.id);
                      })
                    : [];

            normalized.push({
                type: 'response.done',
                responseId: event.response?.id,
                status,
            });

            return normalized;
        }

        case 'response.output_item.done':
        case 'conversation.item.done':
            if (event.item?.type === 'mcp_approval_request') {
                return [
                    {
                        type: 'mcp.approval',
                        id: event.item.id,
                        name: event.item.name,
                        serverLabel: event.item.server_label,
                        arguments: safeJson(event.item.arguments),
                        responseId: event.response_id,
                        itemId: event.item.id,
                    },
                    ...normalizeMcpOutputItem(event.item, event.response_id),
                ];
            }
            if (event.item?.type === 'mcp_list_tools') {
                return [
                    {
                        type: 'mcp.status',
                        status: 'ready',
                        message: `${event.item.server_label} tools ready`,
                        serverLabel: event.item.server_label,
                        itemId: event.item.id,
                    },
                    ...normalizeMcpOutputItem(event.item, event.response_id),
                ];
            }
            if (event.item?.type === 'mcp_call') {
                return normalizeMcpOutputItem(event.item, event.response_id);
            }
            return [];

        case 'mcp_list_tools.in_progress':
            return [
                {
                    type: 'mcp.status',
                    status: 'loading',
                    message: 'Loading remote sales tools',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                },
                lifecycleEvent({
                    id: event.item_id ?? event.event_id,
                    eventType: 'mcp.tools.loading',
                    status: 'loading',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                    responseId: event.response_id,
                }),
            ];

        case 'mcp_list_tools.completed':
            return [
                {
                    type: 'mcp.status',
                    status: 'ready',
                    message: `${event.server_label ?? 'Remote'} tools ready`,
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                },
                lifecycleEvent({
                    id: event.item_id ?? event.event_id,
                    eventType: 'mcp.tools.ready',
                    status: 'ready',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                    responseId: event.response_id,
                }),
            ];

        case 'mcp_list_tools.failed':
            return [
                {
                    type: 'mcp.status',
                    status: 'failed',
                    message: event.error?.message ?? 'A remote sales tool failed',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                },
                lifecycleEvent({
                    id: event.item_id ?? event.event_id,
                    eventType: 'mcp.tools.failed',
                    status: 'failed',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                    responseId: event.response_id,
                    error: errorMessage(event.error),
                }),
            ];

        case 'response.mcp_call.in_progress':
            return [
                {
                    type: 'mcp.status',
                    status: 'running',
                    message: 'Running remote sales lookup',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                },
                lifecycleEvent({
                    id: event.item_id ?? event.event_id,
                    eventType: 'mcp.call.running',
                    status: 'running',
                    serverLabel: event.server_label,
                    toolName: event.name,
                    callId: event.call_id,
                    itemId: event.item_id,
                    responseId: event.response_id,
                }),
            ];

        case 'response.mcp_call.completed':
            return [
                lifecycleEvent({
                    id: event.item_id ?? event.event_id,
                    eventType: 'mcp.call.completed',
                    status: 'completed',
                    serverLabel: event.server_label,
                    toolName: event.name,
                    callId: event.call_id,
                    itemId: event.item_id,
                    responseId: event.response_id,
                }),
            ];

        case 'response.mcp_call.failed':
            return [
                {
                    type: 'mcp.status',
                    status: 'failed',
                    message: errorMessage(event.error) ?? 'A remote sales tool failed',
                    serverLabel: event.server_label,
                    itemId: event.item_id,
                },
                lifecycleEvent({
                    id: event.item_id ?? event.event_id,
                    eventType: 'mcp.call.failed',
                    status: 'failed',
                    serverLabel: event.server_label,
                    toolName: event.name,
                    callId: event.call_id,
                    itemId: event.item_id,
                    responseId: event.response_id,
                    error: errorMessage(event.error),
                }),
            ];

        case 'rate_limits.updated': {
            const requestLimit = event.rate_limits?.find((limit: any) => limit.name === 'requests');
            const tokenLimit = event.rate_limits?.find((limit: any) => limit.name === 'tokens');
            return [
                {
                    type: 'rate_limits.updated',
                    remainingRequests: requestLimit?.remaining,
                    remainingTokens: tokenLimit?.remaining,
                },
            ];
        }

        case 'error':
            return [
                {
                    type: 'error',
                    message: event.error?.message ?? event.message ?? 'Realtime session error',
                    ...optionalString('clientEventId', event.error?.event_id),
                    ...optionalString('serverEventId', event.event_id),
                    ...optionalString('responseId', event.response_id ?? event.error?.response_id),
                },
            ];

        case 'invalid_request_error':
            return [
                {
                    type: 'error',
                    message: event.message ?? 'Realtime session error',
                    ...optionalString('clientEventId', event.event_id),
                    ...optionalString('responseId', event.response_id),
                },
            ];

        default:
            return [];
    }
}

function normalizeMcpOutputItem(item: any, responseId?: string): NormalizedRealtimeEvent[] {
    if (item?.type === 'mcp_list_tools') {
        return [
            lifecycleEvent({
                id: item.id,
                eventType: item.error ? 'mcp.tools.failed' : 'mcp.tools.ready',
                status: item.error ? 'failed' : 'ready',
                serverLabel: item.server_label,
                itemId: item.id,
                responseId,
                output: item.tools,
                error: errorMessage(item.error),
            }),
        ];
    }

    if (item?.type === 'mcp_call') {
        return [
            lifecycleEvent({
                id: item.id ?? item.call_id,
                eventType: item.error ? 'mcp.call.failed' : 'mcp.call.completed',
                status: item.error ? 'failed' : 'completed',
                serverLabel: item.server_label,
                toolName: item.name,
                callId: item.call_id,
                itemId: item.id,
                responseId,
                arguments: safeJson(item.arguments),
                output: parsePossibleJson(item.output),
                error: errorMessage(item.error),
            }),
        ];
    }

    if (item?.type === 'mcp_approval_request') {
        return [
            lifecycleEvent({
                id: item.id,
                eventType: 'mcp.approval.requested',
                status: 'pending',
                serverLabel: item.server_label,
                toolName: item.name,
                callId: item.id,
                itemId: item.id,
                responseId,
                arguments: safeJson(item.arguments),
            }),
        ];
    }

    return [];
}

function lifecycleEvent(
    input: Omit<McpLifecycleEvent, 'id' | 'source' | 'occurredAt'> & { id?: unknown },
): Extract<NormalizedRealtimeEvent, { type: 'mcp.lifecycle' }> {
    const id = optionalIdentifier(input.id) ?? `${input.eventType}:${input.serverLabel ?? 'remote'}:${input.toolName ?? 'tools'}`;

    return {
        type: 'mcp.lifecycle',
        event: {
            ...input,
            id,
            source: 'realtime',
            occurredAt: Date.now(),
        },
    };
}

export function normalizeRealtimeEvent(event: any): NormalizedRealtimeEvent | null {
    return normalizeRealtimeEvents(event)[0] ?? null;
}

function safeJson(value: unknown): Record<string, unknown> {
    if (!value) return {};
    if (typeof value === 'object') return value as Record<string, unknown>;
    try {
        return JSON.parse(String(value));
    } catch {
        return {};
    }
}

function parsePossibleJson(value: unknown): unknown {
    if (typeof value !== 'string') return value;
    try {
        return JSON.parse(value);
    } catch {
        return value;
    }
}

function errorMessage(value: unknown): string | undefined {
    if (typeof value === 'string' && value.trim()) return value.trim();
    if (value && typeof value === 'object' && 'message' in value && typeof value.message === 'string' && value.message.trim()) {
        return value.message.trim();
    }
    return undefined;
}

function optionalIdentifier(value: unknown): string | undefined {
    return typeof value === 'string' && value.trim() ? value.trim() : undefined;
}

function normalizeResponseStatus(value: unknown): 'completed' | 'cancelled' | 'failed' | 'incomplete' | 'unknown' {
    return value === 'completed' || value === 'cancelled' || value === 'failed' || value === 'incomplete' ? value : 'unknown';
}

function optionalString<Key extends string>(key: Key, value: unknown): Partial<Record<Key, string>> {
    return typeof value === 'string' && value.trim() ? ({ [key]: value.trim() } as Record<Key, string>) : {};
}

import { parseRealtimeEvent } from '@/services/realtimeEventNormalizer';
import { openRealtimeSocket } from '@/services/realtimeSocket';

export type McpToolAccess = 'read' | 'write' | 'unknown';

export interface McpToolAnnotations {
    readOnlyHint?: boolean;
    destructiveHint?: boolean;
    idempotentHint?: boolean;
    openWorldHint?: boolean;
}

export interface McpDiscoveredTool {
    name: string;
    description: string;
    access: McpToolAccess;
    annotations: McpToolAnnotations;
}

interface VerifyOptions {
    timeoutMs?: number;
    openSocket?: typeof openRealtimeSocket;
}

interface ImportedTool {
    name?: unknown;
    description?: unknown;
    annotations?: Record<string, unknown> | null;
}

const annotationValue = (annotations: Record<string, unknown>, camelCase: string, snakeCase: string): boolean | undefined => {
    const value = annotations[camelCase] ?? annotations[snakeCase];

    return typeof value === 'boolean' ? value : undefined;
};

export function classifyMcpTool(annotations: McpToolAnnotations): McpToolAccess {
    if (annotations.readOnlyHint === true && annotations.destructiveHint !== true) return 'read';
    if (annotations.readOnlyHint === false || annotations.destructiveHint === true) return 'write';

    return 'unknown';
}

export function normalizeImportedTools(tools: unknown): McpDiscoveredTool[] {
    if (!Array.isArray(tools)) return [];

    const normalized = tools
        .map((candidate): McpDiscoveredTool | null => {
            if (!candidate || typeof candidate !== 'object') return null;

            const tool = candidate as ImportedTool;
            if (typeof tool.name !== 'string' || tool.name.trim().length === 0) return null;

            const rawAnnotations = tool.annotations && typeof tool.annotations === 'object' ? tool.annotations : {};
            const annotations: McpToolAnnotations = {
                readOnlyHint: annotationValue(rawAnnotations, 'readOnlyHint', 'read_only_hint'),
                destructiveHint: annotationValue(rawAnnotations, 'destructiveHint', 'destructive_hint'),
                idempotentHint: annotationValue(rawAnnotations, 'idempotentHint', 'idempotent_hint'),
                openWorldHint: annotationValue(rawAnnotations, 'openWorldHint', 'open_world_hint'),
            };

            return {
                name: tool.name.trim(),
                description: typeof tool.description === 'string' ? tool.description.trim() : '',
                access: classifyMcpTool(annotations),
                annotations,
            };
        })
        .filter((tool): tool is McpDiscoveredTool => tool !== null);

    return [...new Map(normalized.map((tool) => [tool.name, tool])).values()].sort((left, right) => left.name.localeCompare(right.name));
}

export function sanitizeMcpErrorMessage(message: unknown): string {
    if (typeof message !== 'string' || message.trim().length === 0) return 'OpenAI could not import MCP tools';

    return message
        .replace(/(bearer\s+)[^\s"',;]+/gi, '$1[redacted]')
        .replace(/\b(?:sk|ek)-[A-Za-z0-9_-]+\b/g, '[redacted]')
        .replace(/([?&](?:token|key|secret|authorization)=)[^&\s]+/gi, '$1[redacted]')
        .trim()
        .slice(0, 240);
}

export async function verifyMcpImport(clientSecret: string, model: string, options: VerifyOptions = {}): Promise<McpDiscoveredTool[]> {
    const socket = await (options.openSocket ?? openRealtimeSocket)(clientSecret, model);

    return new Promise<McpDiscoveredTool[]>((resolve, reject) => {
        let settled = false;

        const handleMessage = (event: MessageEvent) => {
            const payload = parseRealtimeEvent(event);
            if (!payload) return;

            if (payload.type === 'mcp_list_tools.failed') {
                finish(() => reject(new Error(sanitizeMcpErrorMessage(payload.error?.message))));
                return;
            }

            if (payload.type === 'conversation.item.done' && payload.item?.type === 'mcp_list_tools') {
                const importedTools = normalizeImportedTools(payload.item.tools);

                if (importedTools.length === 0) {
                    finish(() => reject(new Error('The MCP server did not expose any allowed tools')));
                    return;
                }

                finish(() => resolve(importedTools));
            }
        };
        const handleClose = () => {
            finish(() => reject(new Error('Realtime connection closed before MCP tools loaded')));
        };
        const handleError = () => {
            finish(() => reject(new Error('Unable to open the MCP validation connection')));
        };
        const finish = (callback: () => void) => {
            if (settled) return;
            settled = true;
            globalThis.clearTimeout(timeout);
            socket.removeEventListener('message', handleMessage);
            socket.removeEventListener('close', handleClose);
            socket.removeEventListener('error', handleError);
            socket.close();
            callback();
        };
        const timeout = globalThis.setTimeout(() => {
            finish(() => reject(new Error('Timed out while importing MCP tools')));
        }, options.timeoutMs ?? 10_000);

        socket.addEventListener('message', handleMessage);
        socket.addEventListener('close', handleClose, { once: true });
        socket.addEventListener('error', handleError, { once: true });
    });
}

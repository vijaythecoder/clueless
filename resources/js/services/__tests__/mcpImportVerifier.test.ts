import { classifyMcpTool, normalizeImportedTools, sanitizeMcpErrorMessage, verifyMcpImport } from '@/services/mcpImportVerifier';
import { describe, expect, it, vi } from 'vitest';

class FakeSocket extends EventTarget {
    close = vi.fn();

    message(payload: unknown) {
        this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(payload) }));
    }
}

describe('MCP import normalization', () => {
    it('preserves descriptions and classifies standard MCP annotations conservatively', () => {
        expect(
            normalizeImportedTools([
                {
                    name: 'search_accounts',
                    description: 'Search CRM accounts',
                    annotations: { readOnlyHint: true, openWorldHint: true },
                },
                {
                    name: 'update_account',
                    description: 'Update a CRM account',
                    annotations: { readOnlyHint: false, destructiveHint: false },
                },
                {
                    name: 'legacy_tool',
                },
            ]),
        ).toEqual([
            {
                name: 'legacy_tool',
                description: '',
                access: 'unknown',
                annotations: {
                    readOnlyHint: undefined,
                    destructiveHint: undefined,
                    idempotentHint: undefined,
                    openWorldHint: undefined,
                },
            },
            {
                name: 'search_accounts',
                description: 'Search CRM accounts',
                access: 'read',
                annotations: {
                    readOnlyHint: true,
                    destructiveHint: undefined,
                    idempotentHint: undefined,
                    openWorldHint: true,
                },
            },
            {
                name: 'update_account',
                description: 'Update a CRM account',
                access: 'write',
                annotations: {
                    readOnlyHint: false,
                    destructiveHint: false,
                    idempotentHint: undefined,
                    openWorldHint: undefined,
                },
            },
        ]);
    });

    it('supports snake-case annotations and treats destructive tools as write-capable', () => {
        expect(
            normalizeImportedTools([
                {
                    name: 'delete_note',
                    annotations: { read_only_hint: true, destructive_hint: true },
                },
            ])[0]?.access,
        ).toBe('write');
        expect(classifyMcpTool({})).toBe('unknown');
    });

    it('deduplicates and removes malformed catalog entries', () => {
        expect(normalizeImportedTools([{ name: 'lookup' }, { name: 'lookup', description: 'Duplicate' }, {}, null])).toHaveLength(1);
    });
});

describe('MCP import error sanitization', () => {
    it('redacts access tokens while retaining a useful connection error', () => {
        const message = sanitizeMcpErrorMessage(
            'Authentication failed for Bearer secret-token and sk-project-key at https://example.test/mcp?token=visible',
        );

        expect(message).toContain('Authentication failed');
        expect(message).not.toContain('secret-token');
        expect(message).not.toContain('sk-project-key');
        expect(message).not.toContain('token=visible');
    });
});

describe('verifyMcpImport', () => {
    it('resolves only after OpenAI reports the imported tool catalog', async () => {
        const socket = new FakeSocket();
        const verification = verifyMcpImport('ek_test', 'gpt-realtime-2.1-mini', {
            openSocket: vi.fn().mockResolvedValue(socket),
            timeoutMs: 100,
        });
        await Promise.resolve();

        socket.message({
            type: 'conversation.item.done',
            item: {
                type: 'mcp_list_tools',
                server_label: 'crm',
                tools: [
                    { name: 'search_company', description: 'Search companies', annotations: { readOnlyHint: true } },
                    { name: 'update_company', description: 'Update a company', annotations: { readOnlyHint: false } },
                ],
            },
        });

        await expect(verification).resolves.toEqual([
            {
                name: 'search_company',
                description: 'Search companies',
                access: 'read',
                annotations: {
                    readOnlyHint: true,
                    destructiveHint: undefined,
                    idempotentHint: undefined,
                    openWorldHint: undefined,
                },
            },
            {
                name: 'update_company',
                description: 'Update a company',
                access: 'write',
                annotations: {
                    readOnlyHint: false,
                    destructiveHint: undefined,
                    idempotentHint: undefined,
                    openWorldHint: undefined,
                },
            },
        ]);
        expect(socket.close).toHaveBeenCalledOnce();
    });

    it('rejects failed imports with a sanitized upstream message', async () => {
        const socket = new FakeSocket();
        const verification = verifyMcpImport('ek_test', 'gpt-realtime-2.1-mini', {
            openSocket: vi.fn().mockResolvedValue(socket),
            timeoutMs: 100,
        });
        await Promise.resolve();

        socket.message({
            type: 'mcp_list_tools.failed',
            error: { message: 'Authentication failed for Bearer secret-token' },
        });

        await expect(verification).rejects.toThrow('Authentication failed for Bearer [redacted]');
    });

    it('rejects an imported catalog without allowed tools', async () => {
        const socket = new FakeSocket();
        const verification = verifyMcpImport('ek_test', 'gpt-realtime-2.1-mini', {
            openSocket: vi.fn().mockResolvedValue(socket),
            timeoutMs: 100,
        });
        await Promise.resolve();

        socket.message({
            type: 'conversation.item.done',
            item: { type: 'mcp_list_tools', tools: [] },
        });

        await expect(verification).rejects.toThrow('did not expose any allowed tools');
    });
});

<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';

import './managed-data.css';

interface ToolConfig {
    server_label: string;
    name: string;
    server_url: string;
    server_description: string | null;
    allowed_tools: string[];
    is_enabled: boolean;
    has_authorization: boolean;
}

type ApprovalStatus = 'pending' | 'processing' | 'approved' | 'denied' | 'failed' | 'outcome_unknown';

interface Approval {
    request_id: string;
    server_label: string;
    server_url: string;
    tool_name: string;
    arguments: Record<string, unknown>;
    status: ApprovalStatus;
    created_at: string;
}

const props = defineProps<{ conversationId?: number | null }>();
const configs = ref<ToolConfig[]>([]);
const approvals = ref<Approval[]>([]);
const selected = ref<string>();
const draft = ref<ToolConfig>();
const allowed = ref('');
const token = ref('');
const checking = ref<'discover' | 'test'>();
const discoveredTools = ref<string[]>([]);
const connectionStatus = ref('');
const activeTools = computed(() => allowed.value.split(/[\r\n,]+/).map((line) => line.trim()).filter(Boolean));
const error = ref('');
const approvalError = ref('');
const loading = ref(true);
const saving = ref(false);
const deciding = ref<string>();
const confirmingDelete = ref(false);
const labels: Record<ApprovalStatus, string> = {
    pending: 'Awaiting approval', processing: 'Sending decision', approved: 'Approved',
    denied: 'Denied', failed: 'No longer available', outcome_unknown: 'Outcome unknown',
};
let mounted = false;
let stopListening: UnlistenFn | undefined;
let approvalRead = 0;

function select(config?: ToolConfig): void {
    selected.value = config?.server_label;
    draft.value = config ? { ...config } : {
        server_label: '', name: '', server_url: '', server_description: '', allowed_tools: [], is_enabled: false, has_authorization: false,
    };
    allowed.value = config?.allowed_tools.join('\n') ?? '';
    token.value = '';
    discoveredTools.value = [];
    connectionStatus.value = '';
    error.value = '';
    confirmingDelete.value = false;
}

async function configAction(request: Record<string, unknown>, label?: string): Promise<void> {
    saving.value = true;
    error.value = '';
    try {
        const result = await invoke<{ configs: ToolConfig[] }>('sales_tools', { request });
        configs.value = result.configs;
        select(configs.value.find((config) => config.server_label === label) ?? configs.value[0]);
    } catch (cause) {
        error.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        saving.value = false;
        loading.value = false;
    }
}

function save(): void {
    if (!draft.value || saving.value) return;
    const serverLabel = draft.value.server_label.trim();
    const allowedTools = activeTools.value;
    if (!/^[a-z0-9_]{1,64}$/.test(serverLabel)) {
        error.value = 'Use lowercase letters, numbers, and underscores for the server label.';
        return;
    }
    if (!selected.value && configs.value.some((config) => config.server_label === serverLabel)) {
        error.value = 'A server with that label already exists.';
        return;
    }
    if (draft.value.is_enabled && !allowedTools.length) {
        error.value = 'Enter at least one exact tool name before enabling this server.';
        return;
    }
    const { name, server_description, is_enabled } = draft.value;
    void configAction({ action: 'save', config: {
        name, server_description, is_enabled, server_label: serverLabel, server_url: draft.value.server_url.trim(), allowed_tools: allowedTools,
    } }, serverLabel);
}

function saveToken(): void {
    const serverLabel = selected.value;
    const value = token.value.trim();
    token.value = '';
    if (!serverLabel || !value || saving.value) return;
    void configAction({ action: 'save_token', server_label: serverLabel, token: value }, serverLabel);
}

async function checkServer(action: 'discover' | 'test'): Promise<void> {
    if (!selected.value || saving.value || checking.value) return;
    checking.value = action;
    error.value = '';
    connectionStatus.value = '';
    if (action === 'discover') discoveredTools.value = [];
    try {
        const result = await invoke<{tools: string[]; missing: string[]}>('sales_tools', {
            request: {action, server_label: selected.value},
        });
        if (action === 'discover') {
            discoveredTools.value = result.tools;
            connectionStatus.value = result.tools.length ? 'Select tools to add to the allowlist, then save.' : 'The server listed no tools.';
        } else {
            connectionStatus.value = result.missing.length
                ? `Connection works. Tools unavailable: ${result.missing.join(', ')}.`
                : `Connection works. The server listed ${result.tools.length} ${result.tools.length === 1 ? 'tool' : 'tools'} for this test.`;
        }
    } catch (cause) {
        error.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        checking.value = undefined;
    }
}

function toggleTool(name: string, event: Event): void {
    const selectedTools = new Set(activeTools.value);
    if ((event.currentTarget as HTMLInputElement).checked) selectedTools.add(name);
    else selectedTools.delete(name);
    allowed.value = [...selectedTools].join('\n');
}

async function loadApprovals(conversationId?: number | null): Promise<void> {
    const currentRead = ++approvalRead;
    if (conversationId == null) return;
    try {
        const result = await invoke<{ approvals: Approval[] }>('sales_tools', {
            request: { action: 'approvals', conversation_id: conversationId },
        });
        if (currentRead === approvalRead && props.conversationId === conversationId) approvals.value = result.approvals;
    } catch (cause) {
        if (currentRead === approvalRead && props.conversationId === conversationId) approvalError.value = cause instanceof Error ? cause.message : String(cause);
    }
}

async function decide(approval: Approval, approve: boolean): Promise<void> {
    const conversationId = props.conversationId;
    if (conversationId == null || deciding.value || approval.status !== 'pending') return;
    deciding.value = approval.request_id;
    approvalError.value = '';
    try {
        const result = await invoke<{ approvals: Approval[] }>('sales_tools', {
            request: { action: 'decide', conversation_id: conversationId, request_id: approval.request_id, approve },
        });
        if (props.conversationId === conversationId) approvals.value = result.approvals;
    } catch (cause) {
        if (props.conversationId === conversationId) approvalError.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        deciding.value = undefined;
        await loadApprovals(conversationId);
    }
}

watch(() => props.conversationId, (conversationId) => {
    approvals.value = [];
    approvalError.value = '';
    void loadApprovals(conversationId);
}, { immediate: true });

onMounted(async () => {
    mounted = true;
    void configAction({ action: 'list' });
    try {
        const unsubscribe = await listen<{ conversation_id: number }>('desktop-sales-tools', ({ payload }) => {
            if (payload.conversation_id === props.conversationId) void loadApprovals(props.conversationId);
        });
        if (mounted) stopListening = unsubscribe;
        else unsubscribe();
        if (mounted) void loadApprovals(props.conversationId);
    } catch (cause) {
        if (mounted) approvalError.value = cause instanceof Error ? cause.message : String(cause);
    }
});

onUnmounted(() => { mounted = false; stopListening?.(); });
</script>

<template>
    <main class="managed-data" aria-labelledby="sales-tools-heading">
        <header class="managed-header">
            <h1 id="sales-tools-heading">Sales Tools</h1>
        </header>

        <section v-if="conversationId != null" class="approvals" aria-labelledby="approvals-heading">
            <h2 id="approvals-heading">Tool approvals for this call</h2>
            <p v-if="approvalError" class="managed-error" role="alert">{{ approvalError }}</p>
            <p v-if="!approvals.length" class="managed-notice">There are no tool requests for this call.</p>
            <article v-for="approval in approvals" :key="approval.request_id" class="managed-form approval">
                <h3>{{ approval.tool_name }}</h3>
                <p class="managed-notice">{{ approval.server_label }} · {{ approval.server_url }}</p>
                <p class="approval-status" role="status">{{ labels[approval.status] }}</p>
                <pre aria-label="Tool arguments">{{ JSON.stringify(approval.arguments, null, 2) }}</pre>
                <div v-if="approval.status === 'pending'" class="managed-actions">
                    <button type="button" class="managed-button save" :disabled="!!deciding" @click="decide(approval, true)">Approve and run</button>
                    <button type="button" class="managed-button" :disabled="!!deciding" @click="decide(approval, false)">Deny</button>
                </div>
            </article>
        </section>

        <div class="managed-panel">
            <nav class="managed-picker" aria-label="MCP servers">
                <button type="button" :disabled="saving || !!checking" @click="select()">New server</button>
                <button
                    v-for="config in configs" :key="config.server_label" type="button" :disabled="saving || !!checking"
                    :aria-current="config.server_label === selected ? 'true' : undefined" @click="select(config)"
                >{{ config.name }}<span v-if="config.is_enabled" class="managed-notice"> · Enabled</span></button>
            </nav>
            <form v-if="draft" class="managed-form" @submit.prevent="save">
                <h2>{{ selected ? 'Edit server' : 'New server' }}</h2>
                <label>Name <input v-model="draft.name" required maxlength="255" /></label>
                <label>Server label <input v-model="draft.server_label" :readonly="!!selected" required maxlength="64" spellcheck="false" /></label>
                <label>Public HTTPS MCP URL <input v-model="draft.server_url" type="url" required maxlength="2048" spellcheck="false" /></label>
                <label>Description <input v-model="draft.server_description" maxlength="2048" /></label>
                <label>Allowed tools <textarea v-model="allowed" spellcheck="false" /><span class="managed-field-hint">Use one exact tool name per line.</span></label>
                <div v-if="selected" class="server-check">
                    <div class="managed-actions">
                        <button type="button" class="managed-button" :disabled="saving || !!checking" @click="checkServer('discover')">{{ checking === 'discover' ? 'Discovering…' : 'Discover tools' }}</button>
                        <button type="button" class="managed-button" :disabled="saving || !!checking" @click="checkServer('test')">{{ checking === 'test' ? 'Testing…' : 'Test connection' }}</button>
                    </div>
                    <p class="managed-notice">Checks use the saved server and only list tools.</p>
                    <p v-if="connectionStatus" class="managed-notice" role="status">{{ connectionStatus }}</p>
                    <div v-if="discoveredTools.length" class="discovered-tools" aria-label="Discovered tools">
                        <label v-for="name in discoveredTools" :key="name" class="enable-server">
                            <input type="checkbox" :checked="activeTools.includes(name)" @change="toggleTool(name, $event)" /> {{ name }}
                        </label>
                    </div>
                </div>
                <label class="enable-server"><input v-model="draft.is_enabled" type="checkbox" /> Enable for optional use in coaching</label>
                <p class="managed-notice">Every tool request requires approval. Enabled servers may be contacted to list their tools.</p>
                <div class="managed-actions">
                    <button type="submit" class="managed-button save" :disabled="saving || !!checking">Save server</button>
                    <button v-if="selected && !confirmingDelete" type="button" class="managed-button delete" :disabled="saving || !!checking" @click="confirmingDelete = true">Delete</button>
                    <template v-if="selected && confirmingDelete">
                        <button type="button" class="managed-button delete" :disabled="saving || !!checking" @click="configAction({action: 'delete', server_label: selected})">Confirm delete</button>
                        <button type="button" class="managed-button" :disabled="saving || !!checking" @click="confirmingDelete = false">Cancel</button>
                    </template>
                </div>
                <p v-if="error" class="managed-error" role="alert">{{ error }}</p>
                <details v-if="selected" class="server-credential">
                    <summary>Bearer token</summary>
                    <p class="managed-notice">{{ draft.has_authorization ? 'Token saved in macOS Keychain.' : 'This server has no saved token.' }}</p>
                    <label>New token <input v-model="token" type="password" autocomplete="new-password" spellcheck="false" /></label>
                    <div class="managed-actions">
                        <button type="button" class="managed-button" :disabled="saving || !!checking || !token.trim()" @click="saveToken">{{ draft.has_authorization ? 'Rotate token' : 'Save token' }}</button>
                        <button v-if="draft.has_authorization" type="button" class="managed-button delete" :disabled="saving || !!checking" @click="configAction({action: 'clear_token', server_label: selected}, selected)">Clear token</button>
                    </div>
                </details>
            </form>
            <p v-else-if="error" class="managed-error" role="alert">{{ error }}</p>
            <p v-else-if="loading" class="managed-notice" role="status">Loading servers…</p>
        </div>
    </main>
</template>

<style scoped>
.approvals { margin-bottom: 22px; }
.approvals h2 { margin: 0 0 8px; font-size: 17px; }
.approval { gap: 6px; margin-block: 9px; }
.approval h3, .approval p { margin: 0; overflow-wrap: anywhere; }
.approval pre { font-size: 12px; overflow-wrap: anywhere; white-space: pre-wrap; margin: 6px 0; }
.approval-status { color: var(--muted); font-size: 12px; }
.enable-server { display: flex; align-items: center; gap: 7px; }
.enable-server input { width: auto; }
.server-credential > :is(label, .managed-actions) { margin-block-start: 9px; }
.discovered-tools { margin-block-start: 9px; max-height: 160px; overflow: auto; }
.discovered-tools label { padding-block: 4px; overflow-wrap: anywhere; }
</style>

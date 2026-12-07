<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, onUnmounted, ref } from 'vue';

import type { Connection, DiscoveredTool } from '../../types';
import { debounce, host, message } from '../../util';

// What Clueless should know
const context = ref('');
const contextState = ref<'idle' | 'saving' | 'saved'>('idle');
const contextError = ref('');
let contextDirty = false;

async function persistContext() {
    contextDirty = false;
    contextState.value = 'saving';
    contextError.value = '';
    try {
        await invoke('save_knowledge', { context: context.value });
        contextState.value = 'saved';
    } catch (cause) {
        contextError.value = message(cause);
        contextState.value = 'idle';
    }
}
const saveContext = debounce(persistContext, 800);
function contextChanged() {
    contextDirty = true;
    contextState.value = 'idle';
    saveContext();
}

// MCP connections
interface Form {
    server_label: string | null;
    name: string;
    server_url: string;
    token: string;
    has_authorization: boolean;
    is_enabled: boolean;
    tools: DiscoveredTool[] | null;
    checked: string[];
}

const configs = ref<Connection[]>([]);
const form = ref<Form | null>(null);
const toolsOpen = ref(false);
const finding = ref(false);
const saving = ref(false);
const confirmRemove = ref(false);
const error = ref('');
const formError = ref('');

const writeCount = computed(() => form.value?.tools?.filter((tool) => !tool.read_only).length ?? 0);
const toolsSummary = computed(() => {
    const tools = form.value?.tools;
    if (!tools) return '';
    const count = `${tools.length} tool${tools.length === 1 ? '' : 's'} found`;
    if (!writeCount.value) return `${count} · all read-only`;
    return `${count} · ${writeCount.value} make${writeCount.value === 1 ? 's' : ''} changes`;
});
const canSave = computed(() => {
    const value = form.value;
    if (!value || saving.value || !value.name.trim() || !value.server_url.trim()) return false;
    return value.tools !== null && value.checked.length > 0;
});

function blank(): Form {
    return {
        server_label: null,
        name: '',
        server_url: '',
        token: '',
        has_authorization: false,
        is_enabled: true,
        tools: null,
        checked: [],
    };
}

function add() {
    form.value = blank();
    toolsOpen.value = false;
    confirmRemove.value = false;
    formError.value = '';
}

function edit(config: Connection) {
    form.value = {
        server_label: config.server_label,
        name: config.name,
        server_url: config.server_url,
        token: '',
        has_authorization: config.has_authorization,
        is_enabled: config.is_enabled,
        tools: config.allowed_tools.map((name) => ({ name, read_only: config.read_only_tools.includes(name) })),
        checked: [...config.allowed_tools],
    };
    toolsOpen.value = false;
    confirmRemove.value = false;
    formError.value = '';
}

function rowMeta(config: Connection) {
    const count = config.allowed_tools.length;
    const writes = count - config.read_only_tools.length;
    const parts = [host(config.server_url), `${count} tool${count === 1 ? '' : 's'}`];
    if (writes > 0) parts.push(`${writes} after calls only`);
    if (config.has_authorization) parts.push('token saved');
    return parts.join(' · ');
}

async function findTools() {
    const value = form.value;
    if (!value || !value.server_url.trim()) return;
    finding.value = true;
    formError.value = '';
    try {
        const urlChanged =
            value.server_label !== null &&
            configs.value.find((config) => config.server_label === value.server_label)?.server_url !== value.server_url.trim();
        const result = await invoke<{ tools: DiscoveredTool[] }>('connections', {
            request: {
                action: 'discover',
                server_url: value.server_url.trim(),
                ...(value.token.trim() ? { token: value.token.trim() } : {}),
                ...(value.server_label && !urlChanged ? { server_label: value.server_label } : {}),
            },
        });
        // Keep earlier choices; tools the server newly lists start checked.
        const previous = new Set(value.checked);
        const known = new Set((value.tools ?? []).map((tool) => tool.name));
        value.tools = result.tools;
        value.checked = result.tools.map((tool) => tool.name).filter((name) => !known.has(name) || previous.has(name));
        toolsOpen.value = true;
        if (!result.tools.length) formError.value = 'The server didn’t list any tools.';
    } catch (cause) {
        formError.value = message(cause);
    } finally {
        finding.value = false;
    }
}

async function send(request: Record<string, unknown>) {
    const result = await invoke<{ configs: Connection[] }>('connections', { request });
    configs.value = result.configs;
}

async function save() {
    const value = form.value;
    if (!value || !canSave.value) return;
    saving.value = true;
    formError.value = '';
    const readOnly = new Set((value.tools ?? []).filter((tool) => tool.read_only).map((tool) => tool.name));
    try {
        await send({
            action: 'save',
            config: {
                ...(value.server_label ? { server_label: value.server_label } : {}),
                name: value.name.trim(),
                server_url: value.server_url.trim(),
                allowed_tools: value.checked,
                read_only_tools: value.checked.filter((name) => readOnly.has(name)),
                is_enabled: value.is_enabled,
            },
            ...(value.token.trim() ? { token: value.token.trim() } : {}),
        });
        form.value = null;
    } catch (cause) {
        formError.value = message(cause);
    } finally {
        saving.value = false;
    }
}

async function toggle(config: Connection, enabled: boolean) {
    error.value = '';
    try {
        await send({
            action: 'save',
            config: {
                server_label: config.server_label,
                name: config.name,
                server_url: config.server_url,
                allowed_tools: config.allowed_tools,
                read_only_tools: config.read_only_tools,
                is_enabled: enabled,
            },
        });
    } catch (cause) {
        error.value = message(cause);
        configs.value = [...configs.value];
    }
}

async function remove() {
    const label = form.value?.server_label;
    if (!label) return;
    saving.value = true;
    formError.value = '';
    try {
        await send({ action: 'delete', server_label: label });
        form.value = null;
    } catch (cause) {
        formError.value = message(cause);
    } finally {
        saving.value = false;
        confirmRemove.value = false;
    }
}

// Joining meetings by link
interface ServiceStatus {
    source: 'saved' | 'invalid' | 'environment' | 'missing';
    address: string | null;
}
const service = ref<ServiceStatus | null>(null);
const serviceAddress = ref('');
const serviceToken = ref('');
const serviceBusy = ref(false);
const serviceError = ref('');
const serviceSaved = ref(false);

function showService(status: ServiceStatus) {
    service.value = status;
    serviceAddress.value = status.address ?? '';
    serviceToken.value = '';
}

async function saveService() {
    serviceBusy.value = true;
    serviceError.value = '';
    serviceSaved.value = false;
    try {
        showService(
            await invoke<ServiceStatus>('save_meeting_service', {
                address: serviceAddress.value.trim(),
                token: serviceToken.value.trim() || null,
            }),
        );
        serviceSaved.value = true;
    } catch (cause) {
        serviceError.value = message(cause);
    } finally {
        serviceBusy.value = false;
    }
}

async function removeService() {
    serviceBusy.value = true;
    serviceError.value = '';
    serviceSaved.value = false;
    try {
        showService(await invoke<ServiceStatus>('remove_meeting_service'));
    } catch (cause) {
        serviceError.value = message(cause);
    } finally {
        serviceBusy.value = false;
    }
}

// Preparing meetings with Claude: Claude starts the Clueless MCP server itself.
const mcpPath = ref('');
const copied = ref('');
const claudeCode = computed(() => `claude mcp add --scope user clueless -- "${mcpPath.value}" mcp`);
const claudeDesktop = computed(() => JSON.stringify({ mcpServers: { clueless: { command: mcpPath.value, args: ['mcp'] } } }, null, 2));

async function copy(which: string, text: string) {
    try {
        await navigator.clipboard.writeText(text);
        copied.value = which;
        setTimeout(() => (copied.value = copied.value === which ? '' : copied.value), 1600);
    } catch {
        copied.value = '';
    }
}

onMounted(async () => {
    invoke<string>('mcp_server_path')
        .then((path) => (mcpPath.value = path))
        .catch(() => (mcpPath.value = ''));
    const [knowledge, list, status] = await Promise.allSettled([
        invoke<{ context: string }>('knowledge'),
        invoke<{ configs: Connection[] }>('connections', { request: { action: 'list' } }),
        invoke<ServiceStatus>('meeting_service_status'),
    ]);
    if (status.status === 'fulfilled') showService(status.value);
    else serviceError.value = message(status.reason);
    if (knowledge.status === 'fulfilled') context.value = knowledge.value.context;
    else contextError.value = message(knowledge.reason);
    if (list.status === 'fulfilled') configs.value = list.value.configs;
    else error.value = message(list.reason);
});

onUnmounted(() => {
    if (contextDirty) saveContext.flush();
});
</script>

<template>
    <main class="body connections">
        <div>
            <h1 class="h1">Connections</h1>
            <p class="lede">What Clueless knows during your calls. Everything here is used on every call.</p>
        </div>

        <section aria-label="What Clueless should know">
            <label for="know" class="h2 tight block">What Clueless should know</label>
            <p class="sub">Things you’d tell a new rep: what you sell, pricing basics, common objections, competitors.</p>
            <textarea id="know" v-model="context" rows="9" class="area know" @input="contextChanged"></textarea>
            <div class="hint">
                {{ contextState === 'saving' ? 'Saving…' : contextState === 'saved' ? 'Saved just now' : contextDirty ? '' : 'Saved' }}
            </div>
            <p v-if="contextError" class="err">{{ contextError }}</p>
        </section>

        <section aria-label="Preparing meetings with Claude">
            <h2 class="h2 tight">Preparing meetings with Claude</h2>
            <p class="sub">
                Claude can read your calendar, CRM and past calls, then save a brief here before each meeting, so the coach knows what the meeting is
                for and who is on it. Add Clueless to Claude once, then ask Claude to “prepare my meetings today”.
            </p>
            <template v-if="mcpPath">
                <div class="setup">
                    <div class="setup-head">
                        <span class="label quiet">Claude Code: run in Terminal</span>
                        <button type="button" class="text sm flush-right" @click="copy('code', claudeCode)">
                            {{ copied === 'code' ? 'Copied' : 'Copy' }}
                        </button>
                    </div>
                    <pre class="snippet">{{ claudeCode }}</pre>
                </div>
                <div class="setup">
                    <div class="setup-head">
                        <span class="label quiet">Claude desktop app: add to claude_desktop_config.json</span>
                        <button type="button" class="text sm flush-right" @click="copy('desktop', claudeDesktop)">
                            {{ copied === 'desktop' ? 'Copied' : 'Copy' }}
                        </button>
                    </div>
                    <pre class="snippet">{{ claudeDesktop }}</pre>
                </div>
            </template>
        </section>

        <section aria-label="MCP connections">
            <div class="headrow">
                <h2 class="h2 tight">MCP connections</h2>
                <button type="button" class="text flush-right" @click="add">Add connection</button>
            </div>
            <div v-for="config in configs" :key="config.server_label" class="conn">
                <div class="who">
                    <div class="name">{{ config.name }}</div>
                    <div class="meta">{{ rowMeta(config) }}</div>
                </div>
                <div class="controls">
                    <input
                        type="checkbox"
                        class="switch"
                        :checked="config.is_enabled"
                        :aria-label="`Use ${config.name}`"
                        @change="toggle(config, ($event.target as HTMLInputElement).checked)"
                    />
                    <button type="button" class="text" @click="edit(config)">Edit</button>
                </div>
            </div>
            <div class="endline"></div>
            <p v-if="!configs.length" class="empty">
                No connections yet. Add your docs, CRM or pricing tools so Clueless can look things up during calls.
            </p>
            <p v-if="error" class="err">{{ error }}</p>
        </section>

        <section aria-label="Joining meetings by link" class="form">
            <div>
                <h2 class="h2 tight">Joining meetings by link</h2>
                <p class="sub">
                    The meeting service sends Clueless into Zoom, Meet, Teams, Webex and GoTo calls from a link.
                    {{
                        service?.source === 'saved'
                            ? 'Saved on this Mac.'
                            : service?.source === 'invalid'
                              ? 'The saved settings can’t be used. Remove them, or save new ones.'
                              : service?.source === 'environment'
                                ? 'Set by this Mac’s environment. Save it here to keep it in Keychain.'
                                : 'Not set up yet.'
                    }}
                </p>
            </div>
            <div>
                <label for="svc-url" class="label">Service address</label>
                <input id="svc-url" v-model="serviceAddress" class="input" type="url" placeholder="http://127.0.0.1:8102" />
            </div>
            <div>
                <label for="svc-token" class="label">Access token</label>
                <input
                    id="svc-token"
                    v-model="serviceToken"
                    class="input"
                    type="password"
                    autocomplete="off"
                    :placeholder="service?.source === 'saved' ? 'Saved — enter a new one to replace it' : ''"
                />
            </div>
            <div class="actions">
                <button
                    type="button"
                    class="primary"
                    :disabled="serviceBusy || !serviceAddress.trim() || (service?.source !== 'saved' && !serviceToken.trim())"
                    @click="saveService"
                >
                    {{ serviceBusy ? 'Checking…' : 'Save' }}
                </button>
                <span v-if="serviceSaved" class="hint">Connected</span>
                <button
                    v-if="service?.source === 'saved' || service?.source === 'invalid'"
                    type="button"
                    class="text remove"
                    :disabled="serviceBusy"
                    @click="removeService"
                >
                    Remove
                </button>
            </div>
            <p v-if="serviceError" class="err">{{ serviceError }}</p>
        </section>

        <section v-if="form" :aria-label="form.server_label ? 'Edit connection' : 'Add a connection'" class="form fade">
            <h2 class="h2 tight">{{ form.server_label ? `Edit ${form.name || 'connection'}` : 'Add a connection' }}</h2>
            <div>
                <label for="c-name" class="label">Name</label><input id="c-name" v-model="form.name" class="input" placeholder="Product docs" />
            </div>
            <div>
                <label for="c-url" class="label">Server URL</label>
                <input id="c-url" v-model="form.server_url" class="input" type="url" placeholder="https://docs.example.com/mcp" />
            </div>
            <div>
                <label for="c-token" class="label">Access token <span class="quiet">— optional</span></label>
                <input
                    id="c-token"
                    v-model="form.token"
                    class="input"
                    type="password"
                    autocomplete="off"
                    :placeholder="form.has_authorization ? 'Saved — enter a new one to replace it' : ''"
                />
            </div>

            <div>
                <button v-if="form.tools" type="button" class="disclose" :aria-expanded="toolsOpen" @click="toolsOpen = !toolsOpen">
                    <span>{{ toolsSummary }}</span>
                    <span class="quiet">{{ toolsOpen ? 'Hide' : 'Choose tools' }}</span>
                </button>
                <div v-if="form.tools && toolsOpen" class="tools">
                    <label v-for="tool in form.tools" :key="tool.name" class="tool">
                        <input v-model="form.checked" type="checkbox" :value="tool.name" />
                        <span class="tname">{{ tool.name }}</span>
                        <span :class="tool.read_only ? 'ro' : 'rw'">
                            {{ tool.read_only ? 'Read-only' : 'Makes changes · after calls only' }}
                        </span>
                    </label>
                    <div class="endline"></div>
                </div>
                <button type="button" class="text flush-left find" :disabled="finding || !form.server_url.trim()" @click="findTools">
                    {{ finding ? 'Looking for tools…' : form.tools ? 'Check tools again' : 'Find tools' }}
                </button>
                <p class="hint">
                    Tools their server marks read-only run on their own during calls. Every other tool never runs live — Clueless offers it as a to-do
                    after the call.
                </p>
            </div>

            <div class="actions">
                <template v-if="confirmRemove">
                    <span class="confirm">Remove this connection?</span>
                    <button type="button" class="text danger" :disabled="saving" @click="remove">Remove</button>
                    <button type="button" class="text" @click="confirmRemove = false">Cancel</button>
                </template>
                <template v-else>
                    <button type="button" class="primary" :disabled="!canSave" @click="save">
                        {{ saving ? 'Saving…' : 'Save connection' }}
                    </button>
                    <button type="button" class="text" @click="form = null">Cancel</button>
                    <button v-if="form.server_label" type="button" class="text remove" @click="confirmRemove = true">Remove</button>
                </template>
            </div>
            <p v-if="formError" class="err">{{ formError }}</p>
        </section>
    </main>
</template>

<style scoped>
.connections {
    gap: 56px;
}
.block {
    display: block;
}
.sub {
    margin: 6px 0 14px;
    font-size: 13px;
    color: var(--t3);
}
.know {
    padding: 14px 16px;
    line-height: 1.65;
}
.conn {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 16px;
    align-items: center;
    padding: 18px 0;
    border-top: 1px solid var(--line);
}
.who {
    min-width: 0;
}
.name {
    font-size: 15px;
}
.meta {
    margin-top: 3px;
    font-size: 13px;
    color: var(--t2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.controls {
    display: flex;
    align-items: center;
    gap: 8px;
}
.setup {
    margin-top: 14px;
}
.setup-head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
}
.snippet {
    margin: 0;
    padding: 12px 14px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--sheet);
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-all;
    user-select: text;
}
.empty {
    padding: 16px 0 0;
    font-size: 14px;
    color: var(--t3);
}
.form {
    display: flex;
    flex-direction: column;
    gap: 20px;
}
.disclose {
    width: 100%;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 14px 0;
    border: 0;
    border-top: 1px solid var(--line);
    border-bottom: 1px solid var(--line);
    background: transparent;
    color: var(--t1);
    font-size: 14px;
    cursor: pointer;
    text-align: left;
}
.tools {
    margin-top: 4px;
}
.tool {
    display: grid;
    grid-template-columns: 20px minmax(0, 1fr) auto;
    gap: 12px;
    align-items: center;
    padding: 12px 0;
    border-top: 1px solid var(--line);
    font-size: 14px;
    cursor: pointer;
}
.tname {
    overflow-wrap: anywhere;
}
.ro {
    font-size: 13px;
    color: var(--t3);
}
.rw {
    font-size: 13px;
    color: var(--danger);
}
.find {
    margin-top: 8px;
}
.actions {
    display: flex;
    gap: 6px;
    align-items: center;
}
.remove {
    margin-left: auto;
}
.confirm {
    margin-right: 6px;
    font-size: 14px;
    color: var(--t2);
}
</style>

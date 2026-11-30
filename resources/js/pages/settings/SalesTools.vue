<script setup lang="ts">
import HeadingSmall from '@/components/HeadingSmall.vue';
import InputError from '@/components/InputError.vue';
import { Button } from '@/components/ui/button';
import SettingsLayout from '@/layouts/settings/Layout.vue';
import { type McpDiscoveredTool, normalizeImportedTools, sanitizeMcpErrorMessage, verifyMcpImport } from '@/services/mcpImportVerifier';
import { Head } from '@inertiajs/vue3';
import axios from 'axios';
import {
    CalendarDays,
    Check,
    CheckCircle2,
    ChevronDown,
    Cloud,
    Database,
    Eye,
    EyeOff,
    FileStack,
    FolderOpen,
    KeyRound,
    LoaderCircle,
    Mail,
    MessageSquare,
    Plus,
    RefreshCw,
    Search,
    ShieldCheck,
    Trash2,
    TriangleAlert,
    X,
} from 'lucide-vue-next';
import { computed, reactive, ref, watch } from 'vue';

type ConnectionMode = 'remote' | 'connector';
type ConnectionState = 'idle' | 'connecting' | 'connected' | 'error';
type TrustStatus = 'unverified' | 'trusted' | 'blocked';

interface SalesToolMetadata {
    connector_preset?: string | null;
}

interface SalesTool {
    id: string;
    name: string;
    server_label: string;
    server_url?: string | null;
    connector_id?: string | null;
    server_description?: string | null;
    allowed_tools?: string[] | null;
    require_approval: 'always' | 'never' | 'selective';
    is_enabled: boolean;
    is_read_only: boolean;
    defer_loading?: boolean;
    trust_status?: TrustStatus;
    has_authorization: boolean;
    has_headers?: boolean;
    oauth_token_expires_at?: string | null;
    capability_snapshot?: {
        tools?: unknown;
    } | null;
    capability_attestation?: string | null;
    capabilities_discovered_at?: string | null;
    verified_read_only_tools?: string[];
    metadata?: SalesToolMetadata | null;
}

interface HeaderRow {
    id: number;
    key: string;
    value: string;
}

interface ConnectorPreset {
    id: string;
    name: string;
    description: string;
    icon: typeof MessageSquare;
}

interface DiscoveryResponse {
    clientSecret?: string;
    session?: { model?: string };
    tools?: unknown;
    capability_snapshot?: Record<string, unknown>;
    capability_attestation?: string;
    tested_at?: string;
    warnings?: string[];
}

interface ConnectionResult {
    success: boolean;
    message: string;
    tools?: McpDiscoveredTool[];
}

const connectorPresets: ConnectorPreset[] = [
    { id: 'connector_microsoftteams', name: 'Microsoft Teams', description: 'Messages and channels', icon: MessageSquare },
    { id: 'connector_sharepoint', name: 'SharePoint', description: 'Sites and documents', icon: FileStack },
    { id: 'connector_googledrive', name: 'Google Drive', description: 'Files and folders', icon: FolderOpen },
    { id: 'connector_gmail', name: 'Gmail', description: 'Mail and threads', icon: Mail },
    { id: 'connector_outlookemail', name: 'Outlook Mail', description: 'Mail and conversations', icon: Mail },
    { id: 'connector_outlookcalendar', name: 'Outlook Calendar', description: 'Events and schedules', icon: CalendarDays },
    { id: 'connector_googlecalendar', name: 'Google Calendar', description: 'Events and schedules', icon: CalendarDays },
    { id: 'connector_dropbox', name: 'Dropbox', description: 'Files and folders', icon: Cloud },
];

const props = defineProps<{
    tools: SalesTool[];
}>();

const tools = ref<SalesTool[]>(props.tools ?? []);
const saving = ref(false);
const editingId = ref<string | null>(null);
const errors = ref<Record<string, string[]>>({});
const testingId = ref<string | null>(null);
const testResults = ref<Record<string, ConnectionResult>>({});
const connectionMode = ref<ConnectionMode>('remote');
const connectionState = ref<ConnectionState>('idle');
const connectionMessage = ref('');
const discoveredTools = ref<McpDiscoveredTool[]>([]);
const selectedToolNames = ref<string[]>([]);
const capabilitySnapshot = ref<Record<string, unknown> | null>(null);
const capabilityAttestation = ref('');
const capabilitiesDiscoveredAt = ref('');
const discoveryWarnings = ref<string[]>([]);
const headerRows = ref<HeaderRow[]>([]);
const nextHeaderId = ref(1);
const showAuthorization = ref(false);
const labelWasEdited = ref(false);
const loadedConnectionSignature = ref('');
const capabilityConnectionSignature = ref('');
const suppressConnectionModeWatch = ref(false);

const form = reactive({
    name: '',
    server_label: '',
    server_description: '',
    server_url: '',
    connector_id: '',
    connector_preset: '',
    authorization: '',
    token_expires_at: '',
    require_approval: 'always' as 'always' | 'never' | 'selective',
    is_enabled: true,
    is_read_only: true,
    defer_loading: true,
    trust_status: 'unverified' as TrustStatus,
    has_authorization: false,
    has_headers: false,
});

const fieldClass =
    'w-full rounded-md border border-gray-300 bg-white px-3 py-2 text-sm text-gray-900 outline-none transition focus:border-gray-500 focus:ring-2 focus:ring-gray-200 dark:border-gray-700 dark:bg-gray-950 dark:text-gray-100 dark:focus:border-gray-500 dark:focus:ring-gray-800';

const isEditing = computed(() => editingId.value !== null);
const selectedDiscoveredTools = computed(() => discoveredTools.value.filter((tool) => selectedToolNames.value.includes(tool.name)));
const explicitlyReadOnly = computed(
    () => selectedDiscoveredTools.value.length > 0 && selectedDiscoveredTools.value.every((tool) => tool.access === 'read'),
);
const hasRiskySelection = computed(() => selectedDiscoveredTools.value.some((tool) => tool.access !== 'read'));
const selectedReadOnlyCount = computed(() => selectedDiscoveredTools.value.filter((tool) => tool.access === 'read').length);
const currentConnectionSignature = computed(() =>
    JSON.stringify({
        server_label: form.server_label.trim(),
        server_url: connectionMode.value === 'remote' ? form.server_url.trim() : null,
        connector_id: connectionMode.value === 'connector' ? form.connector_id.trim() : null,
        authorization_replacement: form.authorization.trim() || null,
        header_replacements: connectionMode.value === 'remote' ? (headerPayload() ?? null) : null,
    }),
);
const hasAttestedCapabilities = computed(
    () =>
        capabilitySnapshot.value !== null &&
        capabilityConnectionSignature.value === currentConnectionSignature.value &&
        (capabilityAttestation.value.length === 64 || (isEditing.value && form.trust_status === 'trusted')),
);
const canUseApprovalFreeReads = computed(() => form.trust_status === 'trusted' && hasAttestedCapabilities.value && selectedReadOnlyCount.value > 0);
const effectiveReadOnly = computed(() => (discoveredTools.value.length > 0 ? explicitlyReadOnly.value : form.is_read_only));
const connectionSourceReady = computed(() =>
    connectionMode.value === 'remote' ? form.server_url.trim().length > 0 : form.connector_id.trim().length > 0,
);
const selectedToolCount = computed(() => selectedToolNames.value.length);
const canSave = computed(
    () =>
        !saving.value &&
        form.name.trim().length > 0 &&
        form.server_label.trim().length > 0 &&
        connectionSourceReady.value &&
        selectedToolNames.value.length > 0 &&
        (isEditing.value || connectionState.value === 'connected'),
);
const tokenExpired = computed(() => {
    return isExpired(form.token_expires_at);
});

watch(
    () => form.name,
    (name) => {
        if (labelWasEdited.value || isEditing.value) return;
        form.server_label = slugifyLabel(name);
    },
);

watch([effectiveReadOnly, canUseApprovalFreeReads, () => form.trust_status], ([isReadOnly, canUseSafeReads, trustStatus]) => {
    form.is_read_only = isReadOnly;
    if (trustStatus !== 'trusted' || !canUseSafeReads) {
        form.require_approval = 'always';
    } else if (!isReadOnly && form.require_approval === 'never') {
        form.require_approval = 'selective';
    }
    if (trustStatus === 'blocked') form.is_enabled = false;
});

watch(connectionMode, (mode, previousMode) => {
    if (mode === previousMode) return;
    if (suppressConnectionModeWatch.value) return;
    if (mode === 'remote') {
        form.connector_id = '';
        form.connector_preset = '';
    } else {
        form.server_url = '';
        headerRows.value = [];
    }
    clearDiscovery();
});

watch(currentConnectionSignature, (signature) => {
    if (capabilityConnectionSignature.value && signature !== capabilityConnectionSignature.value) {
        clearDiscovery();
    }
});

function slugifyLabel(value: string): string {
    return value
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, '_')
        .replace(/^_+|_+$/g, '')
        .slice(0, 64);
}

function toLocalDateTime(value?: string | null): string {
    if (!value) return '';
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return '';
    const offset = date.getTimezoneOffset() * 60_000;

    return new Date(date.getTime() - offset).toISOString().slice(0, 16);
}

function isExpired(value?: string | null): boolean {
    if (!value) return false;
    const expiresAt = new Date(value);

    return !Number.isNaN(expiresAt.getTime()) && expiresAt.getTime() <= Date.now();
}

function formatDateTime(value?: string | null): string {
    if (!value) return '';
    const date = new Date(value);

    return Number.isNaN(date.getTime()) ? '' : date.toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
}

function clearDiscovery(): void {
    discoveredTools.value = [];
    selectedToolNames.value = [];
    capabilitySnapshot.value = null;
    capabilityAttestation.value = '';
    capabilitiesDiscoveredAt.value = '';
    discoveryWarnings.value = [];
    capabilityConnectionSignature.value = '';
    connectionState.value = 'idle';
    connectionMessage.value = '';
    if (form.trust_status === 'trusted') form.trust_status = 'unverified';
}

function resetForm(): void {
    editingId.value = null;
    errors.value = {};
    connectionMode.value = 'remote';
    connectionState.value = 'idle';
    connectionMessage.value = '';
    discoveredTools.value = [];
    selectedToolNames.value = [];
    capabilitySnapshot.value = null;
    capabilityAttestation.value = '';
    capabilitiesDiscoveredAt.value = '';
    discoveryWarnings.value = [];
    headerRows.value = [];
    showAuthorization.value = false;
    labelWasEdited.value = false;
    loadedConnectionSignature.value = '';
    Object.assign(form, {
        name: '',
        server_label: '',
        server_description: '',
        server_url: '',
        connector_id: '',
        connector_preset: '',
        authorization: '',
        token_expires_at: '',
        require_approval: 'always',
        is_enabled: true,
        is_read_only: true,
        defer_loading: true,
        trust_status: 'unverified',
        has_authorization: false,
        has_headers: false,
    });
}

function editTool(tool: SalesTool): void {
    const metadata = tool.metadata ?? {};
    editingId.value = tool.id;
    errors.value = {};
    suppressConnectionModeWatch.value = true;
    connectionMode.value = tool.connector_id ? 'connector' : 'remote';
    queueMicrotask(() => {
        suppressConnectionModeWatch.value = false;
    });
    labelWasEdited.value = true;
    headerRows.value = [];
    showAuthorization.value = false;
    Object.assign(form, {
        name: tool.name,
        server_label: tool.server_label,
        server_description: tool.server_description ?? '',
        server_url: tool.server_url ?? '',
        connector_id: tool.connector_id ?? '',
        connector_preset: metadata.connector_preset ?? tool.connector_id ?? '',
        authorization: '',
        token_expires_at: toLocalDateTime(tool.oauth_token_expires_at),
        require_approval: tool.require_approval,
        is_enabled: tool.is_enabled,
        is_read_only: tool.is_read_only,
        defer_loading: tool.defer_loading ?? true,
        trust_status: tool.trust_status ?? 'unverified',
        has_authorization: tool.has_authorization,
        has_headers: tool.has_headers ?? false,
    });

    capabilitySnapshot.value = tool.capability_snapshot ?? null;
    capabilityAttestation.value = tool.capability_attestation ?? '';
    capabilitiesDiscoveredAt.value = tool.capabilities_discovered_at ?? '';
    discoveredTools.value = normalizeImportedTools(tool.capability_snapshot?.tools ?? []);
    selectedToolNames.value = [...(tool.allowed_tools ?? [])];
    loadedConnectionSignature.value = currentConnectionSignature.value;
    capabilityConnectionSignature.value = discoveredTools.value.length > 0 ? currentConnectionSignature.value : '';
    connectionState.value = discoveredTools.value.length > 0 ? 'connected' : 'idle';
    connectionMessage.value = discoveredTools.value.length > 0 ? `${discoveredTools.value.length} tools loaded from the last discovery` : '';
}

function selectPreset(preset: ConnectorPreset): void {
    form.connector_id = preset.id;
    form.connector_preset = preset.id;
    if (!form.name.trim()) form.name = preset.name;
    if (!form.server_description.trim()) form.server_description = `${preset.name} knowledge for sales conversations`;
    clearDiscovery();
}

function addHeader(): void {
    headerRows.value.push({ id: nextHeaderId.value++, key: '', value: '' });
}

function removeHeader(id: number): void {
    headerRows.value = headerRows.value.filter((header) => header.id !== id);
}

function toggleTool(name: string): void {
    selectedToolNames.value = selectedToolNames.value.includes(name)
        ? selectedToolNames.value.filter((selected) => selected !== name)
        : [...selectedToolNames.value, name];
}

function selectReadOnlyTools(): void {
    selectedToolNames.value = discoveredTools.value.filter((tool) => tool.access === 'read').map((tool) => tool.name);
}

function selectAllTools(): void {
    selectedToolNames.value = discoveredTools.value.map((tool) => tool.name);
}

function accessLabel(tool: McpDiscoveredTool): string {
    if (tool.access === 'read') return 'Read';
    if (tool.access === 'write') return tool.annotations.destructiveHint ? 'Write, destructive' : 'Write';

    return 'Unknown';
}

function headerPayload(): Record<string, string> | undefined {
    const headers = Object.fromEntries(
        headerRows.value
            .map((header) => [header.key.trim(), header.value.trim()] as const)
            .filter(([key, value]) => key.length > 0 && value.length > 0),
    );

    return Object.keys(headers).length > 0 ? headers : undefined;
}

function sanitizedDiscoveredTools(): McpDiscoveredTool[] {
    return discoveredTools.value.map(({ name, description, access, annotations }) => ({
        name,
        description,
        access,
        annotations,
    }));
}

function buildPayload(options: { discovery?: boolean } = {}) {
    const isReadOnly = discoveredTools.value.length > 0 ? explicitlyReadOnly.value : form.is_read_only;
    const metadata: SalesToolMetadata = {
        connector_preset: connectionMode.value === 'connector' ? form.connector_preset || form.connector_id : null,
    };
    const payload: Record<string, unknown> = {
        name: form.name.trim(),
        server_label: form.server_label.trim(),
        server_description: form.server_description.trim(),
        server_url: connectionMode.value === 'remote' ? form.server_url.trim() || null : null,
        connector_id: connectionMode.value === 'connector' ? form.connector_id.trim() || null : null,
        authorization: form.authorization.trim() || undefined,
        headers: connectionMode.value === 'remote' ? headerPayload() : undefined,
        allowed_tools: options.discovery ? undefined : [...selectedToolNames.value],
        require_approval: form.require_approval,
        is_enabled: form.is_enabled,
        is_read_only: isReadOnly,
        defer_loading: form.defer_loading,
        trust_status: form.trust_status,
        oauth_token_expires_at: form.token_expires_at ? new Date(form.token_expires_at).toISOString() : null,
        metadata,
    };

    if (capabilitySnapshot.value) payload.capability_snapshot = capabilitySnapshot.value;
    if (capabilityAttestation.value) payload.capability_attestation = capabilityAttestation.value;
    if (capabilitiesDiscoveredAt.value) payload.capabilities_discovered_at = capabilitiesDiscoveredAt.value;

    if (isEditing.value && !form.authorization.trim()) delete payload.authorization;
    if (isEditing.value && !headerPayload()) delete payload.headers;

    return payload;
}

function importedToolsFromResponse(data: DiscoveryResponse): Promise<McpDiscoveredTool[]> {
    const imported = normalizeImportedTools(data.tools);
    if (imported.length > 0) return Promise.resolve(imported);
    if (!data.clientSecret || !data.session?.model) {
        return Promise.reject(new Error('The discovery response did not include tools or a validation session'));
    }

    return verifyMcpImport(data.clientSecret, data.session.model);
}

async function discoverTools(): Promise<void> {
    errors.value = {};
    if (!connectionSourceReady.value || !form.name.trim() || !form.server_label.trim()) {
        connectionState.value = 'error';
        connectionMessage.value = 'Add a name, server label, and connection source before discovery.';
        return;
    }

    connectionState.value = 'connecting';
    connectionMessage.value = 'Connecting and importing the tool catalog...';

    try {
        let data: DiscoveryResponse;
        const useSavedConnection =
            isEditing.value && currentConnectionSignature.value === loadedConnectionSignature.value && !form.authorization.trim() && !headerPayload();

        if (useSavedConnection) {
            const response = await axios.post(`/api/sales-tools/${editingId.value}/test-responses`);
            data = response.data;
        } else {
            const response = await axios.post('/api/sales-tools/discover', buildPayload({ discovery: true }));
            data = response.data;
        }

        const importedTools = await importedToolsFromResponse(data);
        discoveredTools.value = importedTools;
        capabilitySnapshot.value = data.capability_snapshot ?? { tools: sanitizedDiscoveredTools() };
        capabilityAttestation.value = data.capability_attestation ?? '';
        capabilitiesDiscoveredAt.value = data.tested_at ?? '';
        discoveryWarnings.value = data.warnings ?? [];
        capabilityConnectionSignature.value = currentConnectionSignature.value;
        const importedNames = new Set(importedTools.map((tool) => tool.name));
        const retainedSelections = selectedToolNames.value.filter((name) => importedNames.has(name));
        selectedToolNames.value =
            retainedSelections.length > 0 ? retainedSelections : importedTools.filter((tool) => tool.access === 'read').map((tool) => tool.name);
        connectionState.value = 'connected';
        connectionMessage.value = `${importedTools.length} tool${importedTools.length === 1 ? '' : 's'} discovered`;
    } catch (error: any) {
        connectionState.value = 'error';
        if ([404, 405].includes(error.response?.status) && !editingId.value) {
            connectionMessage.value = 'This build does not yet provide save-free MCP discovery.';
        } else {
            connectionMessage.value = sanitizeMcpErrorMessage(
                error.response?.data?.message ?? error.response?.data?.error ?? error.message ?? 'Unable to discover MCP tools.',
            );
        }
    }
}

async function saveTool(): Promise<void> {
    saving.value = true;
    errors.value = {};

    try {
        const payload = buildPayload();
        const request = isEditing.value ? axios.put(`/api/sales-tools/${editingId.value}`, payload) : axios.post('/api/sales-tools', payload);
        const { data } = await request;
        if (isEditing.value) {
            tools.value = tools.value.map((tool) => (tool.id === data.tool.id ? data.tool : tool));
        } else {
            tools.value.unshift(data.tool);
        }
        resetForm();
    } catch (error: any) {
        errors.value = error.response?.data?.errors ?? { form: [sanitizeMcpErrorMessage(error.response?.data?.message ?? error.message)] };
    } finally {
        saving.value = false;
    }
}

async function deleteTool(tool: SalesTool): Promise<void> {
    if (!confirm(`Delete ${tool.name}?`)) return;
    await axios.delete(`/api/sales-tools/${tool.id}`);
    tools.value = tools.value.filter((item) => item.id !== tool.id);
    if (editingId.value === tool.id) resetForm();
}

async function testTool(tool: SalesTool): Promise<void> {
    testingId.value = tool.id;
    delete testResults.value[tool.id];
    try {
        const { data } = await axios.post(`/api/sales-tools/${tool.id}/test-responses`);
        const importedTools = await importedToolsFromResponse(data);
        testResults.value[tool.id] = {
            success: true,
            message: `${importedTools.length} tool${importedTools.length === 1 ? '' : 's'} ready`,
            tools: importedTools,
        };
    } catch (error: any) {
        testResults.value[tool.id] = {
            success: false,
            message: sanitizeMcpErrorMessage(error.response?.data?.message ?? error.message ?? 'Unable to validate this connection.'),
        };
    } finally {
        testingId.value = null;
    }
}
</script>

<template>
    <Head title="Sales tools" />

    <SettingsLayout>
        <div class="space-y-6">
            <HeadingSmall title="Knowledge connections" description="MCP adapters for live sales context and analysis." />

            <form class="overflow-hidden rounded-lg border border-gray-200 bg-white dark:border-gray-800 dark:bg-gray-950" @submit.prevent="saveTool">
                <div class="flex flex-wrap items-center justify-between gap-3 border-b border-gray-200 px-5 py-4 dark:border-gray-800">
                    <div>
                        <h2 class="text-sm font-semibold text-gray-950 dark:text-white">{{ isEditing ? 'Edit MCP adapter' : 'Add MCP adapter' }}</h2>
                        <p class="mt-0.5 text-xs text-gray-500">Credentials remain encrypted and are never returned to this screen.</p>
                    </div>
                    <Button v-if="isEditing" type="button" variant="ghost" size="sm" @click="resetForm">
                        <X class="size-4" />
                        Cancel
                    </Button>
                </div>

                <div class="grid grid-cols-2 border-b border-gray-200 dark:border-gray-800" aria-label="Connection type">
                    <button
                        type="button"
                        class="flex items-center justify-center gap-2 border-r border-gray-200 px-4 py-3 text-sm transition dark:border-gray-800"
                        :class="
                            connectionMode === 'remote'
                                ? 'bg-gray-950 font-medium text-white dark:bg-white dark:text-gray-950'
                                : 'text-gray-600 hover:bg-gray-50 dark:text-gray-300 dark:hover:bg-gray-900'
                        "
                        @click="connectionMode = 'remote'"
                    >
                        <Database class="size-4" />
                        Remote MCP server
                    </button>
                    <button
                        type="button"
                        class="flex items-center justify-center gap-2 px-4 py-3 text-sm transition"
                        :class="
                            connectionMode === 'connector'
                                ? 'bg-gray-950 font-medium text-white dark:bg-white dark:text-gray-950'
                                : 'text-gray-600 hover:bg-gray-50 dark:text-gray-300 dark:hover:bg-gray-900'
                        "
                        @click="connectionMode = 'connector'"
                    >
                        <Cloud class="size-4" />
                        OpenAI connector
                    </button>
                </div>

                <div class="space-y-5 px-5 py-5">
                    <div v-if="connectionMode === 'connector'" class="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
                        <button
                            v-for="preset in connectorPresets"
                            :key="preset.id"
                            type="button"
                            class="flex min-h-20 items-start gap-3 rounded-md border p-3 text-left transition"
                            :class="
                                form.connector_id === preset.id
                                    ? 'border-gray-950 bg-gray-50 ring-1 ring-gray-950 dark:border-white dark:bg-gray-900 dark:ring-white'
                                    : 'border-gray-200 hover:border-gray-400 dark:border-gray-800 dark:hover:border-gray-600'
                            "
                            @click="selectPreset(preset)"
                        >
                            <component :is="preset.icon" class="mt-0.5 size-4 shrink-0" />
                            <span class="min-w-0">
                                <span class="block text-sm font-medium text-gray-950 dark:text-white">{{ preset.name }}</span>
                                <span class="mt-0.5 block text-xs text-gray-500">{{ preset.description }}</span>
                            </span>
                            <Check v-if="form.connector_id === preset.id" class="ml-auto size-4 shrink-0" />
                        </button>
                    </div>

                    <div class="grid gap-4 md:grid-cols-2">
                        <label class="space-y-1.5 text-sm">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Connection name</span>
                            <input v-model="form.name" :class="fieldClass" placeholder="Savvy Intelligence" autocomplete="off" />
                            <InputError :message="errors.name?.[0]" />
                        </label>
                        <label class="space-y-1.5 text-sm">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Server label</span>
                            <input
                                v-model="form.server_label"
                                :class="fieldClass"
                                placeholder="savvy_intelligence"
                                autocomplete="off"
                                @input="labelWasEdited = true"
                            />
                            <InputError :message="errors.server_label?.[0]" />
                        </label>
                        <label class="space-y-1.5 text-sm md:col-span-2">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Server description</span>
                            <textarea
                                v-model="form.server_description"
                                :class="[fieldClass, 'min-h-20 resize-y']"
                                placeholder="Customer, product, and implementation knowledge for sales conversations"
                            />
                        </label>
                        <label v-if="connectionMode === 'remote'" class="space-y-1.5 text-sm md:col-span-2">
                            <span class="font-medium text-gray-800 dark:text-gray-200">MCP server URL</span>
                            <input v-model="form.server_url" :class="fieldClass" placeholder="https://knowledge.example.com/mcp" inputmode="url" />
                            <InputError :message="errors.server_url?.[0]" />
                        </label>
                        <label v-else class="space-y-1.5 text-sm md:col-span-2">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Connector ID</span>
                            <div class="relative">
                                <select v-model="form.connector_id" :class="[fieldClass, 'appearance-none pr-9']">
                                    <option value="">Choose a connector</option>
                                    <option v-for="preset in connectorPresets" :key="preset.id" :value="preset.id">
                                        {{ preset.name }} - {{ preset.id }}
                                    </option>
                                </select>
                                <ChevronDown class="pointer-events-none absolute top-1/2 right-3 size-4 -translate-y-1/2 text-gray-400" />
                            </div>
                            <InputError :message="errors.connector_id?.[0]" />
                        </label>
                    </div>
                </div>

                <div class="border-y border-gray-200 bg-gray-50/70 px-5 py-5 dark:border-gray-800 dark:bg-gray-900/40">
                    <div class="mb-4 flex items-center gap-2">
                        <KeyRound class="size-4 text-gray-500" />
                        <h3 class="text-sm font-semibold text-gray-950 dark:text-white">Authentication</h3>
                    </div>
                    <div
                        v-if="connectionMode === 'connector'"
                        class="mb-4 flex gap-2 rounded-md border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-900 dark:border-amber-900/70 dark:bg-amber-950/30 dark:text-amber-200"
                    >
                        <TriangleAlert class="mt-0.5 size-4 shrink-0" />
                        <span>Paste an OAuth access token. Automatic provider sign-in and token refresh are not connected in this build.</span>
                    </div>
                    <div class="grid gap-4 md:grid-cols-2">
                        <label class="space-y-1.5 text-sm">
                            <span class="font-medium text-gray-800 dark:text-gray-200">
                                {{ connectionMode === 'connector' ? 'OAuth access token' : 'Bearer token' }}
                            </span>
                            <div class="relative">
                                <input
                                    v-model="form.authorization"
                                    :type="showAuthorization ? 'text' : 'password'"
                                    :class="[fieldClass, 'pr-10']"
                                    :placeholder="form.has_authorization ? 'Stored - enter a replacement' : 'Optional'"
                                    autocomplete="new-password"
                                />
                                <button
                                    type="button"
                                    class="absolute top-1/2 right-2 flex size-7 -translate-y-1/2 items-center justify-center text-gray-500 hover:text-gray-900 dark:hover:text-white"
                                    :title="showAuthorization ? 'Hide token' : 'Show token'"
                                    @click="showAuthorization = !showAuthorization"
                                >
                                    <EyeOff v-if="showAuthorization" class="size-4" />
                                    <Eye v-else class="size-4" />
                                </button>
                            </div>
                        </label>
                        <label class="space-y-1.5 text-sm">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Token expires</span>
                            <input v-model="form.token_expires_at" type="datetime-local" :class="fieldClass" />
                            <span v-if="tokenExpired" class="text-xs text-red-600 dark:text-red-400">Token is expired</span>
                            <span v-else class="text-xs text-gray-500">Optional metadata; refresh remains manual.</span>
                        </label>
                    </div>

                    <div v-if="connectionMode === 'remote'" class="mt-4 space-y-2">
                        <div class="flex items-center justify-between gap-3">
                            <div>
                                <div class="text-sm font-medium text-gray-800 dark:text-gray-200">Custom headers</div>
                                <div v-if="form.has_headers && headerRows.length === 0" class="text-xs text-gray-500">
                                    Stored headers are retained unless replacements are added.
                                </div>
                            </div>
                            <Button type="button" variant="outline" size="sm" @click="addHeader">
                                <Plus class="size-4" />
                                Add header
                            </Button>
                        </div>
                        <div v-for="header in headerRows" :key="header.id" class="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_2rem] gap-2">
                            <input v-model="header.key" :class="fieldClass" placeholder="Header name" autocomplete="off" />
                            <input
                                v-model="header.value"
                                type="password"
                                :class="fieldClass"
                                placeholder="Header value"
                                autocomplete="new-password"
                            />
                            <button
                                type="button"
                                class="flex size-8 items-center justify-center self-center text-gray-500 hover:text-red-600"
                                title="Remove header"
                                @click="removeHeader(header.id)"
                            >
                                <Trash2 class="size-4" />
                            </button>
                        </div>
                    </div>
                </div>

                <div class="space-y-4 px-5 py-5">
                    <div class="flex flex-wrap items-center justify-between gap-3">
                        <div>
                            <div class="flex items-center gap-2">
                                <Search class="size-4 text-gray-500" />
                                <h3 class="text-sm font-semibold text-gray-950 dark:text-white">Tool discovery</h3>
                            </div>
                            <p class="mt-1 text-xs text-gray-500">Inspect the MCP catalog before choosing what Clueless may call.</p>
                        </div>
                        <Button
                            type="button"
                            variant="outline"
                            :disabled="connectionState === 'connecting' || !connectionSourceReady"
                            data-testid="discover-tools"
                            @click="discoverTools"
                        >
                            <LoaderCircle v-if="connectionState === 'connecting'" class="size-4 animate-spin" />
                            <RefreshCw v-else-if="discoveredTools.length" class="size-4" />
                            <Search v-else class="size-4" />
                            {{ discoveredTools.length ? 'Discover again' : 'Discover tools' }}
                        </Button>
                    </div>

                    <div
                        v-if="connectionState !== 'idle'"
                        class="flex items-start gap-2 rounded-md border px-3 py-2 text-sm"
                        :class="{
                            'border-blue-200 bg-blue-50 text-blue-900 dark:border-blue-900 dark:bg-blue-950/30 dark:text-blue-200':
                                connectionState === 'connecting',
                            'border-green-200 bg-green-50 text-green-900 dark:border-green-900 dark:bg-green-950/30 dark:text-green-200':
                                connectionState === 'connected',
                            'border-red-200 bg-red-50 text-red-900 dark:border-red-900 dark:bg-red-950/30 dark:text-red-200':
                                connectionState === 'error',
                        }"
                        role="status"
                    >
                        <LoaderCircle v-if="connectionState === 'connecting'" class="mt-0.5 size-4 shrink-0 animate-spin" />
                        <CheckCircle2 v-else-if="connectionState === 'connected'" class="mt-0.5 size-4 shrink-0" />
                        <TriangleAlert v-else class="mt-0.5 size-4 shrink-0" />
                        <span>{{ connectionMessage }}</span>
                    </div>
                    <div v-if="discoveryWarnings.length" class="space-y-1 text-xs text-amber-800 dark:text-amber-300">
                        <div v-for="warning in discoveryWarnings" :key="warning" class="flex gap-2">
                            <TriangleAlert class="mt-0.5 size-3.5 shrink-0" />
                            <span>{{ warning }}</span>
                        </div>
                    </div>

                    <div v-if="discoveredTools.length" class="overflow-hidden rounded-md border border-gray-200 dark:border-gray-800">
                        <div
                            class="flex flex-wrap items-center justify-between gap-2 border-b border-gray-200 bg-gray-50 px-3 py-2 dark:border-gray-800 dark:bg-gray-900"
                        >
                            <span class="text-xs font-medium text-gray-700 dark:text-gray-300">
                                {{ selectedToolCount }} of {{ discoveredTools.length }} selected
                            </span>
                            <div class="flex gap-3 text-xs">
                                <button
                                    type="button"
                                    class="font-medium text-gray-700 hover:text-black dark:text-gray-300 dark:hover:text-white"
                                    @click="selectReadOnlyTools"
                                >
                                    Select read-only
                                </button>
                                <button
                                    type="button"
                                    class="font-medium text-gray-700 hover:text-black dark:text-gray-300 dark:hover:text-white"
                                    @click="selectAllTools"
                                >
                                    Select all
                                </button>
                                <button
                                    type="button"
                                    class="font-medium text-gray-700 hover:text-black dark:text-gray-300 dark:hover:text-white"
                                    @click="selectedToolNames = []"
                                >
                                    Clear
                                </button>
                            </div>
                        </div>
                        <label
                            v-for="tool in discoveredTools"
                            :key="tool.name"
                            class="grid cursor-pointer grid-cols-[1.25rem_minmax(0,1fr)_auto] items-start gap-3 border-b border-gray-100 px-3 py-3 last:border-0 hover:bg-gray-50 dark:border-gray-900 dark:hover:bg-gray-900/70"
                        >
                            <input
                                type="checkbox"
                                class="mt-0.5 size-4 rounded border-gray-300"
                                :checked="selectedToolNames.includes(tool.name)"
                                @change="toggleTool(tool.name)"
                            />
                            <span class="min-w-0">
                                <span class="block font-mono text-xs font-semibold break-all text-gray-950 dark:text-white">{{ tool.name }}</span>
                                <span v-if="tool.description" class="mt-1 block text-xs leading-5 text-gray-500">{{ tool.description }}</span>
                            </span>
                            <span
                                class="rounded px-2 py-0.5 text-[11px] font-medium"
                                :class="{
                                    'bg-green-100 text-green-800 dark:bg-green-950 dark:text-green-300': tool.access === 'read',
                                    'bg-red-100 text-red-800 dark:bg-red-950 dark:text-red-300': tool.access === 'write',
                                    'bg-amber-100 text-amber-800 dark:bg-amber-950 dark:text-amber-300': tool.access === 'unknown',
                                }"
                            >
                                {{ accessLabel(tool) }}
                            </span>
                        </label>
                    </div>

                    <div v-if="hasRiskySelection" class="flex gap-2 text-xs text-amber-800 dark:text-amber-300">
                        <TriangleAlert class="size-4 shrink-0" />
                        Unknown or write-capable tools always require approval.
                    </div>
                </div>

                <div class="border-y border-gray-200 bg-gray-50/70 px-5 py-5 dark:border-gray-800 dark:bg-gray-900/40">
                    <div class="mb-4 flex items-center gap-2">
                        <ShieldCheck class="size-4 text-gray-500" />
                        <h3 class="text-sm font-semibold text-gray-950 dark:text-white">Policy</h3>
                    </div>
                    <div class="grid gap-4 md:grid-cols-2">
                        <label class="space-y-1.5 text-sm">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Trust</span>
                            <div class="relative">
                                <select v-model="form.trust_status" :class="[fieldClass, 'appearance-none pr-9']">
                                    <option value="unverified">Unverified external source</option>
                                    <option value="trusted" :disabled="!hasAttestedCapabilities">Trusted organization source</option>
                                    <option value="blocked">Blocked</option>
                                </select>
                                <ChevronDown class="pointer-events-none absolute top-1/2 right-3 size-4 -translate-y-1/2 text-gray-400" />
                            </div>
                            <span v-if="!hasAttestedCapabilities" class="text-xs text-gray-500"
                                >Successful discovery is required before trust can be granted.</span
                            >
                        </label>
                        <label class="space-y-1.5 text-sm">
                            <span class="font-medium text-gray-800 dark:text-gray-200">Approval</span>
                            <div class="relative">
                                <select v-model="form.require_approval" :class="[fieldClass, 'appearance-none pr-9']">
                                    <option value="always">Always require approval</option>
                                    <option value="selective" :disabled="!canUseApprovalFreeReads">Skip approval for attested read-only tools</option>
                                    <option value="never" :disabled="!canUseApprovalFreeReads || !effectiveReadOnly">
                                        No approval for attested read-only tools
                                    </option>
                                </select>
                                <ChevronDown class="pointer-events-none absolute top-1/2 right-3 size-4 -translate-y-1/2 text-gray-400" />
                            </div>
                        </label>
                    </div>
                    <div class="mt-4 flex flex-wrap gap-x-6 gap-y-3 text-sm">
                        <label class="flex items-center gap-2">
                            <input
                                v-model="form.is_enabled"
                                type="checkbox"
                                class="size-4 rounded border-gray-300"
                                :disabled="form.trust_status === 'blocked'"
                            />
                            Enabled
                        </label>
                        <label class="flex items-center gap-2">
                            <input v-model="form.defer_loading" type="checkbox" class="size-4 rounded border-gray-300" />
                            Load tools only when needed
                        </label>
                        <span class="flex items-center gap-2 text-gray-500">
                            <ShieldCheck class="size-4" />
                            {{ effectiveReadOnly ? 'Selected tools are explicitly read-only' : 'Approval enforced' }}
                        </span>
                    </div>
                </div>

                <div class="flex flex-wrap items-center justify-between gap-3 px-5 py-4">
                    <div>
                        <InputError :message="errors.form?.[0]" />
                        <p v-if="!isEditing && connectionState !== 'connected'" class="text-xs text-gray-500">
                            Discover and select tools before saving.
                        </p>
                        <p v-else-if="selectedToolCount === 0" class="text-xs text-amber-700 dark:text-amber-300">Select at least one tool.</p>
                    </div>
                    <Button type="submit" :disabled="!canSave" data-testid="save-adapter">
                        <LoaderCircle v-if="saving" class="size-4 animate-spin" />
                        <Check v-else class="size-4" />
                        {{ isEditing ? 'Update adapter' : 'Save adapter' }}
                    </Button>
                </div>
            </form>

            <section class="space-y-3">
                <div class="flex items-center justify-between">
                    <h2 class="text-sm font-semibold text-gray-950 dark:text-white">Connected adapters</h2>
                    <span class="text-xs text-gray-500">{{ tools.length }}</span>
                </div>
                <div
                    v-if="tools.length === 0"
                    class="rounded-lg border border-dashed border-gray-300 px-4 py-8 text-center text-sm text-gray-500 dark:border-gray-700"
                >
                    No MCP adapters configured.
                </div>
                <article
                    v-for="tool in tools"
                    :key="tool.id"
                    class="rounded-lg border border-gray-200 bg-white p-4 dark:border-gray-800 dark:bg-gray-950"
                >
                    <div class="flex flex-wrap items-start justify-between gap-3">
                        <div class="min-w-0">
                            <div class="flex flex-wrap items-center gap-2">
                                <h3 class="font-medium text-gray-950 dark:text-white">{{ tool.name }}</h3>
                                <span
                                    class="rounded px-1.5 py-0.5 text-[11px] font-medium"
                                    :class="
                                        tool.is_enabled
                                            ? 'bg-green-100 text-green-800 dark:bg-green-950 dark:text-green-300'
                                            : 'bg-gray-100 text-gray-600 dark:bg-gray-900 dark:text-gray-400'
                                    "
                                >
                                    {{ tool.is_enabled ? 'Enabled' : 'Disabled' }}
                                </span>
                            </div>
                            <div class="mt-1 text-xs break-all text-gray-500">
                                {{ tool.server_label }}
                                <span v-if="tool.server_url"> · {{ tool.server_url }}</span>
                                <span v-if="tool.connector_id"> · {{ tool.connector_id }}</span>
                            </div>
                            <div class="mt-2 flex flex-wrap gap-3 text-xs text-gray-500">
                                <span>{{ tool.allowed_tools?.length ?? 0 }} allowed tools</span>
                                <span>{{ tool.is_read_only ? 'Read-only' : 'Write capable' }}</span>
                                <span class="capitalize">{{ tool.trust_status ?? 'unverified' }}</span>
                                <span>
                                    {{
                                        tool.require_approval === 'always'
                                            ? 'Approval required'
                                            : tool.require_approval === 'selective'
                                              ? 'Approval-free verified reads'
                                              : 'Approval-free reads'
                                    }}
                                </span>
                                <span v-if="tool.has_authorization"><KeyRound class="mr-1 inline size-3" />Token stored</span>
                                <span v-if="tool.has_headers"><ShieldCheck class="mr-1 inline size-3" />Headers stored</span>
                                <span
                                    v-if="tool.oauth_token_expires_at"
                                    :class="isExpired(tool.oauth_token_expires_at) ? 'text-red-600 dark:text-red-400' : ''"
                                >
                                    {{ isExpired(tool.oauth_token_expires_at) ? 'Token expired' : 'Token expires' }}
                                    {{ formatDateTime(tool.oauth_token_expires_at) }}
                                </span>
                            </div>
                            <div
                                v-if="testResults[tool.id]"
                                class="mt-3 text-xs"
                                :class="testResults[tool.id].success ? 'text-green-700 dark:text-green-400' : 'text-red-700 dark:text-red-400'"
                            >
                                {{ testResults[tool.id].message }}
                                <span v-if="testResults[tool.id].tools?.length">
                                    · {{ testResults[tool.id].tools?.map((item) => item.name).join(', ') }}
                                </span>
                            </div>
                        </div>
                        <div class="flex gap-2">
                            <Button variant="outline" size="sm" :disabled="testingId === tool.id" @click="testTool(tool)">
                                <LoaderCircle v-if="testingId === tool.id" class="size-4 animate-spin" />
                                <RefreshCw v-else class="size-4" />
                                {{ testingId === tool.id ? 'Testing' : 'Test' }}
                            </Button>
                            <Button variant="outline" size="sm" @click="editTool(tool)">Edit</Button>
                            <Button variant="destructive" size="icon" title="Delete adapter" @click="deleteTool(tool)">
                                <Trash2 class="size-4" />
                            </Button>
                        </div>
                    </div>
                </article>
            </section>
        </div>
    </SettingsLayout>
</template>

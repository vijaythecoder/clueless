<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { ref, watch } from 'vue';

interface ConversationDetails {
    title: string | null;
    notes: string | null;
    ended_at: string | null;
    imported: boolean;
    legacy_metadata: { ai_summary?: string | null; customer_name?: string | null; customer_company?: string | null; template_used?: string | null } | null;
    insights: { id: number; kind: string; data: unknown; captured_at: string }[];
}

interface ImportResult {
    sources: number;
    conversations: number;
    turns: number;
    insights: number;
    templates: number;
    variables: number;
}

const props = defineProps<{ conversationId: number | null; recording: boolean }>();
const emit = defineEmits<{ changed: []; deleted: [id: number]; templatesImported: [] }>();
const details = ref<ConversationDetails | null>(null);
const title = ref('');
const notes = ref('');
const error = ref('');
const status = ref('');
const action = ref<'saving' | 'deleting' | 'importing' | null>(null);
const loading = ref(false);
const confirmDelete = ref(false);

watch(() => props.conversationId, async id => {
    details.value = null;
    title.value = '';
    notes.value = '';
    error.value = '';
    confirmDelete.value = false;
    if (id === null) {
        loading.value = false;
        return;
    }
    loading.value = true;
    try {
        const result = await invoke<ConversationDetails>('conversation_details', { conversationId: id });
        if (id !== props.conversationId) return;
        details.value = result;
        title.value = result.title ?? '';
        notes.value = result.notes ?? '';
    } catch (cause) {
        if (id === props.conversationId) error.value = String(cause);
    } finally {
        if (id === props.conversationId) loading.value = false;
    }
}, { immediate: true });

async function save() {
    const id = props.conversationId;
    if (id === null || action.value || loading.value || details.value === null) return;
    action.value = 'saving';
    error.value = '';
    status.value = '';
    try {
        await invoke('update_conversation', { conversationId: id, title: title.value, notes: notes.value });
        status.value = 'Conversation details saved.';
        emit('changed');
    } catch (cause) {
        error.value = String(cause);
    } finally {
        action.value = null;
    }
}

async function remove() {
    const id = props.conversationId;
    if (id === null || action.value || props.recording || !confirmDelete.value) return;
    action.value = 'deleting';
    error.value = '';
    status.value = '';
    try {
        await invoke('delete_conversation', { conversationId: id });
        confirmDelete.value = false;
        status.value = 'Conversation deleted.';
        emit('deleted', id);
    } catch (cause) {
        error.value = String(cause);
    } finally {
        action.value = null;
    }
}

async function importHistory() {
    if (action.value || props.recording) return;
    action.value = 'importing';
    error.value = '';
    status.value = '';
    try {
        const result = await invoke<ImportResult>('import_legacy_history');
        if (!result.sources) status.value = 'No previous Clueless data was found.';
        else if (!result.conversations && !result.turns && !result.insights && !result.templates && !result.variables) {
            status.value = 'No new conversations, templates, or variables to import.';
        } else {
            status.value = `Imported ${result.conversations} conversations, ${result.turns} turns, ${result.insights} insights, ${result.templates} templates, and ${result.variables} variables.`;
            if (result.conversations || result.turns || result.insights) emit('changed');
            if (result.templates) emit('templatesImported');
        }
    } catch (cause) {
        error.value = String(cause);
    } finally {
        action.value = null;
    }
}

function insightText(data: unknown): string {
    const content = data && typeof data === 'object' && 'content' in data ? data.content : data;
    if (typeof content === 'string') return content;
    if (content && typeof content === 'object') {
        const record = content as Record<string, unknown>;
        const prose = ['title', 'topic', 'description', 'text', 'action', 'insight', 'summary']
            .map(key => record[key])
            .filter((value): value is string => typeof value === 'string' && value.trim().length > 0);
        if (prose.length) return [...new Set(prose)].join(' · ');
    }
    return JSON.stringify(content, null, 2) ?? '';
}
</script>

<template>
    <details class="conversation-details" :open="conversationId === null || undefined">
        <summary>{{ conversationId === null ? 'Import previous Clueless data' : 'Conversation details' }}</summary>
        <div class="details-content">
            <p v-if="loading" role="status">Loading…</p>
            <template v-if="details">
                <form class="conversation-form" @submit.prevent="save">
                    <label>Title<input v-model="title" maxlength="255" /></label>
                    <label>Notes<textarea v-model="notes" rows="3" maxlength="65536" /></label>
                    <div class="details-buttons">
                        <button class="action secondary" :disabled="action !== null">Save details</button>
                        <button v-if="!confirmDelete" type="button" class="action danger" :disabled="recording || action !== null" @click="confirmDelete = true">Delete conversation</button>
                    </div>
                </form>
                <div v-if="confirmDelete" class="confirm-delete">
                    <p>Delete this conversation and its saved transcript and insights?</p>
                    <button type="button" class="action danger" :disabled="recording || action !== null" @click="remove">Delete</button>
                    <button type="button" class="action secondary" :disabled="action !== null" @click="confirmDelete = false">Cancel</button>
                </div>
                <p v-if="details.legacy_metadata?.ai_summary" class="legacy-summary">{{ details.legacy_metadata.ai_summary }}</p>
                <dl v-if="details.legacy_metadata?.customer_name || details.legacy_metadata?.customer_company || details.legacy_metadata?.template_used" class="legacy-metadata">
                    <template v-if="details.legacy_metadata.customer_name"><dt>Customer</dt><dd>{{ details.legacy_metadata.customer_name }}</dd></template>
                    <template v-if="details.legacy_metadata.customer_company"><dt>Company</dt><dd>{{ details.legacy_metadata.customer_company }}</dd></template>
                    <template v-if="details.legacy_metadata.template_used"><dt>Template</dt><dd>{{ details.legacy_metadata.template_used }}</dd></template>
                </dl>
                <div v-if="details.insights.length" class="history-insights">
                    <h3>Saved insights</h3>
                    <article v-for="insight in details.insights" :key="insight.id">
                        <strong>{{ insight.kind.replaceAll('_', ' ') }}</strong>
                        <p>{{ insightText(insight.data) }}</p>
                    </article>
                </div>
            </template>
            <button type="button" class="action secondary import" :disabled="recording || action !== null" @click="importHistory">{{ action === 'importing' ? 'Importing…' : 'Import previous Clueless data' }}</button>
            <p v-if="error" class="details-error" role="alert">{{ error }}</p>
            <p v-if="status" role="status">{{ status }}</p>
        </div>
    </details>
</template>

<style scoped>
.conversation-details { padding: 0 11px; margin-bottom: 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); }
.conversation-details summary { padding-block: 9px; color: var(--muted); cursor: pointer; font-weight: 600; }
.details-content { padding-bottom: 10px; max-height: 35vh; overflow: auto; }
.conversation-form, label { display: grid; gap: 7px; }
label, .legacy-metadata { color: var(--muted); }
input, textarea { width: 100%; padding: 6px 8px; border: 1px solid var(--border); border-radius: 5px; background: var(--sidebar); color: inherit; font: inherit; }
.details-buttons, .confirm-delete { display: flex; flex-wrap: wrap; gap: 8px; }
.confirm-delete p { width: 100%; margin: 8px 0 0; }
.import { margin-top: 10px; }
.details-error { color: var(--recording); }
.legacy-metadata { display: grid; grid-template-columns: max-content 1fr; gap: 4px 8px; }
.legacy-metadata dd { margin: 0; }
.legacy-summary, .history-insights p { white-space: pre-wrap; overflow-wrap: anywhere; }
.history-insights article { border-top: 1px solid var(--border); padding-top: 8px; }
.history-insights strong { text-transform: capitalize; }
</style>

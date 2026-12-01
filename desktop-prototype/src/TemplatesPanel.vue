<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { onMounted, ref } from 'vue';

import ManagedJsonTransfer from './ManagedJsonTransfer.vue';
import './managed-data.css';

interface Template {
    id?: string;
    name: string;
    prompt: string;
    description: string | null;
    category: string | null;
    icon?: string | null;
    talking_points: string[] | null;
    additional_info?: unknown;
    variables: Record<string, unknown> | [] | null;
    shortcut?: string | null;
    is_system: boolean;
    usage_count: number;
}

interface TemplateList {
    templates: Template[];
    saved_id?: string;
}

const emit = defineEmits<{ changed: [] }>();
const templates = ref<Template[]>([]);
const busy = ref(false);
const error = ref('');
const confirming = ref(false);
const draft = ref<Template>();
const talkingPoints = ref('');
const substitutions = ref('');

function edit(template?: Template): void {
    error.value = '';
    confirming.value = false;
    draft.value = template ? { ...template } : {
        name: '', prompt: '', description: '', category: 'general', talking_points: [], variables: null,
        is_system: false, usage_count: 0,
    };
    talkingPoints.value = template?.talking_points?.join('\n') ?? '';
    substitutions.value = template?.variables && !Array.isArray(template.variables)
        ? JSON.stringify(template.variables, null, 2) : '';
}

function receive(result: TemplateList, id?: string): void {
    templates.value = result.templates;
    edit(templates.value.find((template) => template.id === id) ?? templates.value[0]);
}

function imported(result: unknown): void {
    receive(result as TemplateList, draft.value?.id);
    emit('changed');
}

async function perform(request: Record<string, unknown>, preferredId?: string): Promise<void> {
    busy.value = true;
    error.value = '';
    try {
        const result = await invoke<TemplateList>('templates', { request });
        receive(result, result.saved_id ?? preferredId);
        if (request.action !== 'list') emit('changed');
    } catch (cause) {
        error.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        busy.value = false;
    }
}

async function save(): Promise<void> {
    if (!draft.value || busy.value) return;
    let overrides: Template['variables'] = null;
    if (substitutions.value.trim()) {
        try {
            const parsed: unknown = JSON.parse(substitutions.value);
            if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error();
            overrides = parsed as Record<string, unknown>;
        } catch {
            error.value = 'Template variables must be a JSON object, such as {"company_name": "Acme"}.';
            return;
        }
    }
    await perform({ action: 'save', template: {
        ...draft.value,
        name: draft.value.name.trim(),
        category: draft.value.category?.trim() || 'general',
        talking_points: talkingPoints.value.split(/\r?\n/).map((point) => point.trim()).filter(Boolean),
        variables: overrides,
    } }, draft.value.id);
}

onMounted(() => perform({ action: 'list' }));
</script>

<template>
    <main class="managed-data" aria-labelledby="templates-heading">
        <header class="managed-header">
            <h1 id="templates-heading">Templates</h1>
            <ManagedJsonTransfer resource="templates" :disabled="busy" @imported="imported" />
        </header>
        <div class="managed-panel">
            <nav class="managed-picker" aria-label="Templates">
                <button type="button" :disabled="busy" @click="edit()">New template</button>
                <button
                    v-for="template in templates" :key="template.id" type="button" :disabled="busy"
                    :aria-current="template.id === draft?.id ? 'true' : undefined" @click="edit(template)"
                >{{ template.name }}</button>
            </nav>
            <form v-if="draft" class="managed-form" @submit.prevent="save">
                <h2>{{ draft.id ? 'Edit template' : 'New template' }}</h2>
                <label>Name <input v-model="draft.name" required maxlength="255" /></label>
                <label>Category <input v-model="draft.category" maxlength="50" /></label>
                <label>Description <input v-model="draft.description" /></label>
                <label>Coaching prompt <textarea v-model="draft.prompt" class="prompt" required maxlength="50000" /></label>
                <label>Talking points <textarea v-model="talkingPoints" /><span class="managed-field-hint">One per line.</span></label>
                <details>
                    <summary>Template variables</summary>
                    <label>Overrides (JSON) <textarea v-model="substitutions" spellcheck="false" /></label>
                </details>
                <div class="managed-actions">
                    <button type="submit" class="managed-button save" :disabled="busy">Save template</button>
                    <button
                        v-if="draft.id && templates.length > 1 && !confirming" type="button"
                        class="managed-button delete" :disabled="busy" @click="confirming = true"
                    >Delete</button>
                    <template v-if="draft.id && confirming">
                        <button type="button" class="managed-button delete" :disabled="busy" @click="perform({action: 'delete', id: draft.id})">Confirm delete</button>
                        <button type="button" class="managed-button" :disabled="busy" @click="confirming = false">Cancel</button>
                    </template>
                </div>
                <p v-if="error" role="alert" class="managed-error">{{ error }}</p>
            </form>
            <p v-else-if="error" role="alert" class="managed-error">{{ error }}</p>
            <p v-else-if="busy" class="managed-notice" role="status">Loading templates…</p>
        </div>
    </main>
</template>

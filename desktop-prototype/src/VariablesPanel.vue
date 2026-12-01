<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { onMounted, ref } from 'vue';

import ManagedJsonTransfer from './ManagedJsonTransfer.vue';
import './managed-data.css';

interface Variable {
    key: string;
    value: unknown;
    type: 'text' | 'number' | 'boolean' | 'json';
    description: string | null;
    category: string;
    is_system: boolean;
    validation_rules?: unknown;
}

interface VariableList {
    variables: Variable[];
}

interface Preview {
    resolved: string;
    variables_used: string[];
    missing: string[];
}

const variables = ref<Variable[]>([]);
const draft = ref<Variable>();
const selectedKey = ref<string>();
const valueText = ref('');
const previewText = ref('');
const preview = ref<Preview>();
const previewError = ref('');
const confirming = ref(false);
const error = ref('');
const busy = ref(false);

function edit(variable?: Variable): void {
    error.value = '';
    confirming.value = false;
    selectedKey.value = variable?.key;
    draft.value = variable ? { ...variable } : {
        key: '', value: '', type: 'text', description: '', category: 'general', is_system: false,
    };
    valueText.value = typeof draft.value.value === 'string' ? draft.value.value : JSON.stringify(draft.value.value);
}

function receive(result: VariableList, key?: string): void {
    variables.value = result.variables;
    preview.value = undefined;
    edit(variables.value.find((variable) => variable.key === key) ?? variables.value[0]);
}

function imported(result: unknown): void {
    receive(result as VariableList, selectedKey.value);
}

async function perform(request: Record<string, unknown>, key?: string): Promise<void> {
    busy.value = true;
    error.value = '';
    try {
        const result = await invoke<VariableList>('variables', { request });
        receive(result, key);
    } catch (cause) {
        error.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        busy.value = false;
    }
}

async function save(): Promise<void> {
    if (!draft.value || busy.value) return;
    const { type, key } = draft.value;
    const value = valueText.value;
    const trimmed = value.trim();
    if (type === 'number' && (trimmed === '' || !Number.isFinite(Number(trimmed)))) {
        error.value = 'Enter a number.';
        return;
    }
    if (type === 'boolean' && !/^(?:true|false|0|1|yes|no|off|on)$/i.test(trimmed)) {
        error.value = 'Enter true or false.';
        return;
    }
    if (type === 'json') {
        try {
            JSON.parse(value);
        } catch {
            error.value = 'Enter a valid JSON value.';
            return;
        }
    }
    await perform({ action: 'save', variable: { ...draft.value, key: key.trim(), value } }, key.trim());
}

async function previewVariables(): Promise<void> {
    busy.value = true;
    preview.value = undefined;
    previewError.value = '';
    try {
        preview.value = await invoke<Preview>('variables', { request: { action: 'preview', text: previewText.value } });
    } catch (cause) {
        previewError.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        busy.value = false;
    }
}

onMounted(() => perform({ action: 'list' }));
</script>

<template>
    <main class="managed-data" aria-labelledby="variables-heading">
        <header class="managed-header">
            <h1 id="variables-heading">Variables</h1>
            <ManagedJsonTransfer resource="variables" :disabled="busy" @imported="imported" />
        </header>
        <div class="managed-panel">
            <nav class="managed-picker" aria-label="Variables">
                <button type="button" :disabled="busy" @click="edit()">New variable</button>
                <button
                    v-for="variable in variables" :key="variable.key" type="button" :disabled="busy"
                    :aria-current="variable.key === selectedKey ? 'true' : undefined" @click="edit(variable)"
                >{{ variable.key }}</button>
            </nav>
            <form v-if="draft" class="managed-form" @submit.prevent="save">
                <h2>{{ selectedKey ? 'Edit variable' : 'New variable' }}</h2>
                <label>Key <input v-model="draft.key" :readonly="!!selectedKey" required maxlength="255" spellcheck="false" /></label>
                <label>Type
                    <select v-model="draft.type">
                        <option value="text">Text</option>
                        <option value="number">Number</option>
                        <option value="boolean">Boolean</option>
                        <option value="json">JSON</option>
                    </select>
                </label>
                <label>Value <textarea v-model="valueText" spellcheck="false" /></label>
                <label>Category <input v-model="draft.category" required maxlength="255" /></label>
                <label>Description <input v-model="draft.description" /></label>
                <div class="managed-actions">
                    <button type="submit" class="managed-button save" :disabled="busy">Save variable</button>
                    <button
                        v-if="selectedKey && !draft.is_system && !confirming" type="button"
                        class="managed-button delete" :disabled="busy" @click="confirming = true"
                    >Delete</button>
                    <template v-if="selectedKey && confirming">
                        <button type="button" class="managed-button delete" :disabled="busy" @click="perform({action: 'delete', key: selectedKey})">Confirm delete</button>
                        <button type="button" class="managed-button" :disabled="busy" @click="confirming = false">Cancel</button>
                    </template>
                </div>
                <p v-if="error" role="alert" class="managed-error">{{ error }}</p>
            </form>
            <p v-else-if="error" role="alert" class="managed-error">{{ error }}</p>
            <p v-else-if="busy" class="managed-notice" role="status">Loading variables…</p>
        </div>
        <form class="managed-form managed-preview" @submit.prevent="previewVariables">
            <h2>Preview substitutions</h2>
            <label>Text <textarea v-model="previewText" required placeholder="Welcome to {company_name}." @input="preview = undefined" /></label>
            <div class="managed-actions"><button class="managed-button" type="submit" :disabled="busy">Preview</button></div>
            <p v-if="previewError" role="alert" class="managed-error">{{ previewError }}</p>
            <div v-if="preview" class="managed-preview-result" role="status">{{ preview.resolved }}</div>
            <p v-if="preview?.missing.length" class="managed-notice">Missing variables: {{ preview.missing.join(', ') }}</p>
        </form>
    </main>
</template>

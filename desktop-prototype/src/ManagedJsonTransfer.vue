<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { ref } from 'vue';

const props = defineProps<{ resource: 'templates' | 'variables'; disabled?: boolean }>();
const emit = defineEmits<{ imported: [result: unknown] }>();
const filePicker = ref<HTMLInputElement>();
const busy = ref(false);
const error = ref('');
const notice = ref('');

async function importJson(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    busy.value = true;
    error.value = '';
    notice.value = '';
    try {
        if (file.size > 2 * 1024 * 1024) throw new Error('Choose a JSON file smaller than 2 MB.');
        const document: unknown = JSON.parse(await file.text());
        const request = { action: 'import', document };
        if (new TextEncoder().encode(JSON.stringify(request)).length > 256 * 1024) {
            throw new Error('This file contains more than 256 KB of import data.');
        }
        const result = await invoke(props.resource, { request });
        emit('imported', result);
        notice.value = 'Import complete.';
    } catch (cause) {
        error.value = cause instanceof SyntaxError
            ? 'The selected file contains invalid JSON.'
            : cause instanceof Error ? cause.message : String(cause);
    } finally {
        busy.value = false;
    }
}

async function exportJson(): Promise<void> {
    busy.value = true;
    error.value = '';
    notice.value = '';
    try {
        const { filename } = await invoke<{ filename: string }>(props.resource, { request: { action: 'export' } });
        notice.value = `Saved ${filename} in Downloads.`;
    } catch (cause) {
        error.value = cause instanceof Error ? cause.message : String(cause);
    } finally {
        busy.value = false;
    }
}
</script>

<template>
    <div class="managed-transfer">
        <div class="managed-actions">
            <input ref="filePicker" hidden type="file" accept="application/json,.json" @change="importJson" />
            <button type="button" class="managed-button" :disabled="disabled || busy" @click="filePicker?.click()">Import JSON</button>
            <button type="button" class="managed-button" :disabled="disabled || busy" @click="exportJson">Export JSON</button>
        </div>
        <p v-if="error" role="alert" class="managed-error">{{ error }}</p>
        <p v-else-if="notice" role="status" class="managed-notice">{{ notice }}</p>
    </div>
</template>

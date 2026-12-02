<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { onMounted, onUnmounted, ref } from 'vue';

import { message } from '../util';

const props = defineProps<{ conversationId: number }>();
const emit = defineEmits<{ close: [] }>();

const subject = ref('');
const body = ref('');
const loading = ref(true);
const error = ref('');
const copied = ref(false);

async function draft() {
    loading.value = true;
    error.value = '';
    try {
        const result = await invoke<{ subject: string; body: string }>('draft_followup', {
            conversationId: props.conversationId,
        });
        subject.value = result.subject;
        body.value = result.body;
    } catch (cause) {
        error.value = message(cause);
    } finally {
        loading.value = false;
    }
}

async function copy() {
    try {
        await navigator.clipboard.writeText(`Subject: ${subject.value}\n\n${body.value}`);
        copied.value = true;
        setTimeout(() => (copied.value = false), 1600);
    } catch (cause) {
        error.value = message(cause);
    }
}

function onKey(event: KeyboardEvent) {
    if (event.key === 'Escape') emit('close');
}

onMounted(() => {
    void draft();
    window.addEventListener('keydown', onKey);
});
onUnmounted(() => window.removeEventListener('keydown', onKey));
</script>

<template>
    <aside class="drawer" aria-label="Follow-up email">
        <div class="drawer-head">
            <span>Follow-up email</span>
            <button type="button" class="text sm flush-right" @click="emit('close')">Close</button>
        </div>
        <p v-if="loading" class="muted">Drafting from the call…</p>
        <template v-else>
            <div>
                <label for="subject" class="label">Subject</label>
                <input id="subject" v-model="subject" class="input" />
            </div>
            <div class="grow">
                <label for="body" class="label">Message</label>
                <textarea id="body" v-model="body" class="area body"></textarea>
            </div>
            <div class="actions">
                <button type="button" class="primary" :disabled="!body" @click="copy">
                    {{ copied ? 'Copied' : 'Copy email' }}
                </button>
                <button type="button" class="text" @click="draft">Draft again</button>
            </div>
        </template>
        <p v-if="error" class="err">{{ error }}</p>
    </aside>
</template>

<style scoped>
.grow {
    flex: 1;
    display: flex;
    flex-direction: column;
}
.body {
    flex: 1;
    min-height: 260px;
}
.actions {
    display: flex;
    gap: 6px;
}
</style>

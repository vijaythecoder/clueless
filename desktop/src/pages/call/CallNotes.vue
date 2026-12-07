<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { onUnmounted, ref } from 'vue';

import type { Conversation } from '../../types';
import { debounce, message } from '../../util';

const props = defineProps<{ call: Conversation }>();
const notes = defineModel<string>('notes', { required: true });
const emit = defineEmits<{ renamed: [title: string]; 'follow-up': [] }>();

const title = ref(props.call.title ?? '');
const state = ref<'idle' | 'saving' | 'saved'>('idle');
const error = ref('');
let dirty = false;

async function persist() {
    dirty = false;
    state.value = 'saving';
    error.value = '';
    try {
        await invoke('update_conversation', {
            conversationId: props.call.id,
            title: title.value.trim(),
            notes: notes.value,
        });
        state.value = 'saved';
        emit('renamed', title.value.trim());
    } catch (cause) {
        error.value = message(cause);
        state.value = 'idle';
    }
}

const save = debounce(persist, 600);

function changed() {
    dirty = true;
    state.value = 'idle';
    save();
}

onUnmounted(() => {
    if (dirty) save.flush();
});
</script>

<template>
    <div class="notes">
        <section aria-label="Title">
            <label for="call-title" class="label">Call title</label>
            <input id="call-title" v-model="title" class="input" placeholder="Untitled call" @input="changed" />
        </section>
        <section aria-label="Your notes">
            <label for="notes" class="h2 block">Your notes</label>
            <textarea
                id="notes"
                v-model="notes"
                class="sheet"
                placeholder="Write anything you want to remember…"
                @input="changed"
            ></textarea>
            <div class="status">
                <span>{{ state === 'saving' ? 'Saving…' : state === 'saved' ? 'Saved just now · stays on this Mac' : 'Stays on this Mac' }}</span>
                <button type="button" class="text sm flush-right" @click="emit('follow-up')">Use in follow-up email</button>
            </div>
            <p v-if="error" class="err">{{ error }}</p>
        </section>
    </div>
</template>

<style scoped>
.notes {
    margin-top: 32px;
    max-width: 760px;
    display: flex;
    flex-direction: column;
    gap: 40px;
}
.notes .input {
    max-width: 520px;
}
.block {
    display: block;
}
.sheet {
    width: 100%;
    min-height: 380px;
    resize: vertical;
    padding: 20px 22px;
    border-radius: 8px;
    border: 1px solid var(--line2);
    background: var(--sheet);
    color: var(--t1);
    font-family: inherit;
    font-size: 16px;
    line-height: 1.7;
}
.status {
    margin-top: 10px;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    font-size: 13px;
    color: var(--t3);
}
</style>

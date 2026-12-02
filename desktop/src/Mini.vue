<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, onMounted, onUnmounted, ref } from 'vue';

import type { ActiveCall } from './types';
import { useLive } from './useLive';
import { clock, message, parseTime, quoted, split } from './util';

const call = ref<ActiveCall | null>(null);
const id = computed(() => call.value?.conversation_id ?? null);
const { state, people, speaking, line2, act, acting, error } = useLive(id);

const now = ref(Date.now());
const loaded = ref(false);
const closeError = ref('');
const unlisteners: UnlistenFn[] = [];
let timer: ReturnType<typeof setInterval> | undefined;

const elapsed = computed(() => {
    const start = parseTime(call.value?.started_at);
    return start === null ? '' : clock(now.value - start);
});
const person = computed(() => speaking.value ?? people.value[0] ?? '');
const suggestion = computed(() => {
    const current = state.value?.now;
    if (!current) return null;
    return { ...split(quoted(current.say), current.key), why: current.why };
});

async function refresh() {
    try {
        call.value = await invoke<ActiveCall | null>('active_call');
    } catch {
        call.value = null;
    } finally {
        loaded.value = true;
    }
}

async function expand() {
    closeError.value = '';
    try {
        await invoke('toggle_mini');
    } catch (cause) {
        closeError.value = message(cause);
    }
}

function onKey(event: KeyboardEvent) {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const target = event.target as HTMLElement | null;
    if (event.key === ' ' && target?.tagName !== 'BUTTON') {
        event.preventDefault();
        void act('said');
    } else if (event.key === 'ArrowRight') {
        event.preventDefault();
        void act('skip');
    }
}

onMounted(async () => {
    document.documentElement.classList.add('mini-window');
    timer = setInterval(() => (now.value = Date.now()), 1000);
    window.addEventListener('keydown', onKey);
    unlisteners.push(
        await listen<{ conversation_id: number }>('desktop-call-ended', ({ payload }) => {
            if (payload.conversation_id === call.value?.conversation_id) call.value = null;
        }),
        await listen<{ conversation_id: number }>('desktop-live', ({ payload }) => {
            if (call.value?.conversation_id !== payload.conversation_id) void refresh();
        }),
    );
    await refresh();
});

onUnmounted(() => {
    clearInterval(timer);
    window.removeEventListener('keydown', onKey);
    unlisteners.forEach((stop) => stop());
});
</script>

<template>
    <aside class="mini" aria-label="Clueless mini window">
        <div class="top" data-tauri-drag-region>
            <span v-if="call" class="live-dot" aria-hidden="true" data-tauri-drag-region></span>
            <span class="muted" data-tauri-drag-region>{{ call ? elapsed : 'No call' }}</span>
            <span v-if="person" class="name" data-tauri-drag-region>{{ person }}</span>
            <button type="button" class="text sm expand" @click="expand">Expand</button>
        </div>

        <div class="body">
            <template v-if="!loaded"></template>
            <template v-else-if="!call">
                <div class="why">Clueless</div>
                <p class="say waiting">No call in progress.</p>
            </template>
            <template v-else-if="suggestion">
                <div class="why">{{ suggestion.why }}</div>
                <p :key="state?.now?.id" class="say fade">
                    {{ suggestion.before }}<span v-if="suggestion.key" class="key">{{ suggestion.key }}</span>{{ suggestion.after }}
                </p>
                <div class="buttons">
                    <button type="button" class="primary grow" :disabled="acting" @click="act('said')">Said it</button>
                    <button type="button" class="text" :disabled="acting" @click="act('skip')">Skip</button>
                </div>
            </template>
            <template v-else>
                <div class="why">Listening</div>
                <p class="say waiting">Suggestions appear here as the conversation gets going.</p>
            </template>
            <p v-if="error || closeError" class="err">{{ error || closeError }}</p>
        </div>

        <p v-if="call && line2" class="latest">{{ line2.label }}{{ line2.text }}</p>
    </aside>
</template>

<style>
html.mini-window,
html.mini-window body {
    background: var(--paper);
    overflow: hidden;
}
</style>

<style scoped>
.mini {
    min-height: 100vh;
    display: flex;
    flex-direction: column;
    background: var(--paper);
    color: var(--t1);
}
.top {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 28px 10px 12px 18px;
    border-bottom: 1px solid var(--line);
    font-size: 13px;
    user-select: none;
    -webkit-user-select: none;
}
.name {
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.expand {
    margin-left: auto;
}
.body {
    flex: 1;
    padding: 20px 18px 18px;
}
.why {
    font-size: 12px;
    color: var(--t2);
}
.say {
    margin-top: 8px;
    font-size: 19px;
    line-height: 1.45;
    letter-spacing: -0.01em;
}
.say .key {
    text-underline-offset: 5px;
}
.say.waiting {
    color: var(--t3);
    font-size: 16px;
}
.buttons {
    margin-top: 18px;
    display: flex;
    gap: 4px;
}
.grow {
    flex: 1;
}
.latest {
    padding: 14px 18px 16px;
    border-top: 1px solid var(--line);
    font-size: 13px;
    line-height: 1.5;
    color: var(--t2);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
}
.err {
    margin-top: 12px;
}
</style>

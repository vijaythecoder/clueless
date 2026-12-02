<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, ref } from 'vue';

import type { Conversation, Route } from '../types';
import { callTitle, day, duration, message } from '../util';

const emit = defineEmits<{ open: [route: Route] }>();

const calls = ref<Conversation[]>([]);
const query = ref('');
const loading = ref(true);
const error = ref('');

const shown = computed(() => {
    const needle = query.value.trim().toLowerCase();
    if (!needle) return calls.value;
    return calls.value.filter((call) =>
        [call.title ?? '', call.who ?? ''].some((value) => value.toLowerCase().includes(needle)),
    );
});

function meta(call: Conversation) {
    const parts = [day(call.created_at), duration(call)];
    if (call.is_teams) parts.push('Joined by link');
    if (call.status === 'interrupted') parts.push('interrupted');
    return parts.filter(Boolean).join(' · ');
}

onMounted(async () => {
    try {
        calls.value = await invoke<Conversation[]>('list_conversations');
    } catch (cause) {
        error.value = message(cause);
    } finally {
        loading.value = false;
    }
});
</script>

<template>
    <main class="calls">
        <div class="head">
            <h1 class="h1">Calls</h1>
            <input v-model="query" class="input search" type="search" placeholder="Search calls" aria-label="Search calls" />
        </div>
        <p v-if="error" class="err">{{ error }}</p>
        <section aria-label="All calls">
            <button
                v-for="call in shown"
                :key="call.id"
                type="button"
                class="row"
                @click="emit('open', { name: 'call', id: call.id })"
            >
                <span>
                    <span class="title">{{ callTitle(call) }}</span>
                    <span v-if="call.who" class="who">{{ call.who }}</span>
                </span>
                <span class="meta">{{ meta(call) }}</span>
            </button>
            <div class="endline"></div>
            <p v-if="!loading && !shown.length" class="empty">
                {{ query ? 'No calls match.' : 'No calls yet. Start one from Home.' }}
            </p>
        </section>
    </main>
</template>

<style scoped>
.calls {
    max-width: 760px;
    margin: 0 auto;
    padding: 56px 32px 96px;
    display: flex;
    flex-direction: column;
    gap: 32px;
}
.head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
}
.search {
    flex: 0 1 280px;
}
.empty {
    padding: 16px 0;
    font-size: 14px;
    color: var(--t3);
}
@media (max-width: 760px) {
    .calls {
        padding: 40px 20px 72px;
    }
}
</style>

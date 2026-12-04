<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { onMounted, onUnmounted, ref } from 'vue';

import CallDetail from './pages/CallDetail.vue';
import Calls from './pages/Calls.vue';
import Home from './pages/Home.vue';
import LiveCall from './pages/LiveCall.vue';
import Playbooks from './pages/Playbooks.vue';
import Settings from './pages/Settings.vue';
import type { ActiveCall, Conversation, Review, Route } from './types';
import { reviewing } from './util';

const route = ref<Route>({ name: 'home' });
const active = ref<ActiveCall | null>(null);
const showLive = ref(false);
const update = ref<string | null>(null);
const updateError = ref('');
const unlisteners: UnlistenFn[] = [];

function go(next: Route) {
    route.value = next;
    showLive.value = false;
    window.scrollTo(0, 0);
}

function started(call: Conversation) {
    active.value = { conversation_id: call.id, playbook_id: call.playbook_id, started_at: call.created_at };
    showLive.value = true;
}

function ended(conversationId: number) {
    if (active.value?.conversation_id !== conversationId) return;
    active.value = null;
    showLive.value = false;
    reviewing.add(conversationId);
    route.value = { name: 'call', id: conversationId, tab: 'summary' };
}

const nav: { name: 'home' | 'calls' | 'playbooks' | 'settings'; label: string }[] = [
    { name: 'home', label: 'Home' },
    { name: 'calls', label: 'Calls' },
    { name: 'playbooks', label: 'Playbooks' },
    { name: 'settings', label: 'Settings' },
];

async function restartToUpdate() {
    updateError.value = '';
    try {
        await invoke('restart_to_update');
    } catch (cause) {
        updateError.value = String(cause);
    }
}

function navOn(name: string) {
    return route.value.name === name || (name === 'calls' && route.value.name === 'call');
}

onMounted(async () => {
    unlisteners.push(
        await listen<{ conversation_id: number }>('desktop-call-ended', ({ payload }) => ended(payload.conversation_id)),
        await listen<{ conversation_id: number; review: Review | null }>('desktop-review', ({ payload }) => {
            reviewing.delete(payload.conversation_id);
        }),
        await listen<string>('desktop-update-ready', ({ payload }) => (update.value = payload)),
    );
    update.value = await invoke<string | null>('update_ready').catch(() => null);
    try {
        const call = await invoke<ActiveCall | null>('active_call');
        if (call) {
            active.value = call;
            showLive.value = true;
        }
    } catch {
        // No call in progress.
    }
});

onUnmounted(() => unlisteners.forEach((stop) => stop()));
</script>

<template>
    <LiveCall
        v-if="active && showLive"
        :key="active.conversation_id"
        :call="active"
        @home="showLive = false"
        @ended="ended"
    />
    <template v-else>
        <header class="topbar" data-tauri-drag-region>
            <button type="button" class="wordmark" @click="go({ name: 'home' })">Clueless</button>
            <button v-if="active" type="button" class="text sm back-live" @click="showLive = true">
                <span class="live-dot" aria-hidden="true"></span>Back to the call
            </button>
            <button
                v-if="update"
                type="button"
                class="text sm update"
                :title="updateError || `Clueless ${update} is installed. Restart to start using it.`"
                @click="restartToUpdate"
            >
                Restart to update
            </button>
            <nav class="mainnav" aria-label="Main" data-tauri-drag-region>
                <button
                    v-for="item in nav"
                    :key="item.name"
                    type="button"
                    :class="['tab', { on: navOn(item.name) }]"
                    :aria-current="navOn(item.name) ? 'page' : undefined"
                    @click="go({ name: item.name })"
                >
                    {{ item.label }}
                </button>
            </nav>
        </header>

        <Home
            v-if="route.name === 'home'"
            :active="active"
            @started="started"
            @resume="showLive = true"
            @open="go"
        />
        <Calls v-else-if="route.name === 'calls'" @open="go" />
        <CallDetail
            v-else-if="route.name === 'call'"
            :key="route.id"
            :id="route.id"
            :tab="route.tab ?? 'summary'"
            :turn-id="route.turnId ?? null"
            @open="go"
        />
        <Playbooks v-else-if="route.name === 'playbooks'" />
        <Settings v-else-if="route.name === 'settings'" :section="route.section ?? 'general'" />
    </template>
</template>

<style scoped>
.back-live {
    color: var(--t1);
}
.update {
    margin-left: auto;
    color: var(--accent);
}
.update + .mainnav {
    margin-left: 0;
}
</style>

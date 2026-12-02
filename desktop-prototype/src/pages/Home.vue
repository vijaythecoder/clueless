<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';

import TodoList from '../components/TodoList.vue';
import type { ActiveCall, Conversation, Playbook, Route, Todo } from '../types';
import { callTitle, day, duration, message } from '../util';

const props = defineProps<{ active: ActiveCall | null }>();
const emit = defineEmits<{ started: [call: Conversation]; resume: []; open: [route: Route] }>();

const teamsHosts = new Set(['teams.microsoft.com', 'teams.live.com', 'teams.microsoft.us', 'teams.cloud.microsoft']);
const playbookKey = 'clueless-playbook';

const mode = ref<'mac' | 'teams'>('mac');
const meetingUrl = ref('');
const playbooks = ref<Playbook[]>([]);
const playbookId = ref('');
const calls = ref<Conversation[]>([]);
const todos = ref<Todo[]>([]);
const teamsReady = ref(false);
const starting = ref(false);
const error = ref('');

const today = new Date().toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' });
const recent = computed(() => calls.value.slice(0, 5));
const open = computed(() => todos.value.filter((todo) => !todo.done));
const openByCall = computed(() => {
    const counts = new Map<number, number>();
    for (const todo of open.value) counts.set(todo.conversation_id, (counts.get(todo.conversation_id) ?? 0) + 1);
    return counts;
});

const validMeeting = computed(() => {
    try {
        const url = new URL(meetingUrl.value.trim());
        return url.protocol === 'https:' && teamsHosts.has(url.hostname) && url.pathname !== '/';
    } catch {
        return false;
    }
});
const canStart = computed(
    () =>
        !starting.value &&
        !!playbookId.value &&
        (mode.value === 'mac' || (teamsReady.value && validMeeting.value)),
);

watch(playbookId, (id) => {
    try {
        if (id) localStorage.setItem(playbookKey, id);
    } catch {
        // Storage is optional.
    }
});

function meta(call: Conversation) {
    const parts = [day(call.created_at), duration(call)].filter(Boolean);
    const count = openByCall.value.get(call.id) ?? 0;
    if (count) parts.push(`${count} to-do${count === 1 ? '' : 's'}`);
    if (call.status === 'interrupted') parts.push('interrupted');
    return parts.join(' · ');
}

async function load() {
    const results = await Promise.allSettled([
        invoke<{ playbooks: Playbook[] }>('playbooks', { request: { action: 'list' } }),
        invoke<Conversation[]>('list_conversations'),
        invoke<{ todos: Todo[] }>('todos', { request: { action: 'list' } }),
        invoke<{ base_url: string; configured: boolean }>('teams_connection'),
    ]);
    const [list, history, todoList, teams] = results;
    if (list.status === 'fulfilled') {
        playbooks.value = list.value.playbooks;
        let saved = '';
        try {
            saved = localStorage.getItem(playbookKey) ?? '';
        } catch {
            saved = '';
        }
        const ids = playbooks.value.map((playbook) => playbook.id ?? '');
        playbookId.value = ids.includes(saved) ? saved : (ids[0] ?? '');
    } else error.value = message(list.reason);
    if (history.status === 'fulfilled') calls.value = history.value;
    if (todoList.status === 'fulfilled') todos.value = todoList.value.todos;
    if (teams.status === 'fulfilled') teamsReady.value = teams.value.configured;
}

async function start() {
    if (props.active) {
        emit('resume');
        return;
    }
    if (!canStart.value) return;
    starting.value = true;
    error.value = '';
    try {
        const call =
            mode.value === 'mac'
                ? await invoke<Conversation>('start_call', { playbookId: playbookId.value })
                : await invoke<Conversation>('start_teams_call', {
                      meetingUrl: meetingUrl.value.trim(),
                      playbookId: playbookId.value,
                  });
        emit('started', call);
    } catch (cause) {
        error.value = message(cause);
    } finally {
        starting.value = false;
    }
}

function onKey(event: KeyboardEvent) {
    if (event.key === 'Enter' && event.metaKey) {
        event.preventDefault();
        void start();
    }
}

onMounted(() => {
    void load();
    window.addEventListener('keydown', onKey);
});
onUnmounted(() => window.removeEventListener('keydown', onKey));
</script>

<template>
    <main class="home">
        <section v-if="active" class="start" aria-label="Call in progress">
            <div>
                <div class="label quiet">{{ today }}</div>
                <h1 class="h1 title">A call is in progress</h1>
            </div>
            <div class="go">
                <button type="button" class="primary lg" @click="emit('resume')">
                    Back to the call <span class="k">⌘↵</span>
                </button>
            </div>
        </section>

        <section v-else class="start" aria-label="Start a call">
            <div>
                <div class="label quiet">{{ today }}</div>
                <h1 class="h1 title">Start a call</h1>
            </div>

            <fieldset class="modes">
                <legend class="label quiet">Listen to</legend>
                <label class="check">
                    <input v-model="mode" type="radio" name="mode" value="mac" />
                    <span>This Mac <span class="muted">— microphone and system audio</span></span>
                </label>
                <label class="check">
                    <input v-model="mode" type="radio" name="mode" value="teams" />
                    <span>Teams meeting <span class="muted">— joins with named participants</span></span>
                </label>
            </fieldset>

            <div v-if="mode === 'teams' && teamsReady" class="field">
                <label for="meeting" class="label quiet">Meeting link</label>
                <input
                    id="meeting"
                    v-model="meetingUrl"
                    class="input"
                    type="url"
                    placeholder="https://teams.microsoft.com/l/meetup-join/…"
                    autocomplete="off"
                />
            </div>

            <div class="field">
                <label for="playbook" class="label quiet">Playbook</label>
                <select id="playbook" v-model="playbookId" class="input select">
                    <option v-if="!playbooks.length" value="" disabled>No playbooks yet</option>
                    <option v-for="playbook in playbooks" :key="playbook.id" :value="playbook.id">
                        {{ playbook.name }}
                    </option>
                </select>
            </div>

            <div class="go">
                <button type="button" class="primary lg" :disabled="!canStart" @click="start">
                    {{ starting ? 'Starting…' : mode === 'teams' ? 'Join and listen' : 'Start listening' }}
                    <span class="k">⌘↵</span>
                </button>
                <span class="note">Hidden from screen share</span>
            </div>

            <p v-if="error" class="err">{{ error }}</p>
            <p v-if="mode === 'teams' && !teamsReady" class="muted setup">
                Teams capture isn’t set up yet.
                <button type="button" class="link" @click="emit('open', { name: 'settings', section: 'teams' })">
                    Set it up
                </button>
            </p>
        </section>

        <section aria-label="Recent calls">
            <div class="headrow">
                <h2 class="h2 tight">Recent</h2>
                <button type="button" class="text sm flush-right" @click="emit('open', { name: 'calls' })">
                    All calls
                </button>
            </div>
            <button
                v-for="call in recent"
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
            <p v-if="!recent.length" class="empty">Your calls will show up here.</p>
        </section>

        <section aria-label="Open to-dos">
            <h2 class="h2 todos-title">Open to-dos</h2>
            <TodoList v-model:todos="todos" :items="open" show-call @open="(id) => emit('open', { name: 'call', id })" />
            <p v-if="!open.length" class="empty">Nothing open.</p>
        </section>
    </main>
</template>

<style scoped>
.home {
    max-width: 760px;
    margin: 0 auto;
    padding: 88px 32px 96px;
    display: flex;
    flex-direction: column;
    gap: 72px;
}
.start {
    display: flex;
    flex-direction: column;
    gap: 28px;
}
.title {
    margin-top: 10px;
}
.start .label {
    margin-bottom: 0;
}
.modes {
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-direction: column;
    gap: 12px;
}
.modes legend {
    margin-bottom: 12px;
}
.field .label {
    margin-bottom: 10px;
}
.select {
    max-width: 320px;
}
.field .input[type='url'] {
    max-width: 520px;
}
.go {
    display: flex;
    align-items: center;
    gap: 18px;
    flex-wrap: wrap;
}
.note {
    font-size: 13px;
    color: var(--t2);
}
.setup {
    font-size: 14px;
}
.todos-title {
    margin-bottom: 16px;
}
.empty {
    padding: 16px 0;
    border-top: 1px solid var(--line);
    font-size: 14px;
    color: var(--t3);
}
@media (max-width: 760px) {
    .home {
        padding: 56px 20px 72px;
    }
}
</style>

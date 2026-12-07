<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';

import TodoList from '../components/TodoList.vue';
import { defaultMeetingName, getMeetingName } from '../meetingName';
import type { ActiveCall, Brief, Conversation, Playbook, Route, Todo } from '../types';
import { callTitle, day, debounce, duration, message } from '../util';

const props = defineProps<{ active: ActiveCall | null }>();
const emit = defineEmits<{ started: [call: Conversation]; resume: []; open: [route: Route] }>();

const playbookKey = 'clueless-playbook';

const mode = ref<'mac' | 'link'>('mac');
const meetingUrl = ref('');
const meetingName = getMeetingName();
const playbooks = ref<Playbook[]>([]);
const playbookId = ref('');
const briefs = ref<Brief[]>([]);
const briefId = ref<number | null>(null);
// How the brief was chosen: matched to the pasted link ('auto', the default), picked
// by hand, or turned off with "None" so the playbook is used.
const picked = ref<'auto' | 'hand' | 'none'>('auto');
// A brief picked because the pasted link matched it, not by hand.
const matched = ref(false);
const showBrief = ref(false);
const calls = ref<Conversation[]>([]);
const todos = ref<Todo[]>([]);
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
        return url.protocol === 'https:' && !!url.hostname;
    } catch {
        return false;
    }
});
const brief = computed(() => briefs.value.find((item) => item.id === briefId.value) ?? null);
const canStart = computed(() => !starting.value && (!!brief.value || !!playbookId.value) && (mode.value === 'mac' || validMeeting.value));

function briefMeta(item: Brief) {
    return [item.starts_at ? day(item.starts_at) : '', item.meeting_type].filter(Boolean).join(' · ');
}

function people(item: Brief) {
    return theirSide(item)
        .map((person) => (person.role ? `${person.name} (${person.role})` : person.name))
        .join(', ');
}

function theirSide(item: Brief) {
    return item.people.filter((person) => person.side !== 'us');
}

function choose(item: Brief | null) {
    briefId.value = item?.id ?? null;
    picked.value = item ? 'hand' : 'none';
    matched.value = false;
    showBrief.value = false;
    if (item?.meeting_url) {
        mode.value = 'link';
        meetingUrl.value = item.meeting_url;
    }
}

// The unused brief prepared for this link, or null.
async function briefFor(url: string) {
    const found = await invoke<{ brief: Brief | null }>('match_brief', { meetingUrl: url });
    if (found.brief && !briefs.value.some((item) => item.id === found.brief?.id)) {
        briefs.value = [...briefs.value, found.brief];
    }
    return found.brief;
}

// Pasting a link picks the brief prepared for it, unless one was picked by hand or
// "None" was chosen. A lookup for a link that has since changed is ignored.
const matchLink = debounce(async (url: string) => {
    try {
        const found = await briefFor(url);
        if (picked.value !== 'auto' || meetingUrl.value.trim() !== url) return;
        briefId.value = found?.id ?? null;
        matched.value = !!found;
    } catch {
        // Matching is a convenience; the call can start without it.
    }
}, 300);

watch(meetingUrl, (url) => {
    if (picked.value !== 'auto') return;
    // Drop the old match right away, so a call started before the lookup returns
    // can't take the previous link's brief.
    briefId.value = null;
    matched.value = false;
    if (validMeeting.value) matchLink(url.trim());
});

async function removeBrief(item: Brief) {
    try {
        await invoke('delete_brief', { id: item.id });
        briefs.value = briefs.value.filter((other) => other.id !== item.id);
        choose(null);
        picked.value = 'auto';
    } catch (cause) {
        error.value = message(cause);
    }
}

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
        invoke<{ briefs: Brief[] }>('list_briefs'),
    ]);
    const [list, history, todoList, prepared] = results;
    if (prepared.status === 'fulfilled') briefs.value = prepared.value.briefs;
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
        // Started before the link lookup came back: look it up now. Home decides the
        // brief; the call uses exactly this one, or none.
        let chosen = briefId.value;
        if (mode.value === 'link' && picked.value === 'auto' && chosen === null) {
            chosen = (await briefFor(meetingUrl.value.trim()).catch(() => null))?.id ?? null;
        }
        const call =
            mode.value === 'mac'
                ? await invoke<Conversation>('start_call', {
                      playbookId: playbookId.value || null,
                      briefId: chosen,
                  })
                : await invoke<Conversation>('start_meeting_call', {
                      meetingUrl: meetingUrl.value.trim(),
                      botName: meetingName || null,
                      playbookId: playbookId.value || null,
                      briefId: chosen,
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

const shareVisible = ref(false);
let stopShareUpdates: UnlistenFn | undefined;

let mounted = false;

onMounted(async () => {
    mounted = true;
    void load();
    window.addEventListener('keydown', onKey);
    // Listen before reading, so a change made in between isn't missed, and let a
    // change that arrives while reading win over the read.
    let heard = false;
    const stop = await listen<{ visible: boolean }>('screen-share', (event) => {
        heard = true;
        shareVisible.value = event.payload.visible;
    });
    if (!mounted) {
        stop();
        return;
    }
    stopShareUpdates = stop;
    const current = await invoke<{ visible: boolean }>('screen_share');
    if (!heard) shareVisible.value = current.visible;
});
onUnmounted(() => {
    mounted = false;
    window.removeEventListener('keydown', onKey);
    stopShareUpdates?.();
});
</script>

<template>
    <main class="home">
        <section v-if="active" class="start" aria-label="Call in progress">
            <div>
                <div class="label quiet">{{ today }}</div>
                <h1 class="h1 title">A call is in progress</h1>
            </div>
            <div class="go">
                <button type="button" class="primary lg" @click="emit('resume')">Back to the call <span class="k">⌘↵</span></button>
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
                    <input v-model="mode" type="radio" name="mode" value="link" />
                    <span>A meeting link <span class="muted">— Clueless joins and names each speaker</span></span>
                </label>
            </fieldset>

            <div v-if="mode === 'link'" class="field">
                <label for="meeting" class="label quiet">Meeting link</label>
                <input
                    id="meeting"
                    v-model="meetingUrl"
                    class="input"
                    type="url"
                    placeholder="Paste a Zoom, Google Meet, Teams, Webex or GoTo link"
                    autocomplete="off"
                />
                <p class="joins">
                    Joins as “{{ meetingName || defaultMeetingName }}”
                    <button type="button" class="text sm" @click="emit('open', { name: 'settings', section: 'general' })">Change</button>
                </p>
            </div>

            <fieldset v-if="briefs.length" class="modes">
                <legend class="label quiet">Prepared meeting</legend>
                <label v-for="item in briefs" :key="item.id" class="check">
                    <input type="radio" name="brief" :checked="briefId === item.id" @change="choose(item)" />
                    <span
                        >{{ item.title }} <span class="muted">— {{ briefMeta(item) }}</span></span
                    >
                </label>
                <label class="check">
                    <input type="radio" name="brief" :checked="briefId === null" @change="choose(null)" />
                    <span>None <span class="muted">— use a playbook</span></span>
                </label>
            </fieldset>

            <div v-if="brief" class="brief" aria-label="Meeting brief">
                <p class="kind">
                    {{ brief.meeting_type }}
                    <span v-if="matched" class="quiet">· matched to this link</span>
                </p>
                <p class="goal">{{ brief.goal }}</p>
                <p v-if="theirSide(brief).length" class="with">With {{ people(brief) }}</p>
                <div v-if="showBrief" class="detail">
                    <p v-if="brief.outcome"><span class="label quiet">A good outcome</span>{{ brief.outcome }}</p>
                    <template
                        v-for="[name, items] in [
                            ['Ask', brief.questions],
                            ['Cover', brief.topics],
                            ['Close', brief.close],
                            ['Be careful', brief.cautions],
                        ] as [string, string[]][]"
                        :key="name"
                    >
                        <div v-if="items.length">
                            <span class="label quiet">{{ name }}</span>
                            <ul>
                                <li v-for="item in items" :key="item">{{ item }}</li>
                            </ul>
                        </div>
                    </template>
                    <div v-if="brief.people.some((person) => person.notes)">
                        <span class="label quiet">People</span>
                        <ul>
                            <template v-for="person in brief.people" :key="person.name">
                                <li v-if="person.notes">
                                    <strong>{{ person.name }}</strong>
                                    <template v-if="person.company"> · {{ person.company }}</template
                                    >: {{ person.notes }}
                                </li>
                            </template>
                        </ul>
                    </div>
                    <p v-if="brief.background" class="background"><span class="label quiet">Background</span>{{ brief.background }}</p>
                    <p v-if="brief.sources.length" class="hint">From {{ brief.sources.join(' · ') }}</p>
                </div>
                <div class="actions">
                    <button type="button" class="text sm flush-left" @click="showBrief = !showBrief">
                        {{ showBrief ? 'Hide the brief' : 'Show the brief' }}
                    </button>
                    <button type="button" class="text sm danger" @click="removeBrief(brief)">Delete</button>
                </div>
            </div>

            <div v-else class="field">
                <label for="playbook" class="label quiet">Playbook</label>
                <select id="playbook" v-model="playbookId" class="input select">
                    <option v-if="!playbooks.length" value="" disabled>No playbooks yet</option>
                    <option v-for="playbook in playbooks" :key="playbook.id" :value="playbook.id">
                        {{ playbook.name }}
                    </option>
                </select>
                <p v-if="!briefs.length" class="hint">
                    For a meeting that needs more than a playbook, ask Claude to prepare it.
                    <button type="button" class="text sm" @click="emit('open', { name: 'settings', section: 'connections' })">How</button>
                </p>
            </div>

            <div class="go">
                <button type="button" class="primary lg" :disabled="!canStart" @click="start">
                    {{ starting ? 'Starting…' : mode === 'link' ? 'Join and listen' : 'Start listening' }}
                    <span class="k">⌘↵</span>
                </button>
                <span class="note">{{ shareVisible ? 'Shown in screen share' : 'Hidden from screen share' }}</span>
            </div>

            <p v-if="error" class="err">{{ error }}</p>
        </section>

        <section aria-label="Recent calls">
            <div class="headrow">
                <h2 class="h2 tight">Recent</h2>
                <button type="button" class="text sm flush-right" @click="emit('open', { name: 'calls' })">All calls</button>
            </div>
            <button v-for="call in recent" :key="call.id" type="button" class="row" @click="emit('open', { name: 'call', id: call.id })">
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
.joins {
    margin: 8px 0 0;
    display: flex;
    align-items: center;
    gap: 2px;
    font-size: 13px;
    color: var(--t2);
}
.brief {
    max-width: 560px;
    padding: 16px 18px 10px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--sheet);
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 14px;
}
.brief p {
    margin: 0;
}
.brief .kind {
    font-size: 13px;
    color: var(--t2);
}
.brief .goal {
    font-size: 15px;
}
.brief .with {
    color: var(--t2);
}
.brief .detail {
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin-top: 10px;
}
.brief .detail .label {
    margin-bottom: 4px;
}
.brief ul {
    margin: 0;
    padding-left: 18px;
    display: flex;
    flex-direction: column;
    gap: 3px;
}
.brief .background {
    white-space: pre-wrap;
}
.brief .actions {
    display: flex;
    justify-content: space-between;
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

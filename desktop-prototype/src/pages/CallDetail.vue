<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';

import FollowUp from '../components/FollowUp.vue';
import CallCoach from './call/CallCoach.vue';
import CallNotes from './call/CallNotes.vue';
import CallSummary from './call/CallSummary.vue';
import CallTranscript from './call/CallTranscript.vue';
import type { CallTab, Conversation, Playbook, Review, Route, Todo, Turn } from '../types';
import { callTitle, day, duration, message, reviewing } from '../util';

const props = defineProps<{ id: number; tab: CallTab; turnId: number | null }>();
const emit = defineEmits<{ open: [route: Route] }>();

const call = ref<Conversation | null>(null);
const turns = ref<Turn[]>([]);
const review = ref<Review | null>(null);
const todos = ref<Todo[]>([]);
const playbookName = ref('');
const notes = ref('');
const loaded = ref(false);
const error = ref('');
const reviewError = ref('');
const tab = ref<CallTab>(props.tab);
const focusTurn = ref<number | null>(props.turnId);
const confirmDelete = ref(false);
const followUp = ref(false);
const exported = ref('');
const unlisteners: UnlistenFn[] = [];

const tabs: { id: CallTab; label: string }[] = [
    { id: 'summary', label: 'Summary' },
    { id: 'coach', label: 'Coach' },
    { id: 'transcript', label: 'Transcript' },
    { id: 'notes', label: 'Notes' },
];

const title = computed(() => callTitle(call.value, review.value?.title || 'Untitled call'));
const isReviewing = computed(() => reviewing.has(props.id));
const meta = computed(() => {
    if (!call.value) return '';
    const who = review.value?.who ?? call.value.who;
    return [
        day(call.value.created_at),
        duration(call.value),
        who,
        playbookName.value ? `${playbookName.value} playbook` : '',
        call.value.is_teams ? 'Joined by link' : '',
    ]
        .filter(Boolean)
        .join(' · ');
});

watch(
    () => props.tab,
    (value) => (tab.value = value),
);

function jump(turnId: number | null) {
    focusTurn.value = turnId;
    tab.value = 'transcript';
}

async function loadReview() {
    try {
        review.value = await invoke<Review | null>('call_review', { conversationId: props.id });
    } catch (cause) {
        reviewError.value = message(cause);
    }
}

async function load() {
    error.value = '';
    try {
        const all = await invoke<Conversation[]>('list_conversations');
        call.value = all.find((item) => item.id === props.id) ?? null;
        if (!call.value) {
            error.value = 'This call no longer exists.';
            return;
        }
        const [turnList, todoList, details, playbooks] = await Promise.allSettled([
            invoke<Turn[]>('list_turns', { conversationId: props.id }),
            invoke<{ todos: Todo[] }>('todos', { request: { action: 'list', conversation_id: props.id } }),
            invoke<{ title: string | null; notes: string | null }>('conversation_details', { conversationId: props.id }),
            invoke<{ playbooks: Playbook[] }>('playbooks', { request: { action: 'list' } }),
            loadReview(),
        ]);
        if (turnList.status === 'fulfilled') turns.value = turnList.value;
        else error.value = message(turnList.reason);
        if (todoList.status === 'fulfilled') todos.value = todoList.value.todos;
        if (details.status === 'fulfilled') notes.value = details.value.notes ?? '';
        if (playbooks.status === 'fulfilled')
            playbookName.value =
                playbooks.value.playbooks.find((playbook) => playbook.id === call.value?.playbook_id)?.name ?? '';
    } catch (cause) {
        error.value = message(cause);
    } finally {
        loaded.value = true;
    }
}

async function regenerate() {
    reviewError.value = '';
    reviewing.add(props.id);
    try {
        review.value = await invoke<Review>('review_call', { conversationId: props.id });
        const list = await invoke<{ todos: Todo[] }>('todos', { request: { action: 'list', conversation_id: props.id } });
        todos.value = list.todos;
    } catch (cause) {
        reviewError.value = message(cause);
    } finally {
        reviewing.delete(props.id);
    }
}

async function exportCall() {
    exported.value = '';
    error.value = '';
    try {
        const result = await invoke<{ filename: string }>('export_call', { conversationId: props.id });
        exported.value = `Saved ${result.filename} to Downloads`;
    } catch (cause) {
        error.value = message(cause);
    }
}

async function remove() {
    try {
        await invoke('delete_conversation', { conversationId: props.id });
        emit('open', { name: 'calls' });
    } catch (cause) {
        error.value = message(cause);
        confirmDelete.value = false;
    }
}

function renamed(value: string) {
    if (call.value) call.value = { ...call.value, title: value || null };
}

onMounted(async () => {
    unlisteners.push(
        await listen<{ conversation_id: number; review: Review | null; error: string | null }>(
            'desktop-review',
            async ({ payload }) => {
                if (payload.conversation_id !== props.id) return;
                reviewing.delete(props.id);
                if (payload.error) reviewError.value = payload.error;
                if (payload.review) review.value = payload.review;
                else await loadReview();
                try {
                    const list = await invoke<{ todos: Todo[] }>('todos', {
                        request: { action: 'list', conversation_id: props.id },
                    });
                    todos.value = list.todos;
                    const all = await invoke<Conversation[]>('list_conversations');
                    call.value = all.find((item) => item.id === props.id) ?? call.value;
                } catch {
                    // Keep what is shown.
                }
            },
        ),
    );
    await load();
});
onUnmounted(() => unlisteners.forEach((stop) => stop()));
</script>

<template>
    <div class="page detail">
        <button type="button" class="text sm flush-left" @click="emit('open', { name: 'calls' })">← Calls</button>

        <div class="top">
            <div>
                <h1 class="h1">{{ title }}</h1>
                <p class="meta">{{ meta }}</p>
            </div>
            <div class="actions">
                <template v-if="confirmDelete">
                    <span class="confirm">Delete this call and its transcript?</span>
                    <button type="button" class="text danger" @click="remove">Delete</button>
                    <button type="button" class="text" @click="confirmDelete = false">Cancel</button>
                </template>
                <template v-else>
                    <button type="button" class="text" :disabled="!call" @click="exportCall">Export</button>
                    <button type="button" class="text" :disabled="!call" @click="confirmDelete = true">Delete</button>
                    <button
                        type="button"
                        class="primary draft"
                        :disabled="!turns.length"
                        @click="followUp = true"
                    >
                        Draft follow-up email
                    </button>
                </template>
            </div>
        </div>
        <p v-if="exported" class="hint">{{ exported }}</p>
        <p v-if="error" class="err gap">{{ error }}</p>

        <nav class="sections" aria-label="Call sections">
            <button
                v-for="item in tabs"
                :key="item.id"
                type="button"
                :class="['tab', { on: tab === item.id }]"
                :aria-current="tab === item.id ? 'page' : undefined"
                @click="tab = item.id"
            >
                {{ item.label }}
            </button>
        </nav>

        <template v-if="call && loaded">
            <CallSummary
                v-if="tab === 'summary'"
                v-model:todos="todos"
                :call="call"
                :turns="turns"
                :review="review"
                :reviewing="isReviewing"
                :review-error="reviewError"
                @jump="jump"
                @regenerate="regenerate"
            />
            <CallCoach
                v-else-if="tab === 'coach'"
                :call="call"
                :turns="turns"
                :review="review"
                :reviewing="isReviewing"
                :review-error="reviewError"
                :playbook-name="playbookName"
                @jump="jump"
                @regenerate="regenerate"
                @playbooks="emit('open', { name: 'playbooks' })"
            />
            <CallTranscript
                v-else-if="tab === 'transcript'"
                :call="call"
                :turns="turns"
                :review="review"
                :focus="focusTurn"
                @tab="(value) => (tab = value)"
            />
            <CallNotes
                v-else
                v-model:notes="notes"
                :call="call"
                @renamed="renamed"
                @follow-up="followUp = true"
            />
        </template>

        <FollowUp v-if="followUp" :conversation-id="id" @close="followUp = false" />
    </div>
</template>

<style scoped>
.top {
    margin-top: 20px;
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    justify-content: space-between;
    gap: 20px;
}
.meta {
    margin-top: 10px;
    font-size: 14px;
    color: var(--t2);
}
.actions {
    display: flex;
    gap: 4px;
    align-items: center;
}
.draft {
    margin-left: 6px;
}
.confirm {
    margin-right: 6px;
    font-size: 14px;
    color: var(--t2);
}
.gap {
    margin-top: 12px;
}
</style>

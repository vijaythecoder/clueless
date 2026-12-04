import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, onMounted, onUnmounted, ref, watch, type Ref } from 'vue';

import type { LiveState, PartialEvent, StatusEvent, Turn, TurnEvent } from './types';
import { firstName, message } from './util';

export interface Line {
    who: string;
    text: string;
    label: string;
    pinned: boolean;
}

/** Live call data shared by the Live call screen and the mini window. */
export function useLive(conversationId: Ref<number | null>) {
    const state = ref<LiveState | null>(null);
    const turns = ref<Turn[]>([]);
    const partial = ref<PartialEvent | null>(null);
    const status = ref<StatusEvent | null>(null);
    const error = ref('');
    const acting = ref(false);
    const unlisteners: UnlistenFn[] = [];

    const people = computed(() => state.value?.people ?? []);

    function nameFor(source: 'mic' | 'system', speaker: string | null): string {
        if (source === 'mic') return 'You';
        if (speaker?.trim()) return speaker.trim();
        return people.value.length === 1 ? firstName(people.value[0]) : 'Them';
    }

    /** The newest thing said: an in-progress line if there is one, otherwise the last saved turn. */
    const latest = computed(() => {
        if (partial.value && partial.value.text.trim()) {
            return { source: partial.value.source, speaker: partial.value.speaker, text: partial.value.text, turnId: null };
        }
        const last = turns.value[turns.value.length - 1];
        return last ? { source: last.source, speaker: last.speaker, text: last.text, turnId: last.id } : null;
    });

    const speaking = computed(() => {
        const current = latest.value;
        if (!current || current.source === 'mic') return null;
        if (current.speaker?.trim()) return current.speaker.trim();
        return people.value.length === 1 ? people.value[0] : null;
    });

    const line2 = computed<Line | null>(() => {
        const current = latest.value;
        if (!current) return null;
        const who = nameFor(current.source, current.speaker);
        return { who, text: current.text, label: `${who} — `, pinned: false };
    });

    const line1 = computed<Line | null>(() => {
        const answers = state.value?.now?.answers_turn_id ?? null;
        const currentId = latest.value?.turnId ?? null;
        if (answers !== null && answers !== currentId) {
            const turn = turns.value.find((item) => item.id === answers);
            if (turn) {
                const who = nameFor(turn.source, turn.speaker);
                return { who, text: turn.text, label: `Answering ${who} — `, pinned: true };
            }
        }
        const index = latest.value?.turnId === null ? turns.value.length - 1 : turns.value.length - 2;
        const previous = turns.value[index];
        if (!previous) return null;
        const who = nameFor(previous.source, previous.speaker);
        return { who, text: previous.text, label: `${who} — `, pinned: false };
    });

    async function load(id: number) {
        error.value = '';
        try {
            const [live, list] = await Promise.all([
                invoke<LiveState | null>('live_state', { conversationId: id }),
                invoke<Turn[]>('list_turns', { conversationId: id }),
            ]);
            if (conversationId.value !== id) return;
            if (live) state.value = live;
            // Keep turns that arrived by event while the list was loading.
            const loaded = new Set(list.map((turn) => turn.id));
            turns.value = [...list, ...turns.value.filter((turn) => !loaded.has(turn.id))].sort((a, b) => a.id - b.id);
        } catch (cause) {
            error.value = message(cause);
        }
    }

    async function act(action: 'said' | 'skip') {
        const id = conversationId.value;
        if (id === null || acting.value || !state.value?.now) return;
        acting.value = true;
        try {
            state.value = await invoke<LiveState>('live_action', { conversationId: id, action });
        } catch (cause) {
            error.value = message(cause);
        } finally {
            acting.value = false;
        }
    }

    watch(conversationId, (id) => {
        state.value = null;
        turns.value = [];
        partial.value = null;
        status.value = null;
        if (id !== null) void load(id);
    });

    onMounted(async () => {
        unlisteners.push(
            await listen<{ conversation_id: number; state: LiveState }>('desktop-live', ({ payload }) => {
                if (payload.conversation_id === conversationId.value) state.value = payload.state;
            }),
            await listen<TurnEvent>('desktop-turn', ({ payload }) => {
                if (payload.conversation_id !== conversationId.value) return;
                if (!turns.value.some((turn) => turn.id === payload.turn.id)) {
                    turns.value = [...turns.value, payload.turn].sort((a, b) => a.id - b.id);
                }
                if (partial.value?.item_id === payload.turn.item_id) partial.value = null;
            }),
            await listen<PartialEvent>('desktop-partial', ({ payload }) => {
                if (payload.conversation_id !== conversationId.value) return;
                if (turns.value.some((turn) => turn.item_id === payload.item_id && turn.source === payload.source)) return;
                partial.value = payload;
            }),
            await listen<StatusEvent>('desktop-status', ({ payload }) => {
                if (payload.state === 'error' || payload.state === 'warning') status.value = payload;
                else if (status.value?.source === payload.source) status.value = null;
            }),
        );
        if (conversationId.value !== null) await load(conversationId.value);
    });

    onUnmounted(() => unlisteners.forEach((stop) => stop()));

    return { state, turns, partial, status, error, acting, people, speaking, line1, line2, act, load, nameFor };
}

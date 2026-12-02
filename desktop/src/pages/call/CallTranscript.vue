<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, nextTick, onMounted, ref } from 'vue';

import type { CallTab, Conversation, Review, Turn } from '../../types';
import { firstName, message, offset, speakerName, talkTime } from '../../util';

const props = defineProps<{ call: Conversation; turns: Turn[]; review: Review | null; focus: number | null }>();
const emit = defineEmits<{ tab: [tab: CallTab] }>();

interface Participants {
    salesperson_id: string | null;
    participants: { id: string; name: string }[];
}

const query = ref('');
const copied = ref(false);
const error = ref('');
const participants = ref<Participants | null>(null);
const salesperson = ref('');

const talk = computed(() => talkTime(props.turns));
const them = computed(() => {
    const who = props.review?.who ?? props.call.who;
    return who ? firstName(who.split(',')[0]) : 'Them';
});

const marks = computed(() => {
    const map = new Map<number, { label: string; text: string; tab: CallTab }[]>();
    const add = (turnId: number | null, label: string, text: string, tab: CallTab) => {
        if (turnId === null) return;
        map.set(turnId, [...(map.get(turnId) ?? []), { label, text, tab }]);
    };
    const review = props.review;
    if (review) {
        for (const step of review.plan) if (step.done) add(step.done_turn_id, 'Plan', step.text, 'coach');
        for (const item of review.coach.went_well) add(item.turn_id, 'Went well', item.what, 'coach');
        for (const item of review.coach.work_on) add(item.turn_id, 'To work on', item.what, 'coach');
        for (const moment of review.moments) add(moment.turn_id, 'Moment', moment.title, 'summary');
    }
    return map;
});

const shown = computed(() => {
    const needle = query.value.trim().toLowerCase();
    if (!needle) return props.turns;
    return props.turns.filter((turn) => turn.text.toLowerCase().includes(needle));
});

function who(turn: Turn) {
    if (turn.source === 'system' && !turn.speaker && props.review?.who) return them.value;
    return speakerName(turn);
}

async function copy() {
    const text = props.turns
        .map((turn) => `${offset(turn, props.call.created_at)} ${who(turn)}: ${turn.text}`)
        .join('\n');
    try {
        await navigator.clipboard.writeText(text);
        copied.value = true;
        setTimeout(() => (copied.value = false), 1600);
    } catch (cause) {
        error.value = message(cause);
    }
}

async function assign() {
    try {
        participants.value = await invoke<Participants>('assign_salesperson', {
            conversationId: props.call.id,
            participantId: salesperson.value || null,
        });
    } catch (cause) {
        error.value = message(cause);
    }
}

onMounted(async () => {
    if (props.call.is_teams) {
        try {
            participants.value = await invoke<Participants>('list_participants', { conversationId: props.call.id });
            salesperson.value = participants.value.salesperson_id ?? '';
        } catch {
            participants.value = null;
        }
    }
    if (props.focus !== null) {
        await nextTick();
        document.getElementById(`turn-${props.focus}`)?.scrollIntoView({ block: 'center' });
    }
});
</script>

<template>
    <div class="transcript">
        <div class="tools">
            <input v-model="query" class="input search" type="search" aria-label="Search the transcript" placeholder="Search the transcript" />
            <div class="right">
                <span v-if="talk" class="share">{{ them }} {{ talk.them }}% · You {{ talk.you }}%</span>
                <button type="button" class="text sm" :disabled="!turns.length" @click="copy">
                    {{ copied ? 'Copied' : 'Copy' }}
                </button>
            </div>
        </div>

        <div v-if="participants && participants.participants.length" class="salesperson">
            <label for="salesperson" class="label quiet">Which participant is you?</label>
            <select id="salesperson" v-model="salesperson" class="input" @change="assign">
                <option value="">Not set</option>
                <option v-for="person in participants.participants" :key="person.id" :value="person.id">
                    {{ person.name }}
                </option>
            </select>
        </div>

        <p v-if="error" class="err">{{ error }}</p>

        <div
            v-for="turn in shown"
            :id="`turn-${turn.id}`"
            :key="turn.id"
            :class="['line', { you: turn.source === 'mic', focus: turn.id === focus }]"
        >
            <span class="ts">{{ offset(turn, call.created_at) }}</span>
            <div>
                <div class="who">{{ who(turn) }}</div>
                <p>{{ turn.text }}</p>
                <div v-for="(mark, index) in marks.get(turn.id) ?? []" :key="index" class="mark">
                    <span>{{ mark.label }}</span> ·
                    <button type="button" class="link" @click="emit('tab', mark.tab)">{{ mark.text }}</button>
                </div>
            </div>
        </div>
        <div v-if="shown.length" class="endline"></div>
        <p v-else class="empty">{{ query ? 'No lines match.' : 'No transcript for this call.' }}</p>
    </div>
</template>

<style scoped>
.transcript {
    margin-top: 32px;
    max-width: 760px;
}
.tools {
    display: flex;
    flex-wrap: wrap;
    gap: 12px 16px;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 16px;
}
.search {
    flex: 1 1 260px;
    max-width: 360px;
}
.right {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 13px;
    color: var(--t3);
}
.share {
    margin-right: 8px;
}
.salesperson {
    margin-bottom: 20px;
    max-width: 320px;
}
.line {
    display: grid;
    grid-template-columns: 56px minmax(0, 1fr);
    gap: 16px;
    padding: 14px 0;
    border-top: 1px solid var(--line);
    scroll-margin: 80px;
}
.line.focus {
    background: linear-gradient(90deg, var(--hover), transparent);
}
.ts {
    font-size: 14px;
    color: var(--t3);
    padding-top: 1px;
}
.who {
    font-size: 13px;
    color: var(--t2);
}
.line.you .who {
    color: var(--t3);
}
.line p {
    margin: 3px 0 0;
    font-size: 15px;
    line-height: 1.6;
}
.mark {
    margin-top: 8px;
    font-size: 13px;
    color: var(--t3);
}
.empty {
    padding: 16px 0;
    border-top: 1px solid var(--line);
    font-size: 14px;
    color: var(--t3);
}
</style>

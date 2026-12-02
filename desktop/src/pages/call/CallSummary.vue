<script setup lang="ts">
import { computed } from 'vue';

import TodoList from '../../components/TodoList.vue';
import type { Conversation, Review, Todo, Turn } from '../../types';
import { firstName, offset, talkTime } from '../../util';
import ReviewPending from './ReviewPending.vue';

const props = defineProps<{
    call: Conversation;
    turns: Turn[];
    review: Review | null;
    reviewing: boolean;
    reviewError: string;
}>();
const todos = defineModel<Todo[]>('todos', { required: true });
const emit = defineEmits<{ jump: [turnId: number | null]; regenerate: [] }>();

const byId = computed(() => new Map(props.turns.map((turn) => [turn.id, turn])));
const talk = computed(() => talkTime(props.turns));
const them = computed(() => {
    const who = props.review?.who ?? props.call.who;
    return who ? firstName(who.split(',')[0]) : 'Them';
});
const next = computed(() => {
    const text = props.review?.next?.trim() ?? '';
    if (!text) return '';
    return /^next\b/i.test(text) ? text : `Next: ${text}`;
});

function ts(turnId: number | null) {
    return turnId === null ? '' : offset(byId.value.get(turnId), props.call.created_at);
}
</script>

<template>
    <ReviewPending
        v-if="!review"
        :call="call"
        :turns="turns"
        :reviewing="reviewing"
        :review-error="reviewError"
        @regenerate="emit('regenerate')"
    />
    <div v-else class="cols">
        <main class="main">
            <section aria-label="Summary">
                <p class="lead">{{ review.summary }}</p>
                <p v-if="next" class="lead next">{{ next }}</p>
            </section>

            <section v-if="review.moments.length" aria-label="Moments">
                <h2 class="h2">Moments</h2>
                <div v-for="(moment, index) in review.moments" :key="index" class="moment">
                    <button
                        type="button"
                        class="ts"
                        :disabled="moment.turn_id === null"
                        @click="emit('jump', moment.turn_id)"
                    >
                        {{ ts(moment.turn_id) }}
                    </button>
                    <div>
                        <div class="what">
                            {{ moment.title }}<span v-if="moment.note" class="note"> · {{ moment.note }}</span>
                        </div>
                        <div class="why">{{ moment.detail }}</div>
                    </div>
                </div>
            </section>

            <section aria-label="To-dos">
                <h2 class="h2">To-dos</h2>
                <TodoList v-model:todos="todos" :items="todos" :conversation-id="call.id" can-add />
                <p v-if="!todos.length" class="quiet none">No to-dos from this call.</p>
            </section>
        </main>

        <aside class="aside" aria-label="About the customer">
            <section>
                <h2 class="h2">Customer</h2>
                <div class="kv"><span>Intent</span><span>{{ review.customer.intent || '—' }}</span></div>
                <div class="kv"><span>Stage</span><span>{{ review.customer.stage || '—' }}</span></div>
                <div class="kv"><span>Engagement</span><span>{{ review.customer.engagement }} / 100</span></div>
                <div class="kv"><span>Sentiment</span><span>{{ review.customer.sentiment || '—' }}</span></div>
                <div class="kv last">
                    <span>Talk time</span>
                    <span>{{ talk ? `You ${talk.you}% · ${them} ${talk.them}%` : '—' }}</span>
                </div>
            </section>
            <section v-if="review.pains.length">
                <h2 class="h2">Pain points</h2>
                <ul class="pains">
                    <li v-for="(pain, index) in review.pains" :key="index">{{ pain }}</li>
                </ul>
            </section>
            <section v-if="review.topics.length">
                <h2 class="h2">Topics</h2>
                <p class="topics">{{ review.topics.join(', ') }}</p>
            </section>
        </aside>
    </div>
</template>

<style scoped>
.cols {
    margin-top: 40px;
    display: flex;
    flex-wrap: wrap;
    gap: 64px;
    align-items: flex-start;
}
.main {
    flex: 999 1 520px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 52px;
}
.aside {
    flex: 1 1 280px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 44px;
}
.lead {
    font-size: 18px;
    line-height: 1.65;
}
.next {
    margin-top: 16px;
    color: var(--t2);
}
.kv.last {
    border-bottom: 1px solid var(--line);
}
.pains {
    margin: 0;
    padding-left: 18px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    font-size: 14px;
    line-height: 1.5;
    color: var(--t2);
}
.topics {
    font-size: 14px;
    line-height: 1.7;
    color: var(--t2);
}
.none {
    font-size: 14px;
}
</style>

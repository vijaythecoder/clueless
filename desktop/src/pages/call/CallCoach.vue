<script setup lang="ts">
import { computed, ref } from 'vue';

import type { Conversation, PlanStep, Review, Turn } from '../../types';
import { longestStretch, offset, quoted, seconds, split, talkTime } from '../../util';
import ReviewPending from './ReviewPending.vue';

const props = defineProps<{
    call: Conversation;
    turns: Turn[];
    review: Review | null;
    reviewing: boolean;
    reviewError: string;
    playbookName: string;
}>();
const emit = defineEmits<{ jump: [turnId: number | null]; regenerate: []; playbooks: [] }>();

const feedback = ref<'yes' | 'no' | null>(null);
const byId = computed(() => new Map(props.turns.map((turn) => [turn.id, turn])));
const talk = computed(() => talkTime(props.turns));
const stretch = computed(() => longestStretch(props.turns));
const tryNext = computed(() => split(quoted(props.review?.coach.try_next ?? ''), props.review?.coach.try_next_key));

const plan = computed(() => {
    const steps = props.review?.plan ?? [];
    const discover = steps.filter((step) => step.stage === 'discover');
    const rest = steps.filter((step) => step.stage !== 'discover');
    return { discover, rest };
});

const names = computed(() => {
    const who = props.review?.who ?? props.call.who;
    return who ? who.split(',')[0].trim() : 'the customer';
});

function ts(turnId: number | null) {
    return turnId === null ? '' : offset(byId.value.get(turnId), props.call.created_at);
}

function status(step: PlanStep) {
    if (!step.done) return 'Missed';
    return ts(step.done_turn_id) || 'Covered';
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
            <section aria-label="Verdict">
                <p class="verdict">{{ review.coach.verdict }}</p>
                <template v-if="review.coach.try_next">
                    <div class="try-label">Try this next time</div>
                    <p class="try">
                        {{ tryNext.before }}<span v-if="tryNext.key" class="key">{{ tryNext.key }}</span>{{ tryNext.after }}
                    </p>
                </template>
            </section>

            <section v-if="review.coach.work_on.length" aria-label="To work on">
                <h2 class="h2">To work on</h2>
                <div v-for="(item, index) in review.coach.work_on" :key="index" class="moment">
                    <button type="button" class="ts" :disabled="item.turn_id === null" @click="emit('jump', item.turn_id)">
                        {{ ts(item.turn_id) }}
                    </button>
                    <div>
                        <div class="what">{{ item.what }}</div>
                        <div class="why">{{ item.why }}</div>
                        <div v-if="item.better" class="better"><span>Better: </span>{{ item.better }}</div>
                    </div>
                </div>
                <div class="endline"></div>
            </section>

            <section v-if="review.coach.went_well.length" aria-label="What went well">
                <h2 class="h2">What went well</h2>
                <div v-for="(item, index) in review.coach.went_well" :key="index" class="moment">
                    <button type="button" class="ts" :disabled="item.turn_id === null" @click="emit('jump', item.turn_id)">
                        {{ ts(item.turn_id) }}
                    </button>
                    <div>
                        <div class="what">{{ item.what }}</div>
                        <div class="why">{{ item.why }}</div>
                    </div>
                </div>
                <div class="endline"></div>
            </section>

            <div class="useful">
                <template v-if="feedback">Thanks — noted.</template>
                <template v-else>
                    <span class="ask">Was this useful?</span>
                    <button type="button" class="text sm" @click="feedback = 'yes'">Yes</button>
                    <button type="button" class="text sm" @click="feedback = 'no'">Not really</button>
                    <button type="button" class="text sm" @click="emit('regenerate')">Review again</button>
                </template>
            </div>
        </main>

        <aside class="aside" aria-label="Call numbers">
            <section>
                <h2 class="h2">The numbers</h2>
                <div class="kv">
                    <span>Talk time</span>
                    <span v-if="talk">
                        You {{ talk.you }}%
                        <span class="sub">{{
                            talk.you <= 45 ? 'Good — under 45% for discovery' : 'Try to listen more — aim for under 45%'
                        }}</span>
                    </span>
                    <span v-else>—</span>
                </div>
                <div class="kv">
                    <span>Questions</span>
                    <span>{{ review.coach.questions.asked }} asked, {{ review.coach.questions.open }} open-ended</span>
                </div>
                <div class="kv">
                    <span>Longest stretch</span>
                    <span>
                        {{ seconds(stretch) }}
                        <span v-if="stretch > 60" class="sub">Try to keep it under 1 min</span>
                    </span>
                </div>
                <div class="kv"><span>Objections</span><span>{{ review.coach.objections || '—' }}</span></div>
                <div class="kv last"><span>Next step</span><span>{{ review.coach.next_step || '—' }}</span></div>
            </section>

            <section v-if="review.plan.length">
                <h2 class="h2">Plan followed</h2>
                <div v-if="plan.discover.length" class="pt">
                    <span>Discover questions</span>
                    <span class="quiet">
                        {{ plan.discover.filter((step) => step.done).length }} of {{ plan.discover.length }}
                    </span>
                </div>
                <div v-for="step in plan.rest" :key="step.id" class="pt">
                    <span>{{ step.text }}</span>
                    <span :class="step.done ? 'quiet' : 'missed'">{{ status(step) }}</span>
                </div>
                <div class="endline"></div>
                <p class="foot">
                    Plan built from what {{ names }} said<template v-if="playbookName">, using the
                        <button type="button" class="link" @click="emit('playbooks')">{{ playbookName }}</button>
                        playbook</template
                    >.
                </p>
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
.verdict {
    font-size: 18px;
    line-height: 1.65;
}
.try-label {
    margin-top: 36px;
    font-size: 13px;
    color: var(--t2);
}
.try {
    margin-top: 10px;
    font-size: 26px;
    line-height: 1.45;
    letter-spacing: -0.015em;
}
.useful {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 13px;
    color: var(--t3);
}
.ask {
    margin-right: 8px;
}
.kv.last {
    border-bottom: 1px solid var(--line);
}
.missed {
    color: var(--danger);
}
.foot {
    margin-top: 12px;
    font-size: 13px;
    color: var(--t3);
}
</style>

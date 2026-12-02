<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';

import type { ActiveCall, Fact, PlanStep } from '../types';
import { useLive } from '../useLive';
import { clock, firstName, kindLabels, message, offset, parseTime, quoted, split } from '../util';

const props = defineProps<{ call: ActiveCall }>();
const emit = defineEmits<{ home: []; ended: [conversationId: number] }>();

const id = computed<number | null>(() => props.call.conversation_id);
const { state, turns, status, error, acting, people, speaking, line1, line2, act, nameFor } = useLive(id);

type Drawer = 'transcript' | 'todos' | 'facts';
const drawer = ref<Drawer | null>(null);
const now = ref(Date.now());
const ending = ref(false);
const miniOpen = ref(false);
const actionError = ref('');
const wide = ref(true);
let timer: ReturnType<typeof setInterval> | undefined;
let media: MediaQueryList | undefined;

// Items present when the screen first loaded never get the "new" mark; anything after does.
const seenSteps = ref<Set<string> | null>(null);
const seenFacts = ref<Set<string> | null>(null);
watch(
    state,
    (value) => {
        if (!value) return;
        if (!seenSteps.value) seenSteps.value = new Set(value.plan.map((step) => step.id));
        if (!seenFacts.value) seenFacts.value = new Set(value.facts.map((fact) => fact.id));
    },
    { immediate: true },
);

const elapsed = computed(() => {
    const start = parseTime(props.call.started_at);
    return start === null ? '' : clock(now.value - start);
});

const nowStep = computed(() => state.value?.now?.step_id ?? null);
const plan = computed(() => state.value?.plan ?? []);
const planDone = computed(() => plan.value.filter((step) => step.done && step.id !== nowStep.value).length);

function rows(stage: PlanStep['stage']) {
    return plan.value
        .filter((step) => step.stage === stage)
        .map((step) => {
            const isNow = step.id === nowStep.value;
            const done = step.done && !isNow;
            return {
                ...step,
                mk: done ? '✓' : isNow ? '→' : '○',
                cls: done ? 'done' : isNow ? 'now' : 'todo',
                isBig: step.id === state.value?.biggest_step_id,
                isNew: !!seenSteps.value && !seenSteps.value.has(step.id),
            };
        });
}
const discover = computed(() => rows('discover'));
const show = computed(() => rows('show'));
const close = computed(() => rows('close'));

const multi = computed(() => people.value.length > 1);
const factsTitle = computed(() =>
    people.value.length === 1 ? `${firstName(people.value[0])} said` : 'They said',
);
const facts = computed(() => {
    const all = [...(state.value?.facts ?? [])].reverse();
    const ordered = [
        ...all.filter((fact) => fact.kind === 'commitment'),
        ...all.filter((fact) => fact.kind !== 'commitment'),
    ];
    return ordered.map((fact: Fact) => ({
        ...fact,
        label: kindLabels[fact.kind] ?? fact.kind,
        by: multi.value && fact.who ? ` · ${firstName(fact.who)}` : '',
        isNew: !!seenFacts.value && !seenFacts.value.has(fact.id),
    }));
});

const suggestion = computed(() => {
    const current = state.value?.now;
    if (!current) return null;
    return { ...split(quoted(current.say), current.key), why: current.why, source: current.source };
});

const todos = computed(() => state.value?.todos ?? []);
const drawerTitle = computed(() =>
    drawer.value === 'transcript' ? 'Transcript' : drawer.value === 'todos' ? 'To-dos' : factsTitle.value,
);

function toggleDrawer(value: Drawer) {
    drawer.value = drawer.value === value ? null : value;
}

async function respond(action: 'said' | 'skip') {
    actionError.value = '';
    await act(action);
}

async function toggleMini() {
    actionError.value = '';
    try {
        miniOpen.value = (await invoke<{ open: boolean }>('toggle_mini')).open;
    } catch (cause) {
        actionError.value = message(cause);
    }
}

async function endCall() {
    if (ending.value) return;
    ending.value = true;
    actionError.value = '';
    try {
        await invoke('stop_call');
        emit('ended', props.call.conversation_id);
    } catch (cause) {
        actionError.value = message(cause);
        ending.value = false;
    }
}

function onKey(event: KeyboardEvent) {
    const target = event.target as HTMLElement | null;
    if (target && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
    if (event.key === 'Escape' && drawer.value) {
        drawer.value = null;
        return;
    }
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === ' ' && target?.tagName !== 'BUTTON') {
        event.preventDefault();
        void respond('said');
    } else if (event.key === 'ArrowRight') {
        event.preventDefault();
        void respond('skip');
    }
}

function onMedia() {
    wide.value = media?.matches ?? true;
    if (wide.value && drawer.value === 'facts') drawer.value = null;
}

onMounted(() => {
    timer = setInterval(() => (now.value = Date.now()), 1000);
    window.addEventListener('keydown', onKey);
    media = window.matchMedia('(min-width: 1200px)');
    media.addEventListener('change', onMedia);
    onMedia();
});

onUnmounted(() => {
    clearInterval(timer);
    window.removeEventListener('keydown', onKey);
    media?.removeEventListener('change', onMedia);
});
</script>

<template>
    <div class="live">
        <header class="bar" data-tauri-drag-region>
            <div class="who" data-tauri-drag-region>
                <button type="button" class="wordmark" title="Go to Home — the call keeps running" @click="emit('home')">
                    Clueless
                </button>
                <span class="live-dot" aria-hidden="true"></span>
                <span class="muted">{{ elapsed }}</span>
                <span
                    v-for="person in people"
                    :key="person"
                    :class="['person', { speaking: person === speaking }]"
                >
                    <span :class="['sdot', { off: person !== speaking }]" aria-hidden="true"></span>{{ person }}
                </span>
                <span v-if="state?.playbook_name" class="context">{{ state.playbook_name }}</span>
            </div>
            <nav class="panels" aria-label="Call panels">
                <button
                    v-if="!wide"
                    type="button"
                    :class="['tab', { on: drawer === 'facts' }]"
                    @click="toggleDrawer('facts')"
                >
                    {{ factsTitle }}<span class="n">{{ facts.length }}</span>
                </button>
                <button type="button" :class="['tab', { on: drawer === 'transcript' }]" @click="toggleDrawer('transcript')">
                    Transcript
                </button>
                <button type="button" :class="['tab', { on: drawer === 'todos' }]" @click="toggleDrawer('todos')">
                    To-dos<span v-if="todos.length" class="n">{{ todos.length }}</span>
                </button>
            </nav>
            <div class="end">
                <button type="button" :class="['text', { on: miniOpen }]" @click="toggleMini">
                    {{ miniOpen ? 'Close mini window' : 'Mini window' }}
                </button>
                <button type="button" class="text" :disabled="ending" @click="endCall">
                    {{ ending ? 'Ending…' : 'End call' }}
                </button>
            </div>
        </header>

        <div class="cols">
            <aside class="col plan" aria-label="Plan">
                <div class="colhead">
                    <h2>Plan</h2>
                    <span v-if="plan.length" class="quiet">{{ planDone }} of {{ plan.length }}</span>
                </div>
                <template v-if="state">
                    <div class="stage first">Discover · from playbook</div>
                    <div v-for="step in discover" :key="step.id" :class="['step', step.cls]">
                        <span class="mk">{{ step.mk }}</span><span class="tx">{{ step.text }}</span>
                    </div>
                    <div v-if="!discover.length" class="empty">No Discover steps in this playbook.</div>

                    <div class="stage">Show · from what they said</div>
                    <div v-for="step in show" :key="step.id" :class="['step', step.cls]">
                        <span class="mk">{{ step.mk }}</span>
                        <span class="tx">
                            {{ step.text }}<span v-if="step.isBig" class="bigtag">Biggest pain</span><span
                                v-if="step.isNew"
                                class="newtag"
                                >New</span
                            >
                            <span v-if="step.because" class="because">{{ step.because }}</span>
                        </span>
                    </div>
                    <div v-if="!show.length" class="empty">Fills in as they share pains.</div>

                    <div class="stage">Close · from playbook</div>
                    <div v-for="step in close" :key="step.id" :class="['step', step.cls]">
                        <span class="mk">{{ step.mk }}</span><span class="tx">{{ step.text }}</span>
                    </div>
                    <div v-if="!close.length" class="empty">No Close steps in this playbook.</div>
                </template>
                <div v-else class="empty flat">Getting the plan ready…</div>
            </aside>

            <main class="col now">
                <div class="center">
                    <p v-if="status?.message" :class="['status', status.state]">{{ status.message }}</p>
                    <p v-if="actionError || error" class="status error">{{ actionError || error }}</p>

                    <section aria-label="What to say next" aria-live="polite" class="say">
                        <template v-if="suggestion">
                            <div class="why">
                                {{ suggestion.why }}<span v-if="suggestion.source" class="quiet"> · {{ suggestion.source }}</span>
                            </div>
                            <p :key="state?.now?.id" class="line fade">
                                {{ suggestion.before }}<span v-if="suggestion.key" class="key">{{ suggestion.key }}</span>{{ suggestion.after }}
                            </p>
                            <div class="buttons">
                                <button type="button" class="primary" :disabled="acting" @click="respond('said')">
                                    Said it <span class="k">Space</span>
                                </button>
                                <button type="button" class="text" :disabled="acting" @click="respond('skip')">
                                    Skip <span class="k">→</span>
                                </button>
                            </div>
                        </template>
                        <template v-else>
                            <div class="why">Listening</div>
                            <p class="line waiting">Suggestions appear here as the conversation gets going.</p>
                        </template>
                    </section>

                    <section aria-label="Live transcript" class="transcript">
                        <div class="livelabel">Live</div>
                        <p class="l1">
                            <template v-if="line1"
                                ><span :class="{ pin: line1.pinned }">{{ line1.label }}</span>{{ line1.text }}</template
                            >
                        </p>
                        <p class="l2">
                            <template v-if="line2">{{ line2.label }}{{ line2.text }}</template
                            ><span class="caret" aria-hidden="true"></span>
                        </p>
                    </section>
                </div>
            </main>

            <aside v-if="wide" class="col facts" :aria-label="factsTitle">
                <div class="colhead">
                    <h2>{{ factsTitle }}</h2>
                    <span class="quiet">{{ facts.length || '' }}</span>
                </div>
                <div v-for="fact in facts" :key="fact.id" class="fact">
                    <span :class="['dot', fact.isNew ? 'new' : 'old']" aria-hidden="true"></span>
                    <div class="v">
                        <span :class="['tag', `k-${fact.kind}`]">{{ fact.label }}</span>{{ fact.text
                        }}<span class="by">{{ fact.by }}</span>
                    </div>
                </div>
                <div v-if="facts.length" class="endline"></div>
                <p v-else class="empty flat">Pains, costs, deadlines and commitments show up here as they’re said.</p>
            </aside>

            <aside v-if="drawer" class="sheet-panel fade" :aria-label="drawerTitle">
                <div class="drawer-head">
                    <span>{{ drawerTitle }}</span>
                    <button type="button" class="text sm flush-right" @click="drawer = null">Close</button>
                </div>

                <div v-if="drawer === 'transcript'" class="lines">
                    <div v-for="turn in [...turns].reverse()" :key="turn.id">
                        <div class="lw">{{ nameFor(turn.source, turn.speaker) }} · {{ offset(turn, call.started_at) }}</div>
                        <div :class="{ muted: turn.source === 'mic' }">{{ turn.text }}</div>
                    </div>
                    <p v-if="!turns.length" class="quiet">Nothing said yet.</p>
                </div>

                <div v-else-if="drawer === 'todos'" class="todo-list">
                    <div v-for="(todo, index) in todos" :key="index" class="todo"><span class="quiet">○</span>{{ todo }}</div>
                    <p class="quiet note">
                        {{ todos.length ? 'These become the call’s to-dos when it ends.' : 'Follow-ups you agree on will collect here.' }}
                    </p>
                </div>

                <div v-else class="drawer-facts">
                    <div v-for="fact in facts" :key="fact.id" class="fact">
                        <span :class="['dot', fact.isNew ? 'new' : 'old']" aria-hidden="true"></span>
                        <div class="v">
                            <span :class="['tag', `k-${fact.kind}`]">{{ fact.label }}</span>{{ fact.text
                            }}<span class="by">{{ fact.by }}</span>
                        </div>
                    </div>
                    <p v-if="!facts.length" class="quiet">Nothing yet.</p>
                </div>
            </aside>
        </div>
    </div>
</template>

<style scoped>
.live {
    height: 100vh;
    display: flex;
    flex-direction: column;
    overflow: hidden;
}
.bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px 28px;
    min-height: 52px;
    padding: 8px 32px 8px var(--traffic-lights);
    border-bottom: 1px solid var(--line);
    -webkit-user-select: none;
    user-select: none;
}
.who {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: 1 1 320px;
    min-width: 0;
    font-size: 14px;
}
.who .wordmark {
    margin-right: 8px;
}
.person {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--t2);
    white-space: nowrap;
}
.person.speaking {
    color: var(--t1);
    font-weight: 500;
}
.sdot {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--t1);
}
.sdot.off {
    visibility: hidden;
}
.context {
    color: var(--t2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.panels {
    display: flex;
    align-items: center;
    gap: 22px;
}
.end {
    display: flex;
    gap: 2px;
    margin-right: -10px;
}
.end .on {
    color: var(--t1);
}

.cols {
    flex: 1;
    min-height: 0;
    display: flex;
    position: relative;
}
.col {
    min-height: 0;
    overflow-y: auto;
}
.plan {
    flex: 0 0 300px;
    padding: 32px 28px;
    border-right: 1px solid var(--line);
}
.facts {
    flex: 0 0 300px;
    padding: 32px 28px;
    border-left: 1px solid var(--line);
}
.now {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    justify-content: center;
    padding: clamp(32px, 10vh, 96px) 40px 0;
}
.center {
    width: 100%;
    max-width: 600px;
    display: flex;
    flex-direction: column;
    min-height: 100%;
}
.colhead {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    margin-bottom: 10px;
    font-size: 13px;
}
.colhead h2 {
    margin: 0;
    font-size: 13px;
    font-weight: 500;
}

/* Plan */
.stage {
    margin: 22px 0 6px;
    font-size: 12px;
    color: var(--t3);
}
.stage.first {
    margin-top: 4px;
}
.step {
    display: grid;
    grid-template-columns: 18px minmax(0, 1fr);
    gap: 8px;
    padding: 9px 0;
    font-size: 14px;
    line-height: 1.45;
}
.step .mk {
    color: var(--t3);
    font-size: 13px;
    line-height: 1.55;
}
.step.done .tx {
    color: var(--t3);
}
.step.todo .tx {
    color: var(--t2);
}
.step.now .tx {
    color: var(--t1);
    font-weight: 500;
}
.step.now .mk {
    color: var(--t1);
}
.because {
    display: block;
    margin-top: 2px;
    font-size: 12px;
    font-weight: 400;
    color: var(--t3);
}
.newtag {
    margin-left: 6px;
    font-size: 11px;
    font-weight: 500;
    color: var(--accent);
    animation: dotfade 8s ease-in forwards;
}
.bigtag {
    margin-left: 6px;
    font-size: 11px;
    font-weight: 500;
    color: var(--k-pain);
}
.empty {
    padding: 9px 0 9px 26px;
    font-size: 13px;
    color: var(--t3);
}
.empty.flat {
    padding-left: 0;
}

/* Now */
.status {
    margin-bottom: 18px;
    font-size: 13px;
    color: var(--t2);
}
.status.error {
    color: var(--danger);
}
.why {
    font-size: 13px;
    color: var(--t2);
}
.line {
    margin-top: 14px;
    font-size: 30px;
    line-height: 1.42;
    font-weight: 400;
    letter-spacing: -0.02em;
}
.line .key {
    text-underline-offset: 7px;
}
.line.waiting {
    color: var(--t3);
    font-size: 24px;
}
.buttons {
    margin-top: 32px;
    display: flex;
    align-items: center;
    gap: 6px;
}
.transcript {
    margin-top: auto;
    padding: 24px 0 32px;
    display: flex;
    flex-direction: column;
    gap: 6px;
}
.livelabel {
    margin-bottom: 4px;
    font-size: 13px;
    color: var(--t3);
}
.l1 {
    min-height: 1.55em;
    font-size: 14px;
    line-height: 1.55;
    color: var(--t3);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
}
.pin {
    color: var(--t2);
    font-weight: 500;
}
.l2 {
    font-size: 16px;
    line-height: 1.55;
}
.caret {
    display: inline-block;
    width: 1.5px;
    height: 17px;
    margin-left: 2px;
    vertical-align: -3px;
    background: var(--t1);
    animation: blink 1.1s steps(1) infinite;
}

/* Facts */
.fact {
    display: grid;
    grid-template-columns: 10px minmax(0, 1fr);
    gap: 8px;
    padding: 12px 0;
    border-top: 1px solid var(--line);
}
.fact .dot {
    width: 6px;
    height: 6px;
    margin-top: 7px;
    border-radius: 50%;
    background: var(--accent);
}
.fact .dot.new {
    animation: dotfade 6s ease-in forwards;
}
.fact .dot.old {
    opacity: 0;
}
.fact .v {
    font-size: 15px;
    line-height: 1.45;
}
.fact .by {
    color: var(--t3);
}

/* Drawer */
.sheet-panel {
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 5;
    width: 380px;
    max-width: 100%;
    padding: 28px 28px 32px;
    background: var(--sheet);
    border-left: 1px solid var(--line);
    box-shadow: -24px 0 48px -32px var(--shadow);
    display: flex;
    flex-direction: column;
    gap: 22px;
    overflow-y: auto;
}
.lines {
    display: flex;
    flex-direction: column;
    gap: 18px;
    font-size: 14px;
    line-height: 1.55;
}
.lw {
    font-size: 12px;
    color: var(--t3);
}
.todo-list {
    display: flex;
    flex-direction: column;
    gap: 14px;
    font-size: 14px;
}
.todo {
    display: flex;
    gap: 12px;
}
.note {
    font-size: 13px;
}

@media (max-width: 900px) {
    .plan {
        flex-basis: 240px;
        padding: 28px 20px;
    }
    .now {
        padding-left: 28px;
        padding-right: 28px;
    }
    .line {
        font-size: 26px;
    }
    .bar {
        padding: 8px 20px 8px var(--traffic-lights);
    }
}
@media (prefers-reduced-motion: reduce) {
    .caret,
    .newtag,
    .fact .dot.new {
        animation: none;
    }
}
</style>

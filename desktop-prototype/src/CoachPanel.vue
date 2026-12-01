<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';

interface CoachRun {
    id: number;
    through_turn_id: number;
    template_id: string;
    body: {
        summary: string;
        items: { kind: string; text: string; evidence_turn_ids: number[] }[];
    };
}

const props = defineProps<{
    conversationId: number | null;
    templateId: string;
    templateOptions: { id: string; name: string }[];
    hasTurns: boolean;
    recording: boolean;
}>();
const emit = defineEmits<{ evidence: [id: number] }>();
const runs = ref<CoachRun[]>([]);
const template = ref('standup');
const salesToolsEnabled = ref(false);
const selectedRunId = ref<number | null>(null);
const loading = ref(false);
const error = ref('');
const selected = computed(() => runs.value.find(run => run.id === selectedRunId.value) ?? runs.value[0]);
let dispose: UnlistenFn | undefined;
let mounted = false;

function merge(incoming: CoachRun[]) {
    const byId = new Map(runs.value.map(run => [run.id, run]));
    for (const run of incoming) byId.set(run.id, run);
    runs.value = [...byId.values()].sort((a, b) => b.id - a.id);
}

watch(() => props.conversationId, async id => {
    runs.value = [];
    selectedRunId.value = null;
    error.value = '';
    salesToolsEnabled.value = false;
    template.value = props.templateId || 'standup';
    if (id === null) return;
    try {
        const saved = await invoke<CoachRun[]>('list_coach_runs', { conversationId: id });
        if (id === props.conversationId) merge(saved);
    } catch (cause) {
        if (id === props.conversationId) error.value = String(cause);
    }
}, { immediate: true });

onMounted(async () => {
    mounted = true;
    const unlisten = await listen<{ conversation_id: number; run: CoachRun }>('desktop-coach', ({ payload }) => {
        if (payload.conversation_id === props.conversationId) merge([payload.run]);
    });
    if (mounted) dispose = unlisten;
    else unlisten();
});
onUnmounted(() => { mounted = false; dispose?.(); });

async function analyze() {
    const id = props.conversationId;
    if (id === null || loading.value) return;
    loading.value = true;
    error.value = '';
    try {
        const run = await invoke<CoachRun | null>('analyze_conversation', { conversationId: id, templateId: template.value, salesToolsEnabled: salesToolsEnabled.value });
        if (id !== props.conversationId) return;
        if (run === null) {
            error.value = 'Review the pending approval in Sales Tools.';
            return;
        }
        merge([run]);
        selectedRunId.value = run.id;
    } catch (cause) {
        if (id === props.conversationId) error.value = String(cause);
    } finally {
        loading.value = false;
    }
}

function templateName(id: string) {
    return props.templateOptions.find(option => option.id === id)?.name ?? id;
}
</script>

<template>
    <section class="coach-panel" aria-label="Coaching">
        <div class="coach-toolbar">
            <form @submit.prevent="analyze">
                <label>Template
                    <select v-model="template">
                        <option v-for="option in templateOptions" :key="option.id" :value="option.id">{{ option.name }}</option>
                    </select>
                </label>
                <label class="tool-choice"><input v-model="salesToolsEnabled" type="checkbox"> Include Sales Tools</label>
                <button class="action secondary" :disabled="!hasTurns || loading">
                    {{ loading ? 'Analyzing…' : 'Analyze recent turns' }}
                </button>
            </form>
            <label v-if="runs.length > 1">Analysis
                <select v-model="selectedRunId">
                    <option :value="null">Latest</option>
                    <option v-for="run in runs" :key="run.id" :value="run.id">
                        {{ templateName(run.template_id) }} · Turn {{ run.through_turn_id }}
                    </option>
                </select>
            </label>
        </div>
        <p v-if="error" role="alert">{{ error }}</p>
        <div v-if="selected">
            <p>{{ selected.body.summary }}</p>
            <ul class="coach-cards">
                <li v-for="(item, index) in selected.body.items" :key="index">
                    <strong>{{ item.kind.replaceAll('_', ' ') }}</strong>
                    <p>{{ item.text }}</p>
                    <button v-for="id in item.evidence_turn_ids" :key="id" type="button" class="evidence" @click="emit('evidence', id)">
                        Turn {{ id }}
                    </button>
                </li>
            </ul>
        </div>
        <p v-else-if="recording && templateId">Waiting for live coaching.</p>
        <p v-else>Analyze saved turns to see coaching here.</p>
    </section>
</template>

<style scoped>
.coach-panel { flex: 1; min-height: 0; overflow: auto; padding: 14px; background: var(--surface); border: 1px solid var(--border); border-radius: 9px; }
.coach-toolbar, form { display: flex; flex-wrap: wrap; gap: 12px; align-items: end; }
label { display: grid; gap: 5px; color: var(--muted); font-size: 12px; }
.tool-choice { display: flex; align-items: center; min-height: 36px; }
select { min-height: 36px; background: var(--sidebar); color: inherit; border: 1px solid var(--border); border-radius: 6px; padding-inline: 8px; font: inherit; }
.coach-cards { list-style: none; padding: 0; display: grid; gap: 8px; }
.coach-cards li { border: 1px solid var(--border); border-radius: 7px; padding: 12px; }
.coach-cards strong { text-transform: capitalize; }
.evidence { border: 0; color: var(--accent); background: transparent; cursor: pointer; text-decoration: underline; }
</style>

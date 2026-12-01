<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { ref, watch } from 'vue';

interface List {
    salesperson_id: string | null;
    participants: { id: string; name: string }[];
}

const props = defineProps<{ conversationId: number | null; refreshKey?: number }>();
const emit = defineEmits<{ assigned: [participantId: string | null] }>();
const list = ref<List | null>(null);
const salespersonId = ref('');
const saving = ref(false);
const message = ref('');
const error = ref('');
let latestLoad = 0;

watch(() => props.conversationId, () => {
    list.value = null;
    salespersonId.value = '';
    message.value = '';
    error.value = '';
});

function apply(value: List, updateSelection: boolean) {
    list.value = value;
    if (updateSelection) salespersonId.value = value.salesperson_id ?? '';
}

watch([() => props.conversationId, () => props.refreshKey, saving], async ([id]) => {
    const request = ++latestLoad;
    if (id === null || saving.value) return;
    try {
        const value = await invoke<List>('list_participants', { conversationId: id });
        if (request === latestLoad && !saving.value) {
            const selectionIsSaved = !list.value || salespersonId.value === (list.value.salesperson_id ?? '');
            apply(value, selectionIsSaved);
        }
    } catch (cause) {
        if (request === latestLoad) error.value = String(cause);
    }
}, { immediate: true });

async function save() {
    const id = props.conversationId;
    if (id === null || saving.value || !list.value) return;
    ++latestLoad;
    saving.value = true;
    error.value = '';
    message.value = '';
    const participantId = salespersonId.value || null;
    try {
        const value = await invoke<List>('assign_salesperson', { conversationId: id, participantId });
        if (id !== props.conversationId) return;
        apply(value, true);
        message.value = participantId ? 'Salesperson assigned.' : 'Salesperson assignment cleared.';
        emit('assigned', participantId);
    } catch (cause) {
        if (id === props.conversationId) error.value = String(cause);
    } finally {
        saving.value = false;
    }
}
</script>

<template>
    <section v-if="conversationId !== null" class="participants" aria-label="Teams participants">
        <form v-if="list?.participants.length" @submit.prevent="save">
            <label>Salesperson
                <select v-model="salespersonId" :disabled="saving">
                    <option value="">Unassigned</option>
                    <option v-for="participant in list.participants" :key="participant.id" :value="participant.id">{{ participant.name }}</option>
                </select>
            </label>
            <button class="action secondary" :disabled="saving || salespersonId === (list.salesperson_id ?? '')">{{ saving ? 'Saving…' : 'Save role' }}</button>
        </form>
        <p v-else-if="list">Teams speakers appear after their first saved turn.</p>
        <p v-if="message" role="status">{{ message }}</p>
        <p v-if="error" class="participants-error" role="alert">{{ error }}</p>
    </section>
</template>

<style scoped>
.participants { margin-bottom: 10px; }
form { display: flex; flex-wrap: wrap; align-items: end; gap: 9px; }
label { display: grid; gap: 5px; color: var(--muted); }
select { min-height: 38px; max-width: 30ch; padding: 6px 8px; border: 1px solid var(--border); border-radius: 5px; background: var(--sidebar); color: inherit; font: inherit; }
p { margin: 6px 0; color: var(--muted); }
.participants-error { color: var(--recording); }
</style>

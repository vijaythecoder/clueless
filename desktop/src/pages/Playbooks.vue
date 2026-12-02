<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, nextTick, onMounted, ref } from 'vue';

import type { Playbook } from '../types';
import { message } from '../util';

type Group = 'discover' | 'always' | 'close';

const playbooks = ref<Playbook[]>([]);
const selected = ref<string | null>(null);
const draft = ref<Playbook | null>(null);
const saving = ref(false);
const confirmDelete = ref(false);
const error = ref('');
const saved = ref('');

const groups: { id: Group; label: string; help: string }[] = [
    { id: 'discover', label: 'Discover', help: 'Questions to get through first.' },
    {
        id: 'always',
        label: 'Show',
        help: 'Built live from what they say — one step per pain, using the instructions above. Steps are added, never reordered. Add anything that should always be shown.',
    },
    { id: 'close', label: 'Close', help: 'How to end the call.' },
];

const original = computed(() => playbooks.value.find((playbook) => playbook.id === selected.value) ?? null);
const dirty = computed(() => {
    if (!draft.value) return false;
    if (!original.value) return true;
    return JSON.stringify(clean(draft.value)) !== JSON.stringify(clean(original.value));
});
const origin = computed(() => {
    if (!draft.value?.id) return 'New playbook';
    return draft.value.is_system ? 'Built-in playbook' : 'Your playbook';
});

function clean(playbook: Playbook) {
    const steps = (list: string[]) => list.map((step) => step.trim()).filter(Boolean);
    return {
        ...playbook,
        name: playbook.name.trim(),
        description: playbook.description?.trim() || null,
        prompt: playbook.prompt.trim(),
        discover: steps(playbook.discover),
        always: steps(playbook.always),
        close: steps(playbook.close),
    };
}

function copy(playbook: Playbook): Playbook {
    return {
        ...playbook,
        discover: [...(playbook.discover ?? [])],
        always: [...(playbook.always ?? [])],
        close: [...(playbook.close ?? [])],
    };
}

function meta(playbook: Playbook) {
    const uses = playbook.usage_count;
    const used = uses ? `Used on ${uses} call${uses === 1 ? '' : 's'}` : 'Not used yet';
    return playbook.is_system ? `Built-in · ${used}` : used;
}

function select(playbook: Playbook) {
    selected.value = playbook.id ?? null;
    draft.value = copy(playbook);
    confirmDelete.value = false;
    error.value = '';
    saved.value = '';
}

function create() {
    selected.value = null;
    draft.value = {
        name: 'New playbook',
        description: '',
        prompt: '',
        discover: [],
        always: [],
        close: [],
        is_system: false,
        usage_count: 0,
    };
    confirmDelete.value = false;
    error.value = '';
    saved.value = '';
}

async function addStep(group: Group) {
    if (!draft.value) return;
    draft.value[group].push('');
    await nextTick();
    const inputs = document.querySelectorAll<HTMLInputElement>(`[data-group="${group}"]`);
    inputs[inputs.length - 1]?.focus();
}

function removeStep(group: Group, index: number) {
    draft.value?.[group].splice(index, 1);
}

async function persist(playbook: Playbook) {
    const body = clean(playbook);
    if (!body.name || !body.prompt) {
        error.value = 'Add a name and tell Clueless how to help before saving.';
        return null;
    }
    saving.value = true;
    error.value = '';
    try {
        const result = await invoke<{ playbooks: Playbook[]; saved_id: string }>('playbooks', {
            request: { action: 'save', playbook: body },
        });
        playbooks.value = result.playbooks;
        return result.saved_id;
    } catch (cause) {
        error.value = message(cause);
        return null;
    } finally {
        saving.value = false;
    }
}

async function save() {
    if (!draft.value) return;
    const id = await persist(draft.value);
    if (!id) return;
    const playbook = playbooks.value.find((item) => item.id === id);
    if (playbook) select(playbook);
    saved.value = 'Saved';
}

async function duplicate() {
    if (!draft.value) return;
    const copy = clean(draft.value);
    delete copy.id;
    const id = await persist({ ...copy, name: `${copy.name} copy`, is_system: false, usage_count: 0 });
    const playbook = playbooks.value.find((item) => item.id === id);
    if (playbook) select(playbook);
}

async function remove() {
    if (!draft.value?.id) {
        draft.value = null;
        if (playbooks.value[0]) select(playbooks.value[0]);
        return;
    }
    error.value = '';
    try {
        const result = await invoke<{ playbooks: Playbook[] }>('playbooks', {
            request: { action: 'delete', id: draft.value.id },
        });
        playbooks.value = result.playbooks;
        draft.value = null;
        if (playbooks.value[0]) select(playbooks.value[0]);
    } catch (cause) {
        error.value = playbooks.value.length <= 1 ? 'Keep at least one playbook.' : message(cause);
    } finally {
        confirmDelete.value = false;
    }
}

onMounted(async () => {
    try {
        const result = await invoke<{ playbooks: Playbook[] }>('playbooks', { request: { action: 'list' } });
        playbooks.value = result.playbooks;
        if (playbooks.value[0]) select(playbooks.value[0]);
    } catch (cause) {
        error.value = message(cause);
    }
});
</script>

<template>
    <div class="page split">
        <nav class="side" aria-label="Playbooks">
            <div class="headrow">
                <h2 class="h2 tight">Playbooks</h2>
                <button type="button" class="text sm flush-right" @click="create">New playbook</button>
            </div>
            <button
                v-for="playbook in playbooks"
                :key="playbook.id"
                type="button"
                :class="['pb', { on: playbook.id === selected && draft?.id }]"
                @click="select(playbook)"
            >
                <span class="nm">{{ playbook.name }}</span>
                <span class="meta">{{ meta(playbook) }}</span>
            </button>
            <button v-if="draft && !draft.id" type="button" class="pb on">
                <span class="nm">{{ draft.name || 'New playbook' }}</span>
                <span class="meta">Not saved yet</span>
            </button>
            <div class="endline"></div>
        </nav>

        <main v-if="draft" class="body">
            <div>
                <div class="origin">{{ origin }}</div>
                <h1 class="h1 name">{{ draft.name || 'Untitled playbook' }}</h1>
                <p v-if="draft.description" class="lede">{{ draft.description }}</p>
            </div>

            <section aria-label="Basics" class="basics">
                <div><label for="pb-name" class="label">Name</label><input id="pb-name" v-model="draft.name" class="input" /></div>
                <div>
                    <label for="pb-description" class="label">One-line description</label>
                    <input id="pb-description" v-model="draft.description" class="input" />
                </div>
                <div>
                    <label for="pb-prompt" class="label">How Clueless should help during the call</label>
                    <textarea id="pb-prompt" v-model="draft.prompt" rows="6" class="area"></textarea>
                    <p class="hint">Plain language works best. Clueless reads this before every live suggestion.</p>
                </div>
            </section>

            <section aria-label="Call plan">
                <h2 class="h2 tight">Call plan</h2>
                <p class="sub">Shown on the left of the live screen. Steps tick off on their own as they’re covered.</p>
                <template v-for="group in groups" :key="group.id">
                    <div class="group">
                        <span>{{ group.label }}</span>
                        <button type="button" class="text sm flush-right" @click="addStep(group.id)">Add step</button>
                    </div>
                    <p class="help">{{ group.help }}</p>
                    <div v-for="(_, index) in draft[group.id]" :key="index" class="point">
                        <span class="n">{{ index + 1 }}</span>
                        <input
                            v-model="draft[group.id][index]"
                            :data-group="group.id"
                            class="step"
                            :aria-label="`${group.label} step ${index + 1}`"
                            placeholder="Describe the step"
                        />
                        <button type="button" class="text sm" @click="removeStep(group.id, index)">Remove</button>
                    </div>
                    <div v-if="group.id === 'always' && !draft.always.length" class="point">
                        <span></span><span class="quiet">Nothing fixed — every Show step comes from their pains.</span><span></span>
                    </div>
                    <div class="endline"></div>
                </template>
            </section>

            <div class="actions">
                <template v-if="confirmDelete">
                    <span class="confirm">Delete this playbook?</span>
                    <button type="button" class="text danger" @click="remove">Delete</button>
                    <button type="button" class="text" @click="confirmDelete = false">Cancel</button>
                </template>
                <template v-else>
                    <button type="button" class="primary" :disabled="saving || !dirty" @click="save">
                        {{ saving ? 'Saving…' : 'Save playbook' }}
                    </button>
                    <button type="button" class="text" :disabled="saving || !draft.id" @click="duplicate">Duplicate</button>
                    <button type="button" class="text" :disabled="saving" @click="draft.id ? (confirmDelete = true) : remove()">
                        {{ draft.id ? 'Delete' : 'Discard' }}
                    </button>
                    <span v-if="saved && !dirty" class="saved">{{ saved }}</span>
                </template>
            </div>
            <p v-if="error" class="err">{{ error }}</p>
        </main>
        <main v-else class="body">
            <p v-if="error" class="err">{{ error }}</p>
        </main>
    </div>
</template>

<style scoped>
.side {
    flex-basis: 240px;
}
.pb {
    display: block;
    width: 100%;
    text-align: left;
    padding: 14px 0;
    border: 0;
    border-top: 1px solid var(--line);
    background: transparent;
    color: var(--t2);
    cursor: pointer;
}
.pb:hover .nm {
    color: var(--t1);
}
.pb .nm {
    display: block;
    font-size: 15px;
}
.pb .meta {
    display: block;
    margin-top: 3px;
    font-size: 13px;
    color: var(--t3);
}
.pb.on .nm {
    color: var(--t1);
    font-weight: 500;
}
.origin {
    font-size: 13px;
    color: var(--t3);
}
.name {
    margin-top: 10px;
}
.basics {
    display: flex;
    flex-direction: column;
    gap: 20px;
}
.sub {
    margin-top: 6px;
    font-size: 13px;
    line-height: 1.55;
    color: var(--t3);
}
.group {
    margin-top: 20px;
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    font-size: 13px;
    color: var(--t2);
}
.help {
    margin: 2px 0 8px;
    font-size: 13px;
    line-height: 1.55;
    color: var(--t3);
}
.point {
    display: grid;
    grid-template-columns: 28px minmax(0, 1fr) auto;
    gap: 8px;
    align-items: center;
    padding: 6px 0;
    min-height: 46px;
    border-top: 1px solid var(--line);
    font-size: 15px;
}
.point .n {
    font-size: 13px;
    color: var(--t3);
}
.step {
    width: 100%;
    height: 32px;
    padding: 0 8px;
    margin-left: -8px;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--t1);
    font-size: 15px;
}
.step:hover {
    border-color: var(--line);
}
.step:focus {
    outline: none;
    border-color: var(--line2);
    background: var(--sheet);
}
.actions {
    display: flex;
    gap: 6px;
    align-items: center;
}
.confirm {
    margin-right: 6px;
    font-size: 14px;
    color: var(--t2);
}
.saved {
    margin-left: 6px;
    font-size: 13px;
    color: var(--t3);
}
</style>

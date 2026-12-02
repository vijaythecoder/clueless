<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { ref } from 'vue';

import type { Approval, Todo } from '../types';
import { message } from '../util';

const props = defineProps<{
    items: Todo[];
    conversationId?: number;
    showCall?: boolean;
    canAdd?: boolean;
}>();
const todos = defineModel<Todo[]>('todos', { required: true });
const emit = defineEmits<{ open: [conversationId: number] }>();

const error = ref('');
const adding = ref(false);
const draft = ref('');
const pending = ref<{ todo: number; approval: Approval } | null>(null);
const running = ref<number | null>(null);
const outcome = ref<Record<number, string>>({});

function scoped(request: Record<string, unknown>) {
    return props.conversationId ? { ...request, conversation_id: props.conversationId } : request;
}

async function send(request: Record<string, unknown>) {
    error.value = '';
    try {
        const result = await invoke<{ todos: Todo[] }>('todos', { request: scoped(request) });
        todos.value = result.todos;
    } catch (cause) {
        error.value = message(cause);
    }
}

function toggle(todo: Todo, done: boolean) {
    void send({ action: 'toggle', id: todo.id, done });
}

async function add() {
    const text = draft.value.trim();
    if (!text || !props.conversationId) return;
    await send({ action: 'add', conversation_id: props.conversationId, text });
    draft.value = '';
    adding.value = false;
}

async function run(todo: Todo) {
    error.value = '';
    running.value = todo.id;
    try {
        const approval = await invoke<Approval>('run_todo', { id: todo.id });
        pending.value = { todo: todo.id, approval };
    } catch (cause) {
        error.value = message(cause);
    } finally {
        running.value = null;
    }
}

async function decide(todo: Todo, approve: boolean) {
    const current = pending.value;
    if (!current || current.todo !== todo.id) return;
    running.value = todo.id;
    error.value = '';
    try {
        const result = await invoke<{ approvals: Approval[] }>('decide_todo', {
            conversationId: todo.conversation_id,
            requestId: current.approval.request_id,
            approve,
            todoId: todo.id,
        });
        const status = result.approvals.find((item) => item.request_id === current.approval.request_id)?.status;
        outcome.value[todo.id] = !approve
            ? 'Cancelled'
            : status === 'approved'
              ? 'Done'
              : status === 'failed' || status === 'outcome_unknown'
                ? 'Didn’t finish — check the connection'
                : 'Sent';
        pending.value = null;
        // An approved run ticks the to-do off on the Rust side; refresh to show it.
        if (approve) void send({ action: 'list' });
    } catch (cause) {
        error.value = message(cause);
    } finally {
        running.value = null;
    }
}

function args(value: string) {
    try {
        return JSON.stringify(JSON.parse(value), null, 2);
    } catch {
        return value;
    }
}
</script>

<template>
    <div class="todos">
        <div v-for="todo in items" :key="todo.id" class="todo">
            <div class="line">
                <label :class="['check', { done: todo.done }]">
                    <input
                        type="checkbox"
                        :checked="todo.done"
                        @change="toggle(todo, ($event.target as HTMLInputElement).checked)"
                    />
                    <span>
                        {{ todo.text }}
                        <button
                            v-if="showCall && todo.conversation_title"
                            type="button"
                            class="call"
                            @click.prevent="emit('open', todo.conversation_id)"
                        >
                            {{ todo.conversation_title }}
                        </button>
                    </span>
                </label>
                <button
                    v-if="todo.tool && !todo.done && pending?.todo !== todo.id"
                    type="button"
                    class="text sm"
                    :disabled="running === todo.id"
                    @click="run(todo)"
                >
                    {{ running === todo.id ? 'Preparing…' : `Run with ${todo.tool.connection}` }}
                </button>
            </div>
            <div v-if="pending?.todo === todo.id" class="confirm fade">
                <div class="what">
                    {{ pending.approval.tool_name }}
                    <span class="quiet">· {{ todo.tool?.connection ?? pending.approval.server_label }}</span>
                </div>
                <pre>{{ args(pending.approval.arguments) }}</pre>
                <div class="actions">
                    <button type="button" class="text sm" :disabled="running === todo.id" @click="decide(todo, true)">
                        {{ running === todo.id ? 'Running…' : 'Confirm and run' }}
                    </button>
                    <button type="button" class="text sm" :disabled="running === todo.id" @click="decide(todo, false)">
                        Cancel
                    </button>
                </div>
            </div>
            <div v-else-if="outcome[todo.id]" class="outcome">{{ outcome[todo.id] }}</div>
        </div>

        <div v-if="canAdd && conversationId" class="add">
            <form v-if="adding" class="addform" @submit.prevent="add">
                <input v-model="draft" class="input" placeholder="What needs doing?" aria-label="New to-do" autofocus />
                <button type="submit" class="text sm" :disabled="!draft.trim()">Add</button>
                <button type="button" class="text sm" @click="adding = false">Cancel</button>
            </form>
            <button v-else type="button" class="text sm flush-left" @click="adding = true">Add a to-do</button>
        </div>
        <p v-if="error" class="err">{{ error }}</p>
    </div>
</template>

<style scoped>
.todos {
    display: flex;
    flex-direction: column;
    gap: 14px;
}
.line {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
}
.call {
    margin-left: 6px;
    padding: 0;
    border: 0;
    background: transparent;
    font-size: 13px;
    color: var(--t3);
    cursor: pointer;
}
.call:hover {
    color: var(--t1);
    text-decoration: underline;
    text-underline-offset: 3px;
}
.confirm {
    margin: 10px 0 0 26px;
    padding: 12px 0 4px;
    border-top: 1px solid var(--line);
    font-size: 14px;
}
.confirm pre {
    margin: 8px 0 6px;
    max-height: 200px;
    overflow: auto;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12px;
    line-height: 1.55;
    color: var(--t2);
    white-space: pre-wrap;
    word-break: break-word;
}
.actions {
    display: flex;
    gap: 4px;
    margin-left: -10px;
}
.outcome {
    margin: 4px 0 0 26px;
    font-size: 13px;
    color: var(--t3);
}
.addform {
    display: flex;
    gap: 6px;
    align-items: center;
}
.addform .input {
    height: 36px;
}
</style>

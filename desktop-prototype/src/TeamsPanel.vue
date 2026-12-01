<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, ref } from 'vue';

interface Connection {
    base_url: string;
    configured: boolean;
}

const props = defineProps<{
    recording: boolean;
    busy?: boolean;
    resumeConversationId?: number | null;
    status?: string | { state: string; message?: string | null };
}>();
const emit = defineEmits<{ start: [meetingUrl: string]; resume: [conversationId: number] }>();
const connection = ref<Connection>({ base_url: '', configured: false });
const baseUrl = ref('');
const accessToken = ref('');
const meetingUrl = ref('');
const approved = ref(false);
const loading = ref(true);
const saving = ref(false);
const connectionError = ref('');
const joinError = ref('');
const teamsHosts = new Set(['teams.microsoft.com', 'teams.live.com', 'teams.microsoft.us', 'teams.cloud.microsoft']);

const disabled = computed(() => props.recording || props.busy || loading.value || saving.value);
const urlChanged = computed(() => baseUrl.value.trim().replace(/\/+$/, '') !== connection.value.base_url.replace(/\/+$/, ''));
const connectionReady = computed(() => connection.value.configured && !urlChanged.value && !accessToken.value.trim());
const statusText = computed(() => {
    if (typeof props.status === 'string') return props.status;
    return props.status?.message || props.status?.state.replaceAll('_', ' ');
});

function updateConnection(value: Connection) {
    connection.value = value;
    baseUrl.value = value.base_url;
}

onMounted(async () => {
    try {
        updateConnection(await invoke<Connection>('teams_connection'));
    } catch (error) {
        connectionError.value = String(error);
    } finally {
        loading.value = false;
    }
});

async function saveConnection() {
    if (disabled.value) return;
    saving.value = true;
    connectionError.value = '';
    try {
        const value = await invoke<Connection>('save_teams_connection', {
            baseUrl: baseUrl.value.trim(),
            accessToken: accessToken.value.trim(),
        });
        updateConnection(value);
        accessToken.value = '';
    } catch (error) {
        connectionError.value = String(error);
    } finally {
        saving.value = false;
    }
}

function start() {
    if (disabled.value || !connectionReady.value || !approved.value) return;
    joinError.value = '';
    try {
        const url = new URL(meetingUrl.value.trim());
        if (url.protocol !== 'https:' || !teamsHosts.has(url.hostname) || url.pathname === '/' || url.username || url.password || url.port) {
            throw new Error('Invalid Teams URL');
        }
        url.hash = '';
        approved.value = false;
        emit('start', url.href);
    } catch {
        joinError.value = 'Enter a valid HTTPS Microsoft Teams meeting link.';
    }
}

async function openMeeting() {
    try {
        await invoke('open_teams_link', { meetingUrl: meetingUrl.value.trim() });
    } catch (cause) {
        joinError.value = String(cause);
    }
}

function resume() {
    const id = props.resumeConversationId;
    if (id != null && !disabled.value && connectionReady.value) emit('resume', id);
}
</script>

<template>
    <div class="teams-panel">
        <section aria-labelledby="teams-call-title">
            <h2 id="teams-call-title">Teams capture</h2>
            <p>Clueless sends a meeting bot through your hosted service. Admit it from the Teams lobby if prompted.</p>
            <form @submit.prevent="start">
                <label>Teams meeting link
                    <input v-model="meetingUrl" type="url" placeholder="https://teams.microsoft.com/meet/…" required :disabled="disabled" />
                </label>
                <label class="approval">
                    <input v-model="approved" type="checkbox" required :disabled="disabled" />
                    <span>I'm authorized to have the bot join and transcribe this meeting.</span>
                </label>
                <button class="action primary" :disabled="disabled || !connectionReady || !approved || !meetingUrl.trim()">Send bot to meeting</button>
                <button class="action secondary" type="button" :disabled="!meetingUrl.trim()" @click="openMeeting">Open Teams meeting</button>
            </form>
            <p v-if="joinError" class="teams-error" role="alert">{{ joinError }}</p>
            <p v-if="statusText" role="status">{{ statusText }}</p>
            <div v-if="resumeConversationId != null && !recording" class="teams-recovery">
                <p>Reconnect to the Teams capture in the selected conversation to load turns that arrived while Clueless was closed.</p>
                <button type="button" class="action secondary" :disabled="disabled || !connectionReady" @click="resume">Reconnect to selected call</button>
            </div>
        </section>

        <section aria-labelledby="teams-service-title">
            <h2 id="teams-service-title">Hosted service</h2>
            <p v-if="loading" role="status">Checking connection…</p>
            <p v-else role="status">{{ connection.configured ? 'Connection saved.' : 'Enter your service URL and access token to begin.' }}</p>
            <form @submit.prevent="saveConnection">
                <label>Service URL
                    <input v-model="baseUrl" type="url" placeholder="https://teams.example.com" required :disabled="disabled" />
                </label>
                <label>Access token
                    <input v-model="accessToken" type="password" autocomplete="new-password" :required="!connection.configured || urlChanged" :placeholder="connection.configured && !urlChanged ? 'Leave blank to keep the saved token' : ''" :disabled="disabled" />
                </label>
                <button class="action secondary" :disabled="disabled || !baseUrl.trim()">{{ saving ? 'Saving…' : 'Save connection' }}</button>
            </form>
            <p v-if="connectionError" class="teams-error" role="alert">{{ connectionError }}</p>
        </section>
    </div>
</template>

<style scoped>
.teams-panel { flex: 1; min-height: 0; overflow: auto; display: grid; align-content: start; gap: 12px; }
section { padding: 15px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); }
h2 { font-size: 15px; margin: 0 0 7px; }
p { margin: 6px 0 10px; color: var(--muted); line-height: 1.5; overflow-wrap: anywhere; }
form, label { display: grid; gap: 7px; }
label { color: var(--muted); }
.approval { display: flex; align-items: start; gap: 7px; }
input:not([type='checkbox']) { width: 100%; padding: 8px; color: inherit; background: var(--sidebar); border: 1px solid var(--border); border-radius: 5px; font: inherit; }
button { justify-self: start; }
.teams-recovery { margin-top: 14px; padding-top: 8px; border-top: 1px solid var(--border); }
.teams-error { color: var(--recording); }
</style>

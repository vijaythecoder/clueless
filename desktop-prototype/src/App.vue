<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { computed, nextTick, onMounted, onUnmounted, ref } from 'vue';
import CoachPanel from './CoachPanel.vue';
import HistoryDetails from './HistoryDetails.vue';
import Participants from './Participants.vue';
import Settings from './Settings.vue';
import SalesTools from './SalesTools.vue';
import TeamsPanel from './TeamsPanel.vue';
import TemplatesPanel from './TemplatesPanel.vue';
import VariablesPanel from './VariablesPanel.vue';

type Source = 'mic' | 'system';

interface Conversation {
    id: number;
    created_at: string;
    title?: string | null;
    is_teams?: boolean;
    status: 'recording' | 'completed' | 'interrupted';
}

interface Turn {
    id: number;
    source: Source;
    item_id: string;
    text: string;
    speaker?: string | null;
    spoken_at?: string | null;
}

interface TurnEvent {
    conversation_id: number;
    turn: Turn;
}

interface CaptureStatus {
    state: string;
    message?: string;
}

interface StatusEvent extends CaptureStatus {
    source: Source | 'call' | 'coach' | 'teams';
}

const sources: Source[] = ['mic', 'system'];
const sourceName: Record<Source, string> = { mic: 'Microphone', system: 'System audio' };
const liveStates = new Set(['active', 'capturing', 'connected', 'listening', 'ready', 'recording', 'running', 'streaming']);
const failureStates = new Set(['denied', 'error', 'failed', 'unavailable']);
const dateFormatter = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'medium' });
const conversations = ref<Conversation[]>([]);
const turnsByConversation = ref<Record<number, Turn[]>>({});
const selectedId = ref<number | null>(null);
const recordingId = ref<number | null>(null);
const loadingHistory = ref(true);
const busy = ref<'start' | 'stop' | null>(null);
const openingId = ref<number | null>(null);
const error = ref('');
const captureStatus = ref<Record<Source, CaptureStatus>>({
    mic: { state: 'idle' },
    system: { state: 'idle' },
});
const transcript = ref<HTMLElement>();
const appPage = ref<'calls' | 'settings' | 'templates' | 'variables' | 'teams' | 'sales-tools'>('calls');
const meetingView = ref<'transcript' | 'coach' | 'details'>('transcript');
const liveTemplate = ref('');
const salesToolsEnabled = ref(false);
const activeTemplate = ref('');
const coachStatus = ref('');
const teamsStatus = ref<CaptureStatus>({ state: 'idle' });
const earlyEnded = new Set<number>();
const isTeamsRecording = computed(() => conversations.value.some(item => item.id === recordingId.value && item.is_teams));

const templateOptions = ref<{ id: string; name: string }[]>([]);
async function loadTemplates() {
    try {
        const data = await invoke<{ templates: { id: string; name: string }[] }>('templates', { request: { action: 'list' } });
        templateOptions.value = data.templates;
        if (liveTemplate.value && !templateOptions.value.some(item => item.id === liveTemplate.value)) liveTemplate.value = '';
    } catch (cause) {
        coachStatus.value = errorMessage(cause);
    }
}

function showEvidence(turnId: number) {
    meetingView.value = 'transcript';
    void nextTick(() => document.getElementById(`turn-${turnId}`)?.scrollIntoView({ block: 'center' }));
}

const selected = computed(() => conversations.value.find((conversation) => conversation.id === selectedId.value));
const visibleTurns = computed(() => selectedId.value === null ? [] : turnsByConversation.value[selectedId.value] ?? []);
const isRecordingHere = computed(() => recordingId.value !== null && recordingId.value === selectedId.value);
const recordingLabel = computed(() => {
    if (busy.value === 'start') return 'Starting call';
    if (busy.value === 'stop') return 'Finishing call';
    return recordingId.value === null ? 'Ready to record' : 'Recording';
});

const disposers: UnlistenFn[] = [];
let mounted = false;

function displayDate(raw: string): string {
    const date = new Date(raw);
    return Number.isNaN(date.valueOf()) ? raw : dateFormatter.format(date);
}

function statusLabel(status: CaptureStatus): string {
    if (liveStates.has(status.state)) return 'Capturing';
    if (failureStates.has(status.state)) return 'Needs attention';
    switch (status.state) {
        case 'starting':
            return 'Starting';
        case 'connecting':
            return 'Connecting';
        case 'disabled':
            return 'Off';
        case 'warning':
            return 'Capturing with warning';
        case 'reconnecting':
            return 'Reconnecting';
        case 'uncertain':
            return 'Verifying bot status';
        case 'stopped':
            return 'Stopped';
        case 'stopping':
            return 'Stopping';
        default:
            return 'Idle';
    }
}

function resetCapture(state: string): void {
    captureStatus.value = { mic: { state }, system: { state } };
}

function errorMessage(cause: unknown): string {
    return cause instanceof Error ? cause.message : String(cause);
}

function mergeTurns(conversationId: number, incoming: Turn[]): void {
    const turns = new Map((turnsByConversation.value[conversationId] ?? []).map((turn) => [turn.id, turn]));
    for (const turn of incoming) turns.set(turn.id, turn);
    turnsByConversation.value[conversationId] = [...turns.values()].sort((left, right) => left.id - right.id);
}

async function loadTurns(conversationId: number): Promise<void> {
    const records = await invoke<Turn[]>('list_turns', { conversationId });
    mergeTurns(conversationId, records);
}

async function openConversation(conversationId: number): Promise<void> {
    error.value = '';
    selectedId.value = conversationId;
    openingId.value = conversationId;
    try {
        await loadTurns(conversationId);
    } catch (cause) {
        if (selectedId.value === conversationId) error.value = errorMessage(cause);
    } finally {
        if (openingId.value === conversationId) openingId.value = null;
    }
}

async function loadHistory(): Promise<void> {
    const history = await invoke<Conversation[]>('list_conversations');
    conversations.value = history;
    const first = conversations.value[0];
    if (selectedId.value === null && first) await openConversation(first.id);
}

async function removeFromHistory(id: number) {
    delete turnsByConversation.value[id];
    if (selectedId.value === id) selectedId.value = null;
    await loadHistory();
}

async function startCall(): Promise<void> {
    if (busy.value !== null || recordingId.value !== null) return;
    error.value = '';
    busy.value = 'start';
    resetCapture('starting');
    coachStatus.value = '';
    try {
        const conversation = await invoke<Conversation>('start_call', { templateId: liveTemplate.value || null, salesToolsEnabled: !!liveTemplate.value && salesToolsEnabled.value });
        activeTemplate.value = liveTemplate.value;
        conversations.value = [
            conversation,
            ...conversations.value.filter((item) => item.id !== conversation.id),
        ];
        recordingId.value = conversation.id;
        selectedId.value = conversation.id;
    } catch (cause) {
        resetCapture('idle');
        error.value = errorMessage(cause);
    } finally {
        busy.value = null;
    }
}

async function activateTeams(command: 'start_teams_call' | 'resume_teams_call', args: Record<string, string | number>) {
    if (busy.value !== null || recordingId.value !== null) return;
    error.value = '';
    busy.value = 'start';
    coachStatus.value = '';
    teamsStatus.value = { state: 'connecting' };
    resetCapture('idle');
    try {
        const conversation = await invoke<Conversation>(command, { ...args, templateId: liveTemplate.value || null, salesToolsEnabled: !!liveTemplate.value && salesToolsEnabled.value });
        activeTemplate.value = liveTemplate.value;
        conversations.value = [conversation, ...conversations.value.filter(current => current.id !== conversation.id)];
        selectedId.value = conversation.id;
        recordingId.value = earlyEnded.delete(conversation.id) ? null : conversation.id;
        meetingView.value = 'transcript';
        appPage.value = 'calls';
        await Promise.all([loadTurns(conversation.id), loadHistory()]);
    } catch (cause) {
        teamsStatus.value = { state: 'error', message: errorMessage(cause) };
        error.value = errorMessage(cause);
    } finally {
        busy.value = null;
    }
}

function startTeams(meetingUrl: string) {
    return activateTeams('start_teams_call', { meetingUrl });
}

function resumeTeams(conversationId: number) {
    return activateTeams('resume_teams_call', { conversationId });
}

async function stopCall(): Promise<void> {
    const conversationId = recordingId.value;
    if (busy.value !== null || conversationId === null) return;
    error.value = '';
    busy.value = 'stop';
    try {
        await invoke('stop_call');
        recordingId.value = null;
        resetCapture('idle');
        await Promise.all([loadTurns(conversationId), loadHistory()]);
    } catch (cause) {
        error.value = errorMessage(cause);
    } finally {
        busy.value = null;
    }
}

onMounted(async () => {
    mounted = true;
    try {
        const onTurn = await listen<TurnEvent>('desktop-turn', ({ payload }) => {
            const view = transcript.value;
            const nearLatest = view && view.scrollHeight - view.scrollTop - view.clientHeight < 80;
            mergeTurns(payload.conversation_id, [payload.turn]);
            if (isRecordingHere.value && payload.conversation_id === selectedId.value && nearLatest) {
                void nextTick(() => {
                    if (transcript.value) transcript.value.scrollTop = transcript.value.scrollHeight;
                });
            }
        });
        if (!mounted) {
            onTurn();
            return;
        }
        disposers.push(onTurn);

        const onStatus = await listen<StatusEvent>('desktop-status', ({ payload }) => {
            if (payload.source === 'teams') {
                teamsStatus.value = { state: payload.state, message: payload.message };
                return;
            }
            if (payload.source === 'coach') {
                coachStatus.value = payload.message ?? '';
                return;
            }
            if (payload.source === 'call') {
                if (failureStates.has(payload.state) && payload.message) error.value = payload.message;
                return;
            }
            captureStatus.value[payload.source] = { state: payload.state, message: payload.message };
        });
        if (!mounted) {
            onStatus();
            return;
        }
        disposers.push(onStatus);

        const onEnded = await listen<{ conversation_id: number }>('desktop-call-ended', ({ payload }) => {
            const id = payload.conversation_id;
            if (id !== recordingId.value) {
                if (busy.value === 'start') earlyEnded.add(id);
                return;
            }
            recordingId.value = null;
            void Promise.all([loadTurns(id), loadHistory()]).catch(cause => { error.value = errorMessage(cause); });
        });
        if (!mounted) {
            onEnded();
            return;
        }
        disposers.push(onEnded);

        await Promise.all([loadHistory(), loadTemplates()]);
    } catch (cause) {
        error.value = errorMessage(cause);
    } finally {
        loadingHistory.value = false;
    }
});

onUnmounted(() => {
    mounted = false;
    for (const dispose of disposers) dispose();
});
</script>

<template>
    <div class="app">
        <header class="topbar">
            <div class="app-nav">
                <span class="brand">Clueless</span>
                <nav aria-label="Clueless">
                    <button type="button" :aria-current="appPage === 'calls' ? 'page' : undefined" @click="appPage = 'calls'">Calls</button>
                    <button type="button" :aria-current="appPage === 'teams' ? 'page' : undefined" @click="appPage = 'teams'">Teams</button>
                    <button type="button" :aria-current="appPage === 'templates' ? 'page' : undefined" @click="appPage = 'templates'">Templates</button>
                    <button type="button" :aria-current="appPage === 'variables' ? 'page' : undefined" @click="appPage = 'variables'">Variables</button>
                    <button type="button" :aria-current="appPage === 'sales-tools' ? 'page' : undefined" @click="appPage = 'sales-tools'">Sales Tools</button>
                    <button type="button" :aria-current="appPage === 'settings' ? 'page' : undefined" @click="appPage = 'settings'">Settings</button>
                </nav>
            </div>
            <div v-show="appPage === 'calls' || appPage === 'teams' || recordingId !== null" class="call-actions">
                <label v-if="recordingId === null" class="template-choice">
                    Live coaching
                    <select v-model="liveTemplate" :disabled="busy !== null">
                        <option value="">Off</option>
                        <option v-for="option in templateOptions" :key="option.id" :value="option.id">{{ option.name }}</option>
                    </select>
                </label>
                <label v-if="recordingId === null && liveTemplate" class="tool-toggle">
                    <input v-model="salesToolsEnabled" :disabled="busy !== null" type="checkbox"> Sales Tools
                </label>
                <span class="call-status" :class="{ recording: recordingId !== null }" role="status">
                    <span class="status-dot" aria-hidden="true"></span>
                    {{ recordingLabel }}
                </span>
                <button
                    v-if="recordingId === null && appPage === 'calls'"
                    class="action primary"
                    :disabled="busy !== null || loadingHistory"
                    @click="startCall"
                >
                    Start call
                </button>
                <button v-else-if="recordingId !== null" class="action danger" :disabled="busy !== null" @click="stopCall">Stop call</button>
            </div>
        </header>

        <div v-if="error" class="error" role="alert">{{ error }}</div>

        <div v-if="appPage === 'teams'" class="management-page">
            <TeamsPanel :recording="recordingId !== null" :busy="busy !== null"
                :resume-conversation-id="selected?.is_teams ? selected.id : null"
                :status="teamsStatus" @start="startTeams" @resume="resumeTeams" />
        </div>
        <div v-if="appPage === 'sales-tools'" class="management-page"><SalesTools :conversation-id="selectedId" /></div>
        <div v-if="appPage === 'settings'" class="management-page"><Settings /></div>
        <div v-if="appPage === 'templates'" class="management-page"><TemplatesPanel @changed="loadTemplates" /></div>
        <div v-if="appPage === 'variables'" class="management-page"><VariablesPanel /></div>
        <div v-show="appPage === 'calls'" class="workspace">
            <aside class="history" aria-labelledby="history-title">
                <h2 id="history-title">History</h2>
                <p v-if="loadingHistory" class="history-empty">Loading calls…</p>
                <p v-else-if="!conversations.length" class="history-empty">Saved calls will appear here.</p>
                <ul v-else class="history-list">
                    <li v-for="conversation in conversations" :key="conversation.id">
                        <button
                            class="history-item"
                            :class="{ selected: conversation.id === selectedId }"
                            :aria-current="conversation.id === selectedId ? 'true' : undefined"
                            @click="openConversation(conversation.id)"
                        >
                            <strong v-if="conversation.title">{{ conversation.title }}</strong>
                            <time :datetime="conversation.created_at">{{ displayDate(conversation.created_at) }}</time>
                            <span v-if="conversation.id === recordingId" class="history-state history-live">Recording</span>
                            <span v-else-if="conversation.status === 'interrupted'" class="history-state history-interrupted">Interrupted</span>
                        </button>
                    </li>
                </ul>
            </aside>

            <main class="main">
                <section v-if="isTeamsRecording || selected?.is_teams" class="sources" aria-label="Capture sources">
                    <div class="source system">
                        <div class="source-row">
                            <span class="source-title">Teams bot</span>
                            <span class="source-state" role="status">{{ statusLabel(teamsStatus) }}</span>
                        </div>
                        <p v-if="teamsStatus.message" class="source-message">{{ teamsStatus.message }}</p>
                    </div>
                    <div v-if="!recordingId && selected?.is_teams" class="source">
                        <button class="secondary" type="button" @click="appPage = 'teams'">Reconnect Teams capture</button>
                    </div>
                </section>
                <section v-else class="sources" aria-label="Capture sources">
                    <div v-for="source in sources" :key="source" class="source" :class="source">
                        <div class="source-row">
                            <span class="source-title">{{ sourceName[source] }}</span>
                            <span
                                class="source-state"
                                :class="{
                                    active: liveStates.has(captureStatus[source].state),
                                    warning: captureStatus[source].state === 'warning' || failureStates.has(captureStatus[source].state),
                                }"
                                role="status"
                            >
                                <span class="status-dot" aria-hidden="true"></span>{{ statusLabel(captureStatus[source]) }}
                            </span>
                        </div>
                        <p v-if="captureStatus[source].message" class="source-message">{{ captureStatus[source].message }}</p>
                    </div>
                </section>

                <header class="transcript-heading">
                    <div>
                        <h1>{{ isRecordingHere ? 'Live transcript' : (selected?.title || 'Transcript') }}</h1>
                        <p v-if="selected">
                            <time :datetime="selected.created_at">{{ displayDate(selected.created_at) }}</time>
                            <span v-if="selected.status === 'interrupted'" class="recovery-note">Interrupted</span>
                        </p>
                    </div>
                    <p v-if="visibleTurns.length" class="turn-count">
                        {{ visibleTurns.length }} saved {{ visibleTurns.length === 1 ? 'turn' : 'turns' }}
                    </p>
                </header>

                <div class="meeting-tabs" aria-label="Conversation view">
                    <button class="secondary" type="button" :aria-pressed="meetingView === 'transcript'" @click="meetingView = 'transcript'">Transcript</button>
                    <button class="secondary" type="button" :aria-pressed="meetingView === 'coach'" @click="meetingView = 'coach'">Coaching</button>
                    <button class="secondary" type="button" :aria-pressed="meetingView === 'details'" @click="meetingView = 'details'">Details</button>
                </div>
                <p v-if="isRecordingHere && coachStatus" class="source-message" role="status">{{ coachStatus }}</p>
                <CoachPanel
                    v-show="meetingView === 'coach'"
                    :conversation-id="selectedId"
                    :template-id="isRecordingHere ? activeTemplate : liveTemplate"
                    :template-options="templateOptions"
                    :has-turns="visibleTurns.length > 0"
                    :recording="isRecordingHere"
                    @evidence="showEvidence"
                />
                <div v-if="meetingView === 'details'" class="conversation-details">
                    <Participants v-if="selected?.is_teams" :conversation-id="selectedId"
                        :refresh-key="visibleTurns.length" />
                    <HistoryDetails :conversation-id="selectedId" :recording="recordingId !== null"
                        @changed="loadHistory" @deleted="removeFromHistory" @templates-imported="loadTemplates" />
                </div>
                <section v-show="meetingView === 'transcript'" ref="transcript" class="transcript" aria-label="Saved transcript turns">
                    <ol v-if="visibleTurns.length" class="turn-list" aria-live="polite" aria-relevant="additions">
                        <li v-for="turn in visibleTurns" :id="`turn-${turn.id}`" :key="turn.id" class="turn">
                            <span class="turn-source" :class="turn.source">{{ turn.speaker || sourceName[turn.source] }}</span>
                            <p>{{ turn.text }}</p>
                        </li>
                    </ol>
                    <div v-else class="empty-transcript">
                        <p v-if="loadingHistory || openingId !== null">Loading transcript…</p>
                        <p v-else-if="isRecordingHere">Waiting for the first saved turn.</p>
                        <p v-else-if="selected">This call has no saved transcript turns.</p>
                        <p v-else>Start a call to see its transcript here.</p>
                    </div>
                </section>
            </main>
        </div>
    </div>
</template>

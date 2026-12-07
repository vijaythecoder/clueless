<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { onMounted, ref, watch } from 'vue';

import { getAppearance, setAppearance, type Appearance } from '../appearance';
import { defaultMeetingName, getMeetingName, meetingNameLimit, setMeetingName } from '../meetingName';
import type { SettingsSection } from '../types';
import { message } from '../util';
import Connections from './settings/Connections.vue';

const props = defineProps<{ section: SettingsSection }>();

const current = ref<SettingsSection>(props.section);
watch(
    () => props.section,
    (value) => (current.value = value),
);

const sections: { id: SettingsSection; label: string }[] = [
    { id: 'general', label: 'General' },
    { id: 'openai', label: 'OpenAI' },
    { id: 'connections', label: 'Connections' },
    { id: 'privacy', label: 'Privacy' },
    { id: 'appearance', label: 'Appearance' },
];

// General — import from Clueless 1
interface ImportResult {
    sources: number;
    conversations: number;
    turns: number;
    insights: number;
    templates: number;
}
const importing = ref(false);
const imported = ref<ImportResult | null>(null);
const importError = ref('');

async function importHistory() {
    importing.value = true;
    importError.value = '';
    try {
        imported.value = await invoke<ImportResult>('import_legacy_history');
    } catch (cause) {
        importError.value = message(cause);
    } finally {
        importing.value = false;
    }
}

// General — name in meetings
const meetingName = ref(getMeetingName());
watch(meetingName, (value) => setMeetingName(value));

// OpenAI
type KeySource = 'keychain' | 'environment' | 'missing';
const keySource = ref<KeySource | null>(null);
const key = ref('');
const keyBusy = ref(false);
const keyError = ref('');
const keyNote = ref('');

async function saveKey() {
    keyBusy.value = true;
    keyError.value = '';
    keyNote.value = '';
    try {
        keySource.value = (await invoke<{ source: KeySource }>('save_openai_key', { key: key.value.trim() })).source;
        key.value = '';
        keyNote.value = 'Key checked and saved to Keychain.';
    } catch (cause) {
        keyError.value = message(cause);
    } finally {
        keyBusy.value = false;
    }
}

async function removeKey() {
    keyBusy.value = true;
    keyError.value = '';
    keyNote.value = '';
    try {
        keySource.value = (await invoke<{ source: KeySource }>('remove_openai_key')).source;
        keyNote.value = 'Key removed from Keychain.';
    } catch (cause) {
        keyError.value = message(cause);
    } finally {
        keyBusy.value = false;
    }
}

// Privacy — screen share
const shareVisible = ref(false);
const shareError = ref('');

async function setShare(input: HTMLInputElement) {
    shareError.value = '';
    try {
        shareVisible.value = (await invoke<{ visible: boolean }>('set_screen_share', { visible: input.checked })).visible;
    } catch (cause) {
        shareError.value = message(cause);
    } finally {
        // When saving fails the value doesn't change, so Vue won't reset the switch.
        input.checked = shareVisible.value;
    }
}

// Appearance
const appearance = ref<Appearance>(getAppearance());
watch(appearance, (value) => void setAppearance(value).catch(() => {}));

onMounted(async () => {
    shareVisible.value = (await invoke<{ visible: boolean }>('screen_share')).visible;
    try {
        keySource.value = (await invoke<{ source: KeySource }>('openai_key_status')).source;
    } catch (cause) {
        keyError.value = message(cause);
    }
});
</script>

<template>
    <div class="page split">
        <nav class="side settings-nav" aria-label="Settings sections">
            <button
                v-for="item in sections"
                :key="item.id"
                type="button"
                :class="['sidelink', { on: current === item.id }]"
                :aria-current="current === item.id ? 'page' : undefined"
                @click="current = item.id"
            >
                {{ item.label }}
            </button>
        </nav>

        <main v-if="current === 'general'" class="body">
            <div>
                <h1 class="h1">General</h1>
                <p class="lede">Clueless runs on this Mac. Calls, playbooks and notes are stored locally.</p>
            </div>
            <section aria-label="Name in meetings">
                <label for="meeting-name" class="h2 tight block">Name in meetings</label>
                <p class="sub">When Clueless joins a meeting by link, other people see it under this name.</p>
                <input
                    id="meeting-name"
                    v-model="meetingName"
                    class="input name"
                    type="text"
                    :maxlength="meetingNameLimit"
                    :placeholder="defaultMeetingName"
                    autocomplete="off"
                />
                <p class="hint">Leave it blank to use “{{ defaultMeetingName }}”. Applies to the next meeting you join.</p>
            </section>
            <section aria-label="Import">
                <h2 class="h2 tight">Bring over your old calls</h2>
                <p class="sub">
                    Imports calls, transcripts and templates from Clueless 1 on this Mac. Templates become playbooks. Running it again skips what’s
                    already here.
                </p>
                <div class="actions">
                    <button type="button" class="primary" :disabled="importing" @click="importHistory">
                        {{ importing ? 'Importing…' : 'Import from Clueless 1' }}
                    </button>
                </div>
                <p v-if="imported" class="hint">
                    {{
                        imported.sources
                            ? `Imported ${imported.conversations} calls, ${imported.turns} lines and ${imported.templates} playbooks.`
                            : 'No Clueless 1 data was found on this Mac.'
                    }}
                </p>
                <p v-if="importError" class="err">{{ importError }}</p>
            </section>
        </main>

        <main v-else-if="current === 'openai'" class="body">
            <div>
                <h1 class="h1">OpenAI</h1>
                <p class="lede">Clueless uses your OpenAI key for transcription, live suggestions and call reviews.</p>
            </div>
            <section aria-label="API key" class="form">
                <p class="state">
                    <template v-if="keySource === 'keychain'">A key is saved in your macOS Keychain.</template>
                    <template v-else-if="keySource === 'environment'">Using <code>OPENAI_API_KEY</code> from the environment.</template>
                    <template v-else-if="keySource === 'missing'">No key yet. Add one to start calls.</template>
                    <template v-else>Checking…</template>
                </p>
                <div>
                    <label for="openai-key" class="label">{{ keySource === 'keychain' ? 'Replace the key' : 'API key' }}</label>
                    <input id="openai-key" v-model="key" class="input" type="password" autocomplete="off" placeholder="sk-…" />
                    <p class="hint">Checked with OpenAI, then kept in Keychain. It never leaves this Mac otherwise.</p>
                </div>
                <div class="actions">
                    <button type="button" class="primary" :disabled="keyBusy || key.trim().length < 20" @click="saveKey">
                        {{ keyBusy ? 'Checking…' : 'Save key' }}
                    </button>
                    <button v-if="keySource === 'keychain'" type="button" class="text" :disabled="keyBusy" @click="removeKey">Remove key</button>
                </div>
                <p v-if="keyNote" class="hint">{{ keyNote }}</p>
                <p v-if="keyError" class="err">{{ keyError }}</p>
            </section>
        </main>

        <Connections v-else-if="current === 'connections'" />

        <main v-else-if="current === 'privacy'" class="body">
            <div>
                <h1 class="h1">Privacy</h1>
                <p class="lede">What Clueless keeps, and where.</p>
            </div>
            <section class="facts" aria-label="What Clueless stores">
                <div class="kv"><span>Audio</span><span>Streamed to OpenAI for transcription and never saved.</span></div>
                <div class="kv"><span>Transcripts</span><span>Stored on this Mac in a local SQLite database.</span></div>
                <div class="kv"><span>Notes and reviews</span><span>Stored on this Mac with the call.</span></div>
                <div class="kv"><span>Keys and tokens</span><span>Kept in your macOS Keychain.</span></div>
                <div class="kv">
                    <span>Screen share</span>
                    <span class="share">
                        <span>
                            {{
                                shareVisible
                                    ? 'Clueless shows when you share your screen.'
                                    : 'Clueless windows are hidden from screen sharing, so only you see your coaching.'
                            }}
                        </span>
                        <input
                            type="checkbox"
                            class="switch"
                            :checked="shareVisible"
                            aria-label="Show Clueless when I share my screen"
                            @change="setShare($event.target as HTMLInputElement)"
                        />
                    </span>
                </div>
                <p v-if="shareError" class="err">{{ shareError }}</p>
                <div class="kv last">
                    <span>Connections</span
                    ><span>Read-only tools run during calls. Tools that make changes only run after a call, when you confirm them.</span>
                </div>
            </section>
        </main>

        <main v-else class="body">
            <div>
                <h1 class="h1">Appearance</h1>
                <p class="lede">Match your Mac, or pick a side.</p>
            </div>
            <fieldset class="modes">
                <legend class="label">Theme</legend>
                <label class="check"><input v-model="appearance" type="radio" value="system" /><span>System</span></label>
                <label class="check"><input v-model="appearance" type="radio" value="light" /><span>Light</span></label>
                <label class="check"><input v-model="appearance" type="radio" value="dark" /><span>Dark</span></label>
            </fieldset>
        </main>
    </div>
</template>

<style scoped>
.share {
    display: flex;
    gap: 16px;
    align-items: center;
    justify-content: space-between;
}
.settings-nav {
    flex-basis: 180px;
    display: flex;
    flex-direction: column;
}
.sidelink {
    display: block;
    padding: 7px 0;
    border: 0;
    background: transparent;
    text-align: left;
    font-size: 14px;
    color: var(--t2);
    cursor: pointer;
}
.sidelink:hover {
    color: var(--t1);
}
.sidelink.on {
    color: var(--t1);
    font-weight: 500;
}
.sub {
    margin: 6px 0 18px;
    font-size: 13px;
    line-height: 1.55;
    color: var(--t3);
}
.block {
    display: block;
}
.name {
    max-width: 320px;
}
.form {
    display: flex;
    flex-direction: column;
    gap: 20px;
}
.state {
    font-size: 15px;
    color: var(--t2);
}
code {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
}
.actions {
    display: flex;
    gap: 6px;
    align-items: center;
}
.kv.last {
    border-bottom: 1px solid var(--line);
}
.facts .kv {
    grid-template-columns: 160px minmax(0, 1fr);
}
.modes {
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-direction: column;
    gap: 12px;
}
.modes legend {
    margin-bottom: 12px;
}
</style>

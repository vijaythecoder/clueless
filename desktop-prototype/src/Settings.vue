<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, ref } from 'vue';
import { getAppearance, setAppearance, type Appearance } from './appearance';

interface KeyStatus {
    source: 'keychain' | 'environment' | 'missing';
}

const choices: { value: Appearance; label: string }[] = [
    { value: 'system', label: 'System' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
];
const appearance = ref(getAppearance());
const appearanceError = ref('');
const key = ref('');
const status = ref<KeyStatus | null>(null);
const busy = ref<'load' | 'save' | 'remove' | null>('load');
const error = ref('');
const notification = ref('');
const statusText = computed(() => {
    switch (status.value?.source) {
        case 'keychain':
            return 'Using the key saved in macOS Keychain.';
        case 'environment':
            return 'Using the OPENAI_API_KEY environment variable.';
        case 'missing':
            return 'Add a key to start transcribing calls.';
        default:
            return '';
    }
});

async function loadStatus(): Promise<void> {
    try {
        status.value = await invoke<KeyStatus>('openai_key_status');
    } catch (cause) {
        error.value = String(cause);
    } finally {
        busy.value = null;
    }
}

async function updateKey(action: 'save' | 'remove'): Promise<void> {
    if (busy.value) return;
    busy.value = action;
    error.value = '';
    notification.value = '';

    try {
        status.value = action === 'save'
            ? await invoke<KeyStatus>('save_openai_key', { key: key.value })
            : await invoke<KeyStatus>('remove_openai_key');
        key.value = '';
        notification.value = action === 'save' ? 'OpenAI key saved.' : 'Saved OpenAI key removed.';
    } catch (cause) {
        error.value = String(cause);
    } finally {
        busy.value = null;
    }
}

async function updateAppearance(value: Appearance): Promise<void> {
    appearanceError.value = '';
    try {
        await setAppearance(value);
    } catch {
        appearanceError.value = 'Could not apply the desktop theme.';
    } finally {
        appearance.value = getAppearance();
    }
}

onMounted(loadStatus);
</script>

<template>
    <section class="settings-panel" aria-labelledby="settings-title">
        <h1 id="settings-title">Settings</h1>

        <section class="settings-card" aria-labelledby="openai-key-title">
            <h2 id="openai-key-title">OpenAI API key</h2>
            <p role="status">{{ busy === 'load' ? 'Checking key status…' : statusText }}</p>
            <form @submit.prevent="updateKey('save')">
                <label for="openai-key">New key</label>
                <input
                    id="openai-key"
                    v-model="key"
                    type="password"
                    required
                    minlength="20"
                    maxlength="4096"
                    autocomplete="off"
                    spellcheck="false"
                />
                <div class="settings-actions">
                    <button class="action primary" type="submit" :disabled="busy !== null">
                        {{ busy === 'save' ? 'Checking key…' : 'Save key' }}
                    </button>
                    <button
                        v-if="status?.source === 'keychain'"
                        class="action danger"
                        type="button"
                        :disabled="busy !== null"
                        @click="updateKey('remove')"
                    >
                        {{ busy === 'remove' ? 'Removing…' : 'Remove saved key' }}
                    </button>
                </div>
            </form>
            <p v-if="notification" role="status">{{ notification }}</p>
            <p v-if="error" class="settings-error" role="alert">{{ error }}</p>
        </section>

        <section class="settings-card" aria-labelledby="appearance-title">
            <h2 id="appearance-title">Appearance</h2>
            <div class="settings-options" role="group" aria-label="Appearance">
                <button
                    v-for="choice in choices"
                    :key="choice.value"
                    type="button"
                    :aria-pressed="appearance === choice.value"
                    @click="updateAppearance(choice.value)"
                >
                    {{ choice.label }}
                </button>
            </div>
            <p v-if="appearanceError" class="settings-error" role="alert">{{ appearanceError }}</p>
        </section>
    </section>
</template>

<style scoped>
.settings-panel { padding: 24px; max-width: 680px; min-width: 0; }
.settings-panel h1 { margin: 0 0 20px; font-size: 26px; }
.settings-card { background: var(--surface); border: 1px solid var(--border); border-radius: 8px; padding: 20px; }
.settings-card + .settings-card { margin-top: 16px; }
.settings-card h2 { margin: 0 0 11px; font-size: 16px; }
.settings-card p { margin: 8px 0 0; color: var(--muted); line-height: 1.5; }
.settings-card form { display: grid; gap: 8px; margin-top: 15px; }
.settings-card input, .settings-options button { font: inherit; color: inherit; background: var(--sidebar); border: 1px solid var(--border); border-radius: 6px; padding: 9px 11px; }
.settings-actions, .settings-options { display: flex; flex-wrap: wrap; gap: 8px; }
.settings-actions { margin-top: 4px; }
.settings-options button { cursor: pointer; }
.settings-options button[aria-pressed='true'] { border-color: var(--accent); color: var(--accent); }
.settings-card .settings-error { color: var(--recording); }
</style>

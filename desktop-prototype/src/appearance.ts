import { getCurrentWindow } from '@tauri-apps/api/window';
import './appearance.css';

export type Appearance = 'system' | 'light' | 'dark';

const storageKey = 'clueless-appearance';

export function getAppearance(): Appearance {
    try {
        const saved = localStorage.getItem(storageKey);
        return saved === 'light' || saved === 'dark' ? saved : 'system';
    } catch {
        return 'system';
    }
}

function applyAppearance(appearance: Appearance): Promise<void> {
    document.documentElement.dataset.appearance = appearance;
    return getCurrentWindow().setTheme(appearance === 'system' ? null : appearance);
}

export function initializeAppearance(): void {
    void applyAppearance(getAppearance()).catch(() => {});
}

export async function setAppearance(appearance: Appearance): Promise<void> {
    localStorage.setItem(storageKey, appearance);
    await applyAppearance(appearance);
}

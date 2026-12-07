// The name other people see when Clueless joins a meeting by link.

export const defaultMeetingName = 'Clueless';
export const meetingNameLimit = 100;

const storageKey = 'clueless-meeting-name';

export function getMeetingName(): string {
    try {
        return localStorage.getItem(storageKey)?.trim() ?? '';
    } catch {
        return '';
    }
}

export function setMeetingName(name: string): void {
    try {
        const value = name.trim();
        if (value) localStorage.setItem(storageKey, value);
        else localStorage.removeItem(storageKey);
    } catch {
        // Storage is optional; the default name is used instead.
    }
}

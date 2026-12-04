import { reactive } from 'vue';

import type { Conversation, FactKind, Turn } from './types';

export const kindLabels: Record<FactKind, string> = {
    pain: 'Pain',
    cost: 'Cost',
    deadline: 'Deadline',
    decision: 'Decision maker',
    team: 'Team',
    commitment: 'Commitment',
};

/** Calls that ended in this session and are waiting for their post-call review. */
export const reviewing = reactive(new Set<number>());

export function message(error: unknown): string {
    if (typeof error === 'string') return error;
    if (error instanceof Error) return error.message;
    return 'Something went wrong';
}

/** Parse SQLite timestamps ("2026-12-01 14:00:00" or ISO with Z) as UTC. */
export function parseTime(value: string | null | undefined): number | null {
    if (!value) return null;
    let text = value.trim();
    if (/^\d{4}-\d{2}-\d{2} \d/.test(text)) text = text.replace(' ', 'T');
    if (!/[zZ]|[+-]\d{2}:?\d{2}$/.test(text)) text += 'Z';
    const time = Date.parse(text);
    return Number.isNaN(time) ? null : time;
}

export function clock(milliseconds: number): string {
    const total = Math.max(0, Math.floor(milliseconds / 1000));
    const hours = Math.floor(total / 3600);
    const minutes = Math.floor((total % 3600) / 60);
    const seconds = total % 60;
    const mm = String(minutes).padStart(2, '0');
    const ss = String(seconds).padStart(2, '0');
    return hours ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** Offset of a turn from the start of its call, as mm:ss. */
export function offset(turn: Turn | undefined, start: string | null | undefined): string {
    const at = parseTime(turn?.created_at);
    const from = parseTime(start);
    if (at === null || from === null) return '';
    return clock(at - from);
}

export function day(value: string | null | undefined): string {
    const time = parseTime(value);
    if (time === null) return '';
    const date = new Date(time);
    const today = new Date();
    const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const days = Math.round((startOf(today) - startOf(date)) / 86_400_000);
    const hour = date.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
    let label: string;
    if (days === 0) label = 'Today';
    else if (days === 1) label = 'Yesterday';
    else if (days === -1) label = 'Tomorrow';
    else if (days > 1 && days < 7) label = date.toLocaleDateString(undefined, { weekday: 'short' });
    else
        label = date.toLocaleDateString(undefined, {
            month: 'short',
            day: 'numeric',
            ...(date.getFullYear() === today.getFullYear() ? {} : { year: 'numeric' }),
        });
    return `${label}, ${hour}`;
}

export function duration(call: Conversation): string {
    if (call.status === 'recording') return 'Live now';
    const start = parseTime(call.created_at);
    const end = parseTime(call.ended_at);
    if (start === null || end === null) return '';
    const minutes = Math.round((end - start) / 60_000);
    if (minutes < 1) return 'under 1 min';
    if (minutes < 60) return `${minutes} min`;
    return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

export function callTitle(call: Pick<Conversation, 'title'> | null | undefined, fallback = 'Untitled call'): string {
    return call?.title?.trim() || fallback;
}

export function firstName(name: string): string {
    return name.trim().split(/\s+/)[0] || name;
}

export function speakerName(turn: Turn, people: string[] = []): string {
    if (turn.source === 'mic') return 'You';
    if (turn.speaker?.trim()) return turn.speaker.trim();
    return people.length === 1 ? firstName(people[0]) : 'Them';
}

/** Share of words spoken by "You" vs everyone else. */
export function talkTime(turns: Turn[]): { you: number; them: number } | null {
    let you = 0;
    let them = 0;
    for (const turn of turns) {
        const words = turn.text.trim().split(/\s+/).filter(Boolean).length;
        if (turn.source === 'mic') you += words;
        else them += words;
    }
    const total = you + them;
    if (!total) return null;
    const share = Math.round((you / total) * 100);
    return { you: share, them: 100 - share };
}

/** Longest uninterrupted stretch by "You", estimated at 150 words a minute. */
export function longestStretch(turns: Turn[]): number {
    let longest = 0;
    let current = 0;
    for (const turn of turns) {
        if (turn.source === 'mic') {
            current += turn.text.trim().split(/\s+/).filter(Boolean).length;
            longest = Math.max(longest, current);
        } else {
            current = 0;
        }
    }
    return Math.round((longest / 150) * 60);
}

export function seconds(value: number): string {
    if (value < 60) return `${value} s`;
    const minutes = Math.floor(value / 60);
    const rest = value % 60;
    return rest ? `${minutes} min ${rest} s` : `${minutes} min`;
}

/** Split a sentence around its key phrase so the phrase can be underlined. */
export function split(text: string, key: string | null | undefined): { before: string; key: string; after: string } {
    if (key) {
        const at = text.indexOf(key);
        if (at >= 0) return { before: text.slice(0, at), key, after: text.slice(at + key.length) };
    }
    return { before: text, key: '', after: '' };
}

export function quoted(text: string): string {
    const trimmed = text.trim();
    if (/^["“'‘]/.test(trimmed)) return trimmed;
    return `“${trimmed}”`;
}

export function host(url: string): string {
    try {
        const parsed = new URL(url);
        return (parsed.host + parsed.pathname).replace(/\/$/, '');
    } catch {
        return url;
    }
}

export function debounce<T extends unknown[]>(run: (...args: T) => void, wait: number) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const debounced = (...args: T) => {
        clearTimeout(timer);
        timer = setTimeout(() => run(...args), wait);
    };
    debounced.flush = (...args: T) => {
        clearTimeout(timer);
        run(...args);
    };
    debounced.cancel = () => clearTimeout(timer);
    return debounced;
}

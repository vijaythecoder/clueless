import { useRealtimeTranscriptionSession } from '@/composables/useRealtimeTranscriptionSession';
import { openRealtimeSocket } from '@/services/realtimeSocket';
import axios from 'axios';
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('axios', () => ({
    default: {
        post: vi.fn(),
    },
}));
vi.mock('@/services/realtimeSocket', () => ({
    openRealtimeSocket: vi.fn(),
}));

class FakeWebSocket extends EventTarget {
    static OPEN = 1;
    readyState = FakeWebSocket.OPEN;
    bufferedAmount = 0;
    sent: string[] = [];

    send(payload: string) {
        this.sent.push(payload);
    }

    close() {
        this.readyState = 3;
        this.dispatchEvent(new Event('close'));
    }

    emit(payload: Record<string, unknown>) {
        this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(payload) }));
    }
}

describe('useRealtimeTranscriptionSession', () => {
    beforeEach(() => {
        vi.stubGlobal('WebSocket', FakeWebSocket);
        vi.mocked(axios.post).mockResolvedValue({
            data: { clientSecret: 'ek_test' },
        });
    });

    it('sends queued audio in order when the socket becomes writable before the next flush', async () => {
        const socket = new FakeWebSocket();
        vi.mocked(openRealtimeSocket).mockImplementation(async () => {
            globalThis.setTimeout(() => socket.emit({ type: 'session.created', session: { id: 'session-1' } }), 0);
            return socket as unknown as WebSocket;
        });
        const session = useRealtimeTranscriptionSession({
            purpose: 'salesperson_transcription',
            speaker: 'salesperson',
            onDelta: vi.fn(),
            onCompleted: vi.fn(),
            onError: vi.fn(),
        });

        await session.connect();
        session.appendPcm16('first');
        socket.bufferedAmount = 1_000_000;
        session.appendPcm16('second');
        session.appendPcm16('third');
        socket.bufferedAmount = 0;
        session.appendPcm16('fourth');
        const committed = session.commit();
        session.disconnect();

        expect(committed).toBe(true);
        expect(socket.sent.map((payload) => JSON.parse(payload))).toEqual([
            { type: 'input_audio_buffer.append', audio: 'first' },
            { type: 'input_audio_buffer.append', audio: 'second' },
            { type: 'input_audio_buffer.append', audio: 'third' },
            { type: 'input_audio_buffer.append', audio: 'fourth' },
            { type: 'input_audio_buffer.commit' },
        ]);
    });

    it('waits for every outstanding item and handles out-of-order completions', async () => {
        const socket = new FakeWebSocket();
        vi.mocked(openRealtimeSocket).mockImplementation(async () => {
            globalThis.setTimeout(() => socket.emit({ type: 'session.created', session: { id: 'session-1' } }), 0);
            return socket as unknown as WebSocket;
        });
        const completed: string[] = [];
        const session = useRealtimeTranscriptionSession({
            purpose: 'salesperson_transcription',
            speaker: 'salesperson',
            onDelta: vi.fn(),
            onCompleted: (itemId) => completed.push(itemId),
            onError: vi.fn(),
        });

        await session.connect();
        session.appendPcm16('first');
        expect(session.commit()).toBe(true);
        session.appendPcm16('second');
        expect(session.commit()).toBe(true);

        let drained = false;
        const draining = session.commitAndWait(1_000).then((result) => {
            drained = result;
        });
        await Promise.resolve();
        expect(drained).toBe(false);

        socket.emit({ type: 'input_audio_buffer.committed', item_id: 'item-1' });
        socket.emit({ type: 'input_audio_buffer.committed', item_id: 'item-2' });
        socket.emit({
            type: 'conversation.item.input_audio_transcription.completed',
            item_id: 'item-2',
            transcript: 'Second',
        });
        expect(drained).toBe(false);
        socket.emit({
            type: 'conversation.item.input_audio_transcription.completed',
            item_id: 'item-1',
            transcript: 'First',
        });

        await draining;
        expect(drained).toBe(true);
        expect(completed).toEqual(['item-2', 'item-1']);
        session.disconnect();
    });

    it('clears a sub-100ms audio tail instead of committing an invalid buffer', async () => {
        const socket = new FakeWebSocket();
        vi.mocked(openRealtimeSocket).mockImplementation(async () => {
            globalThis.setTimeout(() => socket.emit({ type: 'session.created', session: { id: 'session-1' } }), 0);
            return socket as unknown as WebSocket;
        });
        const session = useRealtimeTranscriptionSession({
            purpose: 'salesperson_transcription',
            speaker: 'salesperson',
            onDelta: vi.fn(),
            onCompleted: vi.fn(),
            onError: vi.fn(),
        });

        await session.connect();
        session.appendPcm16(btoa('\0'.repeat(3_840)));

        await expect(session.commitAndWait()).resolves.toBe(true);
        expect(socket.sent.map((payload) => JSON.parse(payload).type)).toEqual(['input_audio_buffer.append', 'input_audio_buffer.clear']);
        session.disconnect();
    });

    it('ignores finalized turns from a retired socket after the next connection starts', async () => {
        const retired = new FakeWebSocket();
        const current = new FakeWebSocket();
        vi.mocked(openRealtimeSocket).mockImplementationOnce(async () => {
            globalThis.setTimeout(() => retired.emit({ type: 'session.created', session: { id: 'old' } }), 0);
            return retired as unknown as WebSocket;
        });
        vi.mocked(openRealtimeSocket).mockImplementationOnce(async () => {
            globalThis.setTimeout(() => current.emit({ type: 'session.created', session: { id: 'new' } }), 0);
            return current as unknown as WebSocket;
        });
        const onCompleted = vi.fn();
        const session = useRealtimeTranscriptionSession({
            purpose: 'salesperson_transcription',
            speaker: 'salesperson',
            onDelta: vi.fn(),
            onCompleted,
            onError: vi.fn(),
        });

        await session.connect();
        session.disconnect();
        await session.connect();
        const completion = { type: 'conversation.item.input_audio_transcription.completed', transcript: 'Final words' };
        retired.emit({ ...completion, item_id: 'old-item' });
        current.emit({ ...completion, item_id: 'new-item' });

        expect(onCompleted.mock.calls).toEqual([['new-item', 'Final words']]);
        session.disconnect();
    });
});

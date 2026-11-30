import {
    LocalTranscriptOutbox,
    type LocalFinalTranscript,
    type LocalTranscriptJournal,
    type PendingLocalTranscript,
} from '@/services/localTranscriptOutbox';
import { describe, expect, it, vi } from 'vitest';

function journalOn(disk = new Map<string, PendingLocalTranscript>()) {
    return {
        append: vi.fn(async (sessionId: number, transcript: LocalFinalTranscript) => {
            const id = crypto.randomUUID();
            disk.set(id, { id, sessionId, transcript });
        }),
        list: vi.fn(async () => [...disk.values()]),
        acknowledge: vi.fn(async (ids: string[]) => {
            ids.forEach((id) => disk.delete(id));
        }),
    } satisfies LocalTranscriptJournal;
}

function turn(itemId: string, speaker: LocalFinalTranscript['speaker'] = 'customer'): LocalFinalTranscript {
    return {
        speaker,
        source_stream: speaker,
        text: `Final words for ${itemId}`,
        spoken_at: 1_789_000_000_000,
        openai_item_id: itemId,
        status: 'final',
        group_id: `${speaker}-${itemId}`,
    };
}

describe('LocalTranscriptOutbox', () => {
    it('journals finalized turns before sending and replays them to their original conversations on restart', async () => {
        const disk = new Map<string, PendingLocalTranscript>();
        const save = vi.fn(async () => {});
        const first = turn('a');
        const second = turn('b', 'salesperson');
        const original = new LocalTranscriptOutbox(journalOn(disk), save);

        await Promise.all([original.record(7, first), original.record(9, second)]);
        expect(disk.size).toBe(2);
        expect(save).not.toHaveBeenCalled();

        const restarted = new LocalTranscriptOutbox(journalOn(disk), save);
        expect(await restarted.replay()).toBe(2);
        expect(save.mock.calls).toEqual([
            [7, [first]],
            [9, [second]],
        ]);
        expect(disk.size).toBe(0);
        expect(await restarted.replay()).toBe(0);
        expect(save).toHaveBeenCalledTimes(2);
    });

    it('replays the exact same identity after a history write succeeds but its acknowledgement is lost', async () => {
        const disk = new Map<string, PendingLocalTranscript>();
        const journal = journalOn(disk);
        const savedTurns = new Map<string, LocalFinalTranscript>();
        const save = vi.fn(async (sessionId: number, transcripts: LocalFinalTranscript[]) => {
            for (const transcript of transcripts) {
                savedTurns.set(JSON.stringify([sessionId, transcript.source_stream, transcript.openai_item_id]), transcript);
            }
        });
        const transcript = turn('same-item');
        const original = new LocalTranscriptOutbox(journal, save);
        journal.acknowledge.mockRejectedValueOnce(new Error('App interrupted before removing the journal entry'));

        await original.record(7, transcript);
        await expect(original.flush(7)).rejects.toThrow();
        expect(savedTurns.size).toBe(1);
        expect(disk.size).toBe(1);

        const restarted = new LocalTranscriptOutbox(journalOn(disk), save);
        expect(await restarted.replay()).toBe(1);
        expect(savedTurns.size).toBe(1);
        expect(save.mock.calls).toEqual([
            [7, [transcript]],
            [7, [transcript]],
        ]);
        expect(disk.size).toBe(0);
    });

    it('keeps a failed conversation on disk and still recovers other conversations', async () => {
        const journal = journalOn();
        const save = vi.fn(async (sessionId: number) => {
            if (sessionId === 7) throw new Error('History write failed');
        });
        const outbox = new LocalTranscriptOutbox(journal, save);
        await outbox.record(7, turn('a'));
        await outbox.record(9, turn('b'));

        await expect(outbox.replay()).rejects.toThrow('Some pending Local transcripts');
        expect(save).toHaveBeenCalledTimes(2);
        expect(await journal.list()).toEqual([expect.objectContaining({ sessionId: 7, transcript: turn('a') })]);
        expect(await outbox.flush(9, true)).toBe(0);
    });

    it('waits for a pending journal write and saves a late turn during final call shutdown', async () => {
        const journal = journalOn();
        const saveStarted = Promise.withResolvers<void>();
        const resumeSave = Promise.withResolvers<void>();
        const save = vi
            .fn(async () => {})
            .mockImplementationOnce(async () => {
                saveStarted.resolve();
                await resumeSave.promise;
            });
        const outbox = new LocalTranscriptOutbox(journal, save);
        const first = turn('first');
        const late = turn('late');
        await outbox.record(7, first);
        const periodicFlush = outbox.flush(7);
        await saveStarted.promise;

        const resumeDiskWrite = Promise.withResolvers<void>();
        const append = journal.append.getMockImplementation()!;
        journal.append.mockImplementationOnce(async (...args) => {
            await resumeDiskWrite.promise;
            await append(...args);
        });
        const lateWrite = outbox.record(7, late);
        const finalFlush = outbox.flush(7, true);
        resumeSave.resolve();
        expect(await periodicFlush).toBe(1);
        expect(save).toHaveBeenCalledTimes(1);

        resumeDiskWrite.resolve();
        await lateWrite;
        expect(await finalFlush).toBe(1);
        expect(save.mock.calls).toEqual([
            [7, [first]],
            [7, [late]],
        ]);
        expect(await journal.list()).toEqual([]);
    });

    it('retries an unsuccessful journal write and bounds the size of history requests', async () => {
        const journal = journalOn();
        const save = vi.fn<(sessionId: number, transcripts: LocalFinalTranscript[]) => Promise<void>>(async () => {});
        const outbox = new LocalTranscriptOutbox(journal, save);
        journal.append.mockRejectedValueOnce(new Error('Disk is temporarily unwritable'));
        const transcripts = Array.from({ length: 205 }, (_, index) => turn(`turn-${index + 1}`));

        await expect(outbox.record(7, transcripts[0])).rejects.toThrow('Disk is temporarily unwritable');
        await Promise.all(transcripts.slice(1).map((transcript) => outbox.record(7, transcript)));

        expect(await outbox.flush(7)).toBe(205);
        expect(save.mock.calls.map(([, batch]) => batch.length)).toEqual([100, 100, 5]);
        expect(save.mock.calls.flatMap(([, batch]) => batch)).toEqual(transcripts);
        expect(await journal.list()).toEqual([]);
    });
});

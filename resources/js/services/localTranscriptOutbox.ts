import { ReliableBatchQueue } from '@/services/reliableQueue';

type LocalSpeaker = 'salesperson' | 'customer';

export interface LocalFinalTranscript {
    speaker: LocalSpeaker;
    source_stream: LocalSpeaker;
    text: string;
    spoken_at: number;
    openai_item_id: string;
    status: 'final';
    group_id: string;
}

export interface PendingLocalTranscript {
    id: string;
    sessionId: number;
    transcript: LocalFinalTranscript;
}

export interface LocalTranscriptJournal {
    append: (sessionId: number, transcript: LocalFinalTranscript) => Promise<void>;
    list: () => Promise<PendingLocalTranscript[]>;
    acknowledge: (ids: string[]) => Promise<void>;
}

const TRANSCRIPT_BATCH_SIZE = 100;

export class LocalTranscriptOutbox {
    private readonly pendingWrites: ReliableBatchQueue<Omit<PendingLocalTranscript, 'id'>>;
    private readonly flushes = new Map<number, Promise<number>>();

    constructor(
        private readonly journal: LocalTranscriptJournal,
        private readonly save: (sessionId: number, transcripts: LocalFinalTranscript[]) => Promise<void>,
    ) {
        this.pendingWrites = new ReliableBatchQueue(([entry]) => journal.append(entry.sessionId, entry.transcript), 1);
    }

    record(sessionId: number, transcript: LocalFinalTranscript): Promise<void> {
        this.pendingWrites.push({ sessionId, transcript });
        return this.pendingWrites.flush();
    }

    async flush(sessionId: number, final = false): Promise<number> {
        if (final) {
            // A periodic flush may have taken its snapshot before the last transcription completed.
            await this.flushes.get(sessionId)?.catch(() => undefined);
        }

        return this.flushSession(sessionId, async () => {
            await this.pendingWrites.flush();
            return (await this.journal.list()).filter((entry) => entry.sessionId === sessionId);
        });
    }

    async replay(): Promise<number> {
        const entriesBySession = new Map<number, PendingLocalTranscript[]>();
        for (const entry of await this.journal.list()) {
            const entries = entriesBySession.get(entry.sessionId) ?? [];
            entries.push(entry);
            entriesBySession.set(entry.sessionId, entries);
        }

        let recovered = 0;
        let failed = false;
        for (const [sessionId, entries] of entriesBySession) {
            try {
                recovered += await this.flushSession(sessionId, async () => entries);
            } catch {
                failed = true;
            }
        }

        if (failed) throw new Error('Some pending Local transcripts could not be saved.');
        return recovered;
    }

    private flushSession(sessionId: number, load: () => Promise<PendingLocalTranscript[]>): Promise<number> {
        const inFlight = this.flushes.get(sessionId);
        if (inFlight) return inFlight;

        const flush = this.deliver(sessionId, load).finally(() => this.flushes.delete(sessionId));
        this.flushes.set(sessionId, flush);
        return flush;
    }

    private async deliver(sessionId: number, load: () => Promise<PendingLocalTranscript[]>): Promise<number> {
        const entries = await load();
        for (let offset = 0; offset < entries.length; offset += TRANSCRIPT_BATCH_SIZE) {
            const batch = entries.slice(offset, offset + TRANSCRIPT_BATCH_SIZE);
            await this.save(
                sessionId,
                batch.map((entry) => entry.transcript),
            );
            await this.journal.acknowledge(batch.map((entry) => entry.id));
        }

        return entries.length;
    }
}

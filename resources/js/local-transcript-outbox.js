import { randomUUID } from 'node:crypto';
import { mkdir, open, readdir, readFile, rename, rm } from 'node:fs/promises';
import { join } from 'node:path';

const journalId = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

function validatedTranscript(transcript) {
    if (!transcript || typeof transcript !== 'object') {
        throw new TypeError('A finalized Local transcript is required.');
    }

    const { speaker, source_stream, text, spoken_at, openai_item_id, status, group_id } = transcript;
    if (
        (speaker !== 'salesperson' && speaker !== 'customer') ||
        source_stream !== speaker ||
        typeof text !== 'string' ||
        !text.trim() ||
        text.length > 50_000 ||
        !Number.isSafeInteger(spoken_at) ||
        spoken_at < 0 ||
        typeof openai_item_id !== 'string' ||
        !openai_item_id.trim() ||
        openai_item_id.length > 255 ||
        status !== 'final' ||
        typeof group_id !== 'string' ||
        !group_id.trim() ||
        group_id.length > 255
    ) {
        throw new TypeError('Invalid finalized Local transcript.');
    }

    return { speaker, source_stream, text, spoken_at, openai_item_id, status, group_id };
}

function validateSessionId(id) {
    if (!Number.isSafeInteger(id) || id < 1) {
        throw new TypeError('A valid conversation session is required.');
    }
}

export function createLocalTranscriptOutbox(directory) {
    return {
        async append(sessionId, transcript) {
            validateSessionId(sessionId);
            const id = randomUUID();
            const record = { id, sessionId, transcript: validatedTranscript(transcript) };
            await mkdir(directory, { mode: 0o700, recursive: true });
            const temporary = join(directory, `${id}.tmp`);
            const file = await open(temporary, 'wx', 0o600);
            try {
                try {
                    await file.writeFile(JSON.stringify(record), 'utf8');
                    await file.sync();
                } finally {
                    await file.close();
                }
                await rename(temporary, join(directory, `${id}.json`));
            } catch (error) {
                await rm(temporary, { force: true });
                throw error;
            }
        },

        async list() {
            const entries = await readdir(directory, { withFileTypes: true }).catch((error) => {
                if (error.code === 'ENOENT') return [];
                throw error;
            });
            const records = [];
            for (const entry of entries) {
                const id = entry.name.slice(0, -5);
                if (!entry.isFile() || !entry.name.endsWith('.json') || !journalId.test(id)) continue;

                const payload = await readFile(join(directory, entry.name), 'utf8').catch((error) => {
                    if (error.code === 'ENOENT') return null;
                    throw error;
                });
                if (payload === null) continue;

                const record = JSON.parse(payload);
                if (record?.id !== id) {
                    throw new Error('The Local transcript journal contains an invalid record.');
                }
                validateSessionId(record.sessionId);
                records.push({ id, sessionId: record.sessionId, transcript: validatedTranscript(record.transcript) });
            }

            return records.sort((left, right) => left.transcript.spoken_at - right.transcript.spoken_at || left.id.localeCompare(right.id));
        },

        async acknowledge(ids) {
            if (!Array.isArray(ids) || ids.length > 500 || Array.from(ids).some((id) => typeof id !== 'string' || !journalId.test(id))) {
                throw new TypeError('Invalid Local transcript journal acknowledgement.');
            }

            for (const id of ids) {
                await rm(join(directory, `${id}.json`), { force: true });
            }
        },
    };
}

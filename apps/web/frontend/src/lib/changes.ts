import { onDestroy } from 'svelte';
import { writable, type Readable } from 'svelte/store';
import { ApiError, apiErrorFromPayload, apiResponse, clearApiCache } from './api';
import { relayTransportRevision } from './relayTransport';
import { workspacePageLocation } from './workspacePageLocation';

/** Topics are assigned by Core (`ChangeTopic`); this page never infers them. */
export type ChangeTopic =
    | 'conversations' | 'conversation_state' | 'activity' | 'models' | 'memory' | 'data_sources'
    | 'automations' | 'agents' | 'capabilities' | 'goals' | 'notifications' | 'devices' | 'channels'
    | 'permissions' | 'settings' | 'updates';

/** A conversation that works by itself, or waits for the person. */
export interface LiveChat { waiting: boolean; text: string }
type LiveChats = Readonly<Record<string, LiveChat>>;

interface ChangeSet { cursor: string; reset: boolean; topics: ChangeTopic[]; live: LiveChats }
interface Subscriber { topics: ReadonlySet<ChangeTopic>; notify: () => void }

const WAIT_MS = 20_000;
// Bursts, such as a running turn, are delivered together.
const SETTLE_MS = 300;
const HELD_RETRY_MS = 800;
// These follow a running turn. Catalogs cached by `api` do not depend on them.
const TURN_TOPICS: ReadonlySet<ChangeTopic> = new Set(['activity', 'conversation_state']);

const subscribers = new Set<Subscriber>();
let running: AbortController | undefined;
let cursor: string | undefined;
let transport: number | undefined;

const live = writable<LiveChats>({}, () => subscribeChanges([], () => {}));
/** What conversation lists mark on their rows, by conversation. Core finds and words it. */
export const liveChats: Readable<LiveChats> = { subscribe: live.subscribe };

const pause = (ms: number, signal: AbortSignal) => new Promise<void>(resolve => {
    const timer = setTimeout(done, ms);
    function done() {
        clearTimeout(timer);
        signal.removeEventListener('abort', done);
        resolve();
    }
    signal.addEventListener('abort', done, { once: true });
});

async function read(signal: AbortSignal): Promise<ChangeSet> {
    // Another Host has its own sequence.
    if (transport !== relayTransportRevision()) {
        const known = cursor !== undefined;
        cursor = undefined;
        transport = relayTransportRevision();
        const next = await request(signal);
        return known ? { ...next, reset: true } : next;
    }
    return request(signal);
}

async function request(signal: AbortSignal): Promise<ChangeSet> {
    const query = cursor === undefined ? '' : `?${new URLSearchParams({ cursor, wait_ms: String(WAIT_MS) })}`;
    const response = await apiResponse(`/api/changes${query}`, { signal, cache: 'no-store' });
    const body: unknown = await response.json().catch(() => null);
    if (!response.ok) throw apiErrorFromPayload(response.status, body);
    const set = body as Partial<ChangeSet> | null;
    if (typeof set?.cursor !== 'string' || !Array.isArray(set.topics)) throw new Error('Invalid change feed');
    // An older Host does not report it.
    return { cursor: set.cursor, reset: set.reset === true, topics: set.topics, live: set.live ?? {} };
}

function deliver(change: ChangeSet) {
    if (!change.reset && !change.topics.length) return;
    // Reads that began before this commit must not answer the refresh below.
    clearApiCache(!change.reset && change.topics.every(topic => TURN_TOPICS.has(topic)));
    for (const subscriber of [...subscribers]) {
        if (change.reset || change.topics.some(topic => subscriber.topics.has(topic))) subscriber.notify();
    }
}

async function follow(signal: AbortSignal) {
    let failures = 0;
    while (!signal.aborted) {
        try {
            const first = cursor === undefined;
            const change = await read(signal);
            if (signal.aborted) return;
            cursor = change.cursor;
            live.set(change.live);
            // The first answer always reports a reset, which pages loading right now do not need.
            // Its topics changed moments ago, perhaps after those loads had read them.
            // After an outage the loads may have failed, so then all of it counts.
            deliver(first && !failures ? { ...change, reset: false } : change);
            failures = 0;
            await pause(SETTLE_MS, signal);
        } catch (cause) {
            if (signal.aborted) return;
            failures += 1;
            live.set({});
            const signedOut = cause instanceof ApiError && (cause.status === 401 || cause.status === 403);
            // An older Host has no feed. Pages keep their own refresh there.
            const unsupported = cause instanceof ApiError && cause.status === 404;
            await pause(unsupported ? 300_000 : signedOut ? 30_000 : Math.min(30_000, 1000 * 2 ** Math.min(failures, 5)), signal);
        }
    }
}

function sync() {
    const wanted = subscribers.size > 0 && !document.hidden;
    if (wanted && !running) {
        running = new AbortController();
        void follow(running.signal);
    } else if (!wanted && running) {
        // The cursor stays: returning to the page picks up what it missed.
        running.abort();
        running = undefined;
    }
}

/** Subscribe outside a component. Prefer `onCoreChange` inside one. */
export function subscribeChanges(topics: readonly ChangeTopic[], notify: () => void): () => void {
    const subscriber = { topics: new Set(topics), notify };
    if (!subscribers.size) document.addEventListener('visibilitychange', sync);
    subscribers.add(subscriber);
    sync();
    return () => {
        if (!subscribers.delete(subscriber)) return;
        if (!subscribers.size) document.removeEventListener('visibilitychange', sync);
        sync();
    };
}

/**
 * Refresh this component whenever Core data it shows has changed, whichever
 * page, conversation, automation or process changed it.
 *
 * The refresh is delayed while the page is in the background or `hold` is true,
 * for example during an edit. It is never dropped.
 *
 * The user did not ask for this refresh and may be typing or clicking right now.
 * `refresh` must not disable controls, and must not replace an edit begun meanwhile.
 */
export function onCoreChange(
    topics: readonly ChangeTopic[],
    refresh: () => unknown,
    hold: () => boolean = () => false,
): void {
    const page = workspacePageLocation();
    let pending = false;
    let busy = false;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    async function flush() {
        clearTimeout(timer);
        if (disposed || !pending || busy) return;
        if (document.hidden || !page.active() || hold()) {
            timer = setTimeout(() => void flush(), HELD_RETRY_MS);
            return;
        }
        pending = false;
        busy = true;
        try { await refresh(); } catch { /* The loader reports its own failure. */ } finally {
            busy = false;
            // An edit began during the read, so the page kept the edit. Read again after it.
            if (hold()) pending = true;
            if (pending) void flush();
        }
    }
    const stop = subscribeChanges(topics, () => {
        pending = true;
        void flush();
    });
    onDestroy(() => {
        disposed = true;
        clearTimeout(timer);
        stop();
    });
}

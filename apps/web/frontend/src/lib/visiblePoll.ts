import { subscribeChanges, type ChangeTopic } from './changes';

// One in-flight read per data source. The next interval starts when the read
// finishes, so a slow host cannot build up an interval backlog.
export interface VisiblePoll {
    refresh: (afterMutation?: boolean) => Promise<void>;
    cancel: () => void;
    schedule: (delay: number) => void;
    stop: () => void;
}

export function pollWhileVisible<T>(options: {
    read: (signal: AbortSignal) => Promise<T>;
    update: (value: T) => void;
    failed: (error: unknown) => void;
    /** What Core does not announce, such as a device that went silent, is found this often. */
    interval: () => number;
    /** Read at once when Core announces one of these. */
    topics: readonly ChangeTopic[];
    timeout?: number;
}): VisiblePoll {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let request: { controller: AbortController; task: Promise<void> } | undefined;
    let stopped = false;
    let outdated = false;

    function cancel() {
        clearTimeout(timer);
        timer = undefined;
        request?.controller.abort();
        request = undefined;
    }

    function schedule(delay: number) {
        cancel();
        if (!stopped && !document.hidden) timer = setTimeout(() => void refresh(), delay);
    }

    async function read(controller: AbortController) {
        // Defer the first read until the request has been registered.
        await Promise.resolve();
        if (controller.signal.aborted) return;
        outdated = false;
        const timeout = setTimeout(() => controller.abort(), options.timeout ?? 12_000);
        try {
            const value = await options.read(controller.signal);
            if (request?.controller === controller) options.update(value);
        } catch (error) {
            if (request?.controller === controller) options.failed(error);
        } finally {
            clearTimeout(timeout);
            if (request?.controller === controller) {
                request = undefined;
                schedule(outdated ? 0 : options.interval());
            }
        }
    }

    function refresh(afterMutation = false): Promise<void> {
        if (stopped || document.hidden) return Promise.resolve();
        if (request && !afterMutation) return request.task;
        // A GET issued before a committed mutation cannot confirm its result.
        cancel();
        const controller = new AbortController();
        request = { controller, task: read(controller) };
        return request.task;
    }

    function visibilityChanged() {
        if (document.hidden) cancel();
        else void refresh();
    }

    // A change during a read may not be in its answer. Read again after it,
    // because stopping it each time would never finish on a slow connection.
    // After `cancel` the owner decides when to read again.
    function changed() {
        if (request) outdated = true;
        else if (timer !== undefined) void refresh();
    }

    document.addEventListener('visibilitychange', visibilityChanged);
    const unsubscribe = subscribeChanges(options.topics, changed);
    void refresh();
    return {
        refresh,
        cancel,
        schedule,
        stop() {
            stopped = true;
            document.removeEventListener('visibilitychange', visibilityChanged);
            unsubscribe();
            cancel();
        },
    };
}

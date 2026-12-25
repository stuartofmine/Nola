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
    interval: () => number;
    timeout?: number;
}): VisiblePoll {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let request: { controller: AbortController; task: Promise<void> } | undefined;
    let stopped = false;

    function cancel() {
        clearTimeout(timer);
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
                schedule(options.interval());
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

    document.addEventListener('visibilitychange', visibilityChanged);
    void refresh();
    return {
        refresh,
        cancel,
        schedule,
        stop() {
            stopped = true;
            document.removeEventListener('visibilitychange', visibilityChanged);
            cancel();
        },
    };
}

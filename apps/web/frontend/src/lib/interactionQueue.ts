/**
 * Enqueues an interactive prompt (permission or user question) in FIFO order,
 * deduplicating in place by `requestId`.
 */
export function enqueueByRequestId<T extends { requestId: string }>(
    queue: readonly T[],
    item: T,
): T[] {
    const idx = queue.findIndex(existing => existing.requestId === item.requestId);
    if (idx >= 0) {
        const copy = [...queue];
        copy[idx] = item;
        return copy;
    }
    return [...queue, item];
}

/**
 * Removes an interactive prompt from a FIFO queue strictly by `requestId`.
 */
export function dequeueByRequestId<T extends { requestId: string }>(
    queue: readonly T[],
    requestId: string,
): T[] {
    return queue.filter(item => item.requestId !== requestId);
}

/**
 * Builds a unique key for a message attachment that stays distinct even when
 * multiple attachments share the same filename (e.g. pasted `image.png` files).
 */
export function attachmentItemKey(
    messageId: string,
    attachmentIndex: number,
    attachmentName: string,
): string {
    return `${messageId}:${attachmentIndex}:${attachmentName}`;
}

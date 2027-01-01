// SPDX-License-Identifier: AGPL-3.0-only
import { writable } from 'svelte/store';

export type ToastItem = {
    id: number;
    message: string;
    tone: 'info' | 'success' | 'error';
    replaceKey?: string;
    /** One thing to do about it, such as taking it back. */
    action?: ToastAction;
};
export type ToastAction = { label: string; run: () => void };

let nextId = 1;
const { subscribe, update } = writable<ToastItem[]>([]);

export const toasts = { subscribe };

export function pushToast(message: string, tone: ToastItem['tone'] = 'info', durationMs = 2600, replaceKey?: string, action?: ToastAction): void {
    const id = nextId++;
    update(items => [
        ...items.filter(item =>
            !(item.message === message && item.tone === tone) &&
            !(replaceKey && item.replaceKey === replaceKey)
        ).slice(-2),
        { id, message, tone, replaceKey, action },
    ]);
    if (durationMs > 0) {
        setTimeout(() => dismissToast(id), durationMs);
    }
}

export function dismissToast(id: number): void {
    update(items => items.filter(item => item.id !== id));
}

/** What the notice says is no longer so. */
export function dismissToasts(replaceKey: string): void {
    update(items => items.filter(item => item.replaceKey !== replaceKey));
}

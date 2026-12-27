// SPDX-License-Identifier: AGPL-3.0-only
import { writable } from 'svelte/store';

export type ToastItem = {
    id: number;
    message: string;
    tone: 'info' | 'success' | 'error';
    replaceKey?: string;
};

let nextId = 1;
const { subscribe, update } = writable<ToastItem[]>([]);

export const toasts = { subscribe };

export function pushToast(message: string, tone: ToastItem['tone'] = 'info', durationMs = 2600, replaceKey?: string): void {
    const id = nextId++;
    update(items => [
        ...items.filter(item =>
            !(item.message === message && item.tone === tone) &&
            !(replaceKey && item.replaceKey === replaceKey)
        ).slice(-2),
        { id, message, tone, replaceKey },
    ]);
    if (durationMs > 0) {
        setTimeout(() => dismissToast(id), durationMs);
    }
}

export function dismissToast(id: number): void {
    update(items => items.filter(item => item.id !== id));
}

// SPDX-License-Identifier: AGPL-3.0-only
/**
 * The account page comes back in three ways: it wakes the desktop app, it posts a message from a popup, or it
 * opens this app again in the same tab. Any open page passes that on. Core knows its own requests, takes each
 * one only once, and says whether the person agreed.
 */
import { writable } from 'svelte/store';
import { api } from './api';

export const accountPortalOrigin = 'https://account.nola.top';
/** How the last request ended. The page that shows it takes it away. */
export const accountLinkResult = writable<'' | 'linked' | 'failed'>('');

export async function completeAccountLink(answer: {callback: string} | {nonce: string; account_label?: string}): Promise<void> {
    try {
        const {account_linked} = await api<{account_linked?: boolean}>('/api/relay/account-link/complete', {
            method: 'POST', body: JSON.stringify(answer), cache: 'no-store',
        });
        if (account_linked) accountLinkResult.set('linked');
    } catch {
        accountLinkResult.set('failed');
    }
}

/** For the whole life of the app, whatever page is open. */
export function followAccountLinks(): () => void {
    const woken = (event: Event) => {
        const callback = (event as CustomEvent<unknown>).detail;
        if (typeof callback === 'string' && callback) void completeAccountLink({callback});
    };
    const posted = (event: MessageEvent) => {
        const data = event.data as {type?: string; ok?: boolean; nonce?: unknown; accountLabel?: unknown} | null;
        if (event.origin !== accountPortalOrigin || data?.type !== 'nola:account-linked' || !data.ok || typeof data.nonce !== 'string') return;
        void completeAccountLink({nonce: data.nonce, ...(typeof data.accountLabel === 'string' ? {account_label: data.accountLabel} : {})});
    };
    window.addEventListener('nola:account-callback', woken);
    window.addEventListener('message', posted);
    return () => {
        window.removeEventListener('nola:account-callback', woken);
        window.removeEventListener('message', posted);
    };
}

// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Copy plain text to the system clipboard.
 *
 * Uses the async Clipboard API when available in secure contexts, and falls back
 * to a temporary off-screen textarea + `document.execCommand('copy')` on plain
 * HTTP LAN sessions. Returns `true` only when a copy path actually succeeded.
 */
export async function copyTextToClipboard(text: string): Promise<boolean> {
    if (typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        try {
            await navigator.clipboard.writeText(text);
            return true;
        } catch {
            // Fall back to execCommand when Clipboard API rejects (e.g. non-secure context or restricted iframe).
        }
    }

    if (
        typeof document === 'undefined' ||
        typeof document.createElement !== 'function' ||
        typeof document.execCommand !== 'function'
    ) {
        return false;
    }

    const host =
        (typeof document.querySelector === 'function'
            ? (document.querySelector('dialog:modal') as HTMLElement | null)
            : null) ?? document.body;
    if (!host) return false;

    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.setAttribute('readonly', '');
    textarea.setAttribute('aria-hidden', 'true');
    textarea.tabIndex = -1;
    textarea.style.position = 'fixed';
    textarea.style.top = '-9999px';
    textarea.style.left = '-9999px';
    textarea.style.opacity = '0';
    textarea.style.pointerEvents = 'none';

    const previousFocus =
        typeof HTMLElement !== 'undefined' && document.activeElement instanceof HTMLElement
            ? document.activeElement
            : null;

    host.appendChild(textarea);
    try {
        textarea.focus({ preventScroll: true });
        textarea.select();
        if (typeof textarea.setSelectionRange === 'function') {
            textarea.setSelectionRange(0, text.length);
        }
        return Boolean(document.execCommand('copy'));
    } catch {
        return false;
    } finally {
        textarea.remove();
        if (previousFocus && previousFocus.isConnected) {
            try {
                previousFocus.focus({ preventScroll: true });
            } catch {
                // Ignore focus restoration errors.
            }
        }
    }
}

export const composerMinHeight = 44;
export const composerMaxHeight = 220;
/** Height for the chat composer textarea from its content scrollHeight, clamped to the allowed range. */
export function composerHeightFor(scrollHeight: number): number {
    if (!Number.isFinite(scrollHeight)) return composerMinHeight;
    return Math.round(Math.min(composerMaxHeight, Math.max(composerMinHeight, scrollHeight)));
}

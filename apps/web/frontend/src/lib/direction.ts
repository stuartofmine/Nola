/** Whether the page is read from right to left. */
export const isRtl = () => document.documentElement.dir === 'rtl';

/** Which way an arrow key leads along the line of reading: 1 onwards, -1 back, 0 for any other key. */
export function alongLine(key: string): number {
    const right = key === 'ArrowRight' ? 1 : key === 'ArrowLeft' ? -1 : 0;
    return isRtl() ? 0 - right : right;
}

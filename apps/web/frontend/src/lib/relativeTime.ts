import { createSubscriber } from 'svelte/reactivity';

/** What a page read from the clock is read again when it changes, so "now" does not stay "now" on an open page. */
const follow = (read: () => unknown) => createSubscriber(update => {
    let seen = read();
    const timer = setInterval(() => { const now = read(); if (now !== seen) { seen = now; update(); } }, 15_000);
    return () => clearInterval(timer);
});
const followMinute = follow(() => Math.floor(Date.now() / 60_000));
export const followDay = follow(() => new Date().toDateString());

/** "now", "5 min. ago", "yesterday"; a date once it is a week old. */
export function relativeTime(ms: number, locale: string): string {
    if (!Number.isFinite(ms) || ms <= 0) return '';
    followMinute();
    const seconds = Math.round((ms - Date.now()) / 1000), age = Math.abs(seconds);
    const words = new Intl.RelativeTimeFormat(locale, { numeric: 'auto', style: 'narrow' });
    if (age < 60) return words.format(0, 'minute');
    if (age < 3600) return words.format(Math.trunc(seconds / 60), 'minute');
    if (age < 86400) return words.format(Math.trunc(seconds / 3600), 'hour');
    // "Yesterday" is a day of the calendar, not 24 hours.
    const midnight = (time: number) => new Date(time).setHours(0, 0, 0, 0);
    if (age < 86400 * 7) return words.format(Math.round((midnight(ms) - midnight(Date.now())) / 86_400_000), 'day');
    return new Date(ms).toLocaleDateString(locale, { month: 'short', day: 'numeric' });
}

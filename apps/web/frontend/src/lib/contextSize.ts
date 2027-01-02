/** The size of a context window, as `nola_types::context_size` writes it: 200000 is 200K, 131072 is 128K, 1048576 is 1M. */
export function contextSize(tokens?: number | null): string {
    return tokens && Number.isFinite(tokens) && tokens > 0 ? tokenCount(tokens, tokens) : '';
}

/** A count of tokens, as `nola_types::token_count` writes it. The window says how much a K is: 65536 of 131072 is 64K of 128K. */
export function tokenCount(tokens: number, window: number): string {
    const count = Number.isFinite(tokens) ? Math.max(0, Math.round(tokens)) : 0;
    const base = window % 1000 !== 0 && window % 1024 === 0 ? 1024 : 1000;
    if (count < base) return String(count);
    const [unit, letter] = Math.round(count / base) < base ? [base, 'K'] : [base * base, 'M'];
    const tenths = Math.round(count * 10 / unit);
    return (tenths < 100 ? tenths / 10 : Math.round(count / unit)) + letter;
}

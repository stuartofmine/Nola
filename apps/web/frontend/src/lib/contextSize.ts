/** How every client writes the size of a context window, as `nola_types::context_size` does: 200000 is 200K, 131072 is 128K, 1048576 is 1M. */
export function contextSize(tokens?: number | null): string {
    if (!tokens || !Number.isFinite(tokens) || tokens <= 0) return '';
    const base = tokens % 1000 !== 0 && tokens % 1024 === 0 ? 1024 : 1000;
    if (tokens < base) return String(Math.round(tokens));
    return tokens < base * base ? `${Math.round(tokens / base)}K` : `${Number((tokens / (base * base)).toFixed(1))}M`;
}

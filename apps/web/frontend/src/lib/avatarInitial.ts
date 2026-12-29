/** The letter of a Bot that has no picture. */
export function avatarInitial(name?: string | null): string {
    return Array.from((name ?? '').trim())[0]?.toUpperCase() ?? 'B';
}

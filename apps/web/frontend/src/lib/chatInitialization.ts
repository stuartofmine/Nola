export function parseInitializationSession(value: unknown): { hostId: string } {
    if (!value || typeof value !== 'object') throw new Error('invalid_session_response');
    const session = value as Record<string, unknown>;
    if (session.authenticated === false) throw new Error('invalid_host_session');
    if (session.authenticated !== true || typeof session.hostId !== 'string' || !session.hostId.trim()) {
        throw new Error('invalid_session_response');
    }
    return { hostId: session.hostId };
}

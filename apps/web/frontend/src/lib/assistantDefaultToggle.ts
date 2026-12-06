export type AssistantDefaultToggle = { enabled: boolean; hostAllowed: boolean };

export function parseAssistantDefaultToggle(
    value: unknown,
    options: { requireHostAllowed?: boolean } = {},
): AssistantDefaultToggle {
    if (!value || typeof value !== 'object' || Array.isArray(value)) {
        throw new Error('Invalid assistant default');
    }
    const data = value as Record<string, unknown>;
    if (typeof data.enabled !== 'boolean') {
        throw new Error('Invalid assistant default');
    }
    if (options.requireHostAllowed) {
        if (typeof data.hostAllowed !== 'boolean') throw new Error('Invalid assistant default');
        return { enabled: data.enabled, hostAllowed: data.hostAllowed };
    }
    return { enabled: data.enabled, hostAllowed: true };
}

export function confirmAssistantDefaultToggle(
    value: unknown,
    enabled: boolean,
    options: { requireHostAllowed?: boolean } = {},
): AssistantDefaultToggle {
    const snapshot = parseAssistantDefaultToggle(value, options);
    if (snapshot.enabled !== enabled) throw new Error('Unconfirmed assistant default');
    return snapshot;
}

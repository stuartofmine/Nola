import type { RemoteProfile } from './modelProfiles';
import { ModelValidationError, type ModelValidationIssue } from './modelValidation.ts';
import { reasoningDraft, reasoningValidationError } from './modelProfiles.ts';

export type EndpointDraft = { name: string; baseURL: string; wireProtocol: string; enabled: boolean };
export type EndpointSnapshot = { id: string; draft: EndpointDraft; profiles: RemoteProfile[] };

export function validEndpointURL(value: string): boolean {
    try {
        const url = new URL(value.trim());
        return ['https:', 'http:'].includes(url.protocol) && !url.username && !url.password && !value.includes('#');
    } catch { return false; }
}

// Presentation only. Never substitute this for the address sent to Core.
export function endpointAddress(value: string): string {
    try {
        const url = new URL(value);
        return url.protocol === 'https:' || url.protocol === 'http:' ? url.origin + url.pathname : '';
    } catch { return ''; }
}

export function endpointLabel(name: string): string {
    return /^https?:/i.test(name?.trim()) ? endpointAddress(name) : name;
}

export interface ModelProviderPreset {
    id: string;
    title: string;
    endpoint: string;
    wire: string;
    requires_api_key: boolean;
    default_model: string;
    suggested_models: string[];
}

export function providerPresetsFromCore(response: { presets?: ModelProviderPreset[] }): ModelProviderPreset[] {
    const presets = response.presets;
    const ids = new Set<string>();
    if (!Array.isArray(presets) || !presets.every(p => {
        if (!p || typeof p.id !== 'string' || !p.id || ids.has(p.id)) return false;
        ids.add(p.id);
        return typeof p.title === 'string' && p.title.length > 0 && typeof p.endpoint === 'string'
            && (p.id === 'custom' ? p.endpoint === '' : validEndpointURL(p.endpoint))
            && ['chat_completions', 'responses', 'anthropic', 'gemini'].includes(p.wire)
            && typeof p.requires_api_key === 'boolean' && typeof p.default_model === 'string'
            && Array.isArray(p.suggested_models) && p.suggested_models.every((m: unknown) => typeof m === 'string' && m.length)
            && new Set(p.suggested_models).size === p.suggested_models.length;
    }) || !ids.has('custom')) throw new Error('Invalid model preset catalog');
    return presets;
}

export function endpointSnapshot(profiles: RemoteProfile[], id: string): EndpointSnapshot {
    const members = profiles.filter(profile => profile.endpoint.id === id);
    if (!id || !members.length) throw new ModelValidationError({ code: 'modelValidation.endpointMissing' });
    if (members.some(profile => !Number.isSafeInteger(profile.revision) || profile.revision < 0)) throw new ModelValidationError({ code: 'modelValidation.endpointRevision' });
    const endpoint = members[0].endpoint;
    // Copy the model contracts as well as revisions. A background refresh must
    // not silently rebase protocol validation for an open endpoint draft.
    return {
        id,
        draft: { name: endpoint.name ?? '', baseURL: endpoint.baseURL ?? '', wireProtocol: endpoint.wireProtocol || 'chat_completions', enabled: endpoint.enabled !== false },
        profiles: members.map(profile => ({ ...profile, endpoint: { ...profile.endpoint }, parameters: { ...profile.parameters }, reasoning: profile.reasoning ? reasoningDraft(profile.reasoning) : null })),
    };
}

export function endpointValidationError(snapshot: EndpointSnapshot, draft: EndpointDraft): ModelValidationIssue | null {
    if (!draft.name.trim()) return { code: 'modelValidation.nameRequired' };
    if (new TextEncoder().encode(draft.name.trim()).length > 512) return { code: 'modelValidation.nameLength', params: { maximum: 512 } };
    if (!validEndpointURL(draft.baseURL)) return { code: 'modelValidation.url' };
    if (!['responses', 'siwc_responses', 'chat_completions', 'anthropic', 'gemini'].includes(draft.wireProtocol)) return { code: 'modelValidation.selectProtocol' };
    for (const model of snapshot.profiles) {
        if (!model.reasoning) continue;
        if (draft.wireProtocol === 'gemini' && (model.reasoning.control === 'automatic' || (model.reasoning.control as string) === 'unsupported')) continue;
        const error = reasoningValidationError(model.reasoning, draft.wireProtocol, Number(model.parameters.maxOutputTokens ?? 16384));
        if (error) return { code: 'modelValidation.endpointReasoning', params: { model: model.displayName || model.modelName }, cause: error };
    }
    return null;
}

export function endpointDirty(snapshot: EndpointSnapshot, draft: EndpointDraft) {
    return (Object.keys(snapshot.draft) as (keyof EndpointDraft)[]).some(key => snapshot.draft[key] !== draft[key]);
}

export function protocolTitle(protocol: string) {
    return ({
        responses: 'Responses',
        siwc_responses: 'ChatGPT Responses (SIWC)',
        chat_completions: 'Chat Completions',
        anthropic: 'Anthropic Messages',
        gemini: 'Google Gemini',
    } as Record<string, string>)[protocol] ?? protocol;
}

import type { DiscoveredModel, RemoteProfile } from './modelProfiles.ts';
import { executionParameterValidationError, groupedProfiles, reasoningExecutionValidationError } from './modelProfiles.ts';
import { endpointSnapshot, endpointValidationError } from './modelEndpoints.ts';
import { ModelValidationError, type ModelValidationIssue } from './modelValidation.ts';

const editableParameters = ['temperature', 'topP', 'topK', 'maxOutputTokens', 'maxContextLength',
    'compactThresholdTokens', 'presencePenalty', 'frequencyPenalty', 'seed', 'stopSequences'];

/** Endpoints that the Web edits as one document. Others have their own record and commands. */
export function copyRemoteCatalog(profiles: RemoteProfile[]): RemoteProfile[] {
    return profiles.filter(profile => profile.provider === 'openai-compatible' && !profile.connectionId).map(profile => ({
        ...profile,
        endpoint: { ...profile.endpoint },
        capabilities: [...profile.capabilities],
        executionCapabilities: profile.executionCapabilities ? { ...profile.executionCapabilities } : profile.executionCapabilities,
        parameters: { ...profile.parameters },
        reasoning: profile.reasoning ? { ...profile.reasoning,
            ...(profile.reasoning.efforts ? { efforts: [...profile.reasoning.efforts] } : {}), ...(profile.reasoning.budgets ? { budgets: [...profile.reasoning.budgets] } : {}) } : null,
    }));
}

export function catalogRevisions(profiles: RemoteProfile[]) {
    return Object.fromEntries(profiles.filter(profile => profile.provider === 'openai-compatible' && !profile.connectionId)
        .map(profile => [profile.id, profile.revision]));
}

export type EndpointKey = { id: string; apiKey?: string; clearApiKey?: boolean };

export function catalogReplacement(saved: RemoteProfile[], draft: RemoteProfile[], key?: EndpointKey) {
    const expectedRevisions = catalogRevisions(saved);
    const endpoints = groupedProfiles(draft.filter(profile => profile.provider === 'openai-compatible' && !profile.connectionId)).map(group => ({
        id: group.endpoint.id,
        name: group.endpoint.name,
        baseURL: group.endpoint.baseURL,
        wireProtocol: group.endpoint.wireProtocol,
        enabled: group.endpoint.enabled,
        ...(key?.id === group.endpoint.id ? { apiKey: key.apiKey, clearApiKey: key.clearApiKey } : {}),
        models: group.models.map(model => ({
            id: model.id,
            modelName: model.modelName,
            displayName: model.displayName || model.modelName,
            enabled: model.enabled,
            priority: model.priority,
            capabilities: [...model.capabilities],
            executionCapabilities: model.executionCapabilities ? { ...model.executionCapabilities } : null,
            reasoning: model.reasoning ?? null,
            parameters: Object.fromEntries(editableParameters.filter(key => key in model.parameters)
                .map(key => [key, model.parameters[key]])),
        })),
    }));
    return { expectedRevisions, endpoints };
}

/** Check what a person just changed, before it is sent. */
export function catalogDraftValidationError(draft: RemoteProfile[]): ModelValidationIssue | null {
    for (const group of groupedProfiles(draft)) {
        try {
            const snapshot = endpointSnapshot(draft, group.endpoint.id);
            const error = endpointValidationError(snapshot, {
                name: group.endpoint.name,
                baseURL: group.endpoint.baseURL,
                wireProtocol: group.endpoint.wireProtocol,
                enabled: group.endpoint.enabled,
            });
            if (error) return error;
        } catch (error) {
            if (error instanceof ModelValidationError) return error.issue;
            throw error;
        }
        for (const model of group.models) {
            const capabilityError = reasoningExecutionValidationError(model.reasoning, model.executionCapabilities);
            if (capabilityError) return { code: 'modelValidation.endpointReasoning', params: { model: model.displayName }, cause: capabilityError };
            const parameterError = executionParameterValidationError(model);
            if (parameterError) return { code: 'modelValidation.endpointReasoning', params: { model: model.displayName }, cause: parameterError };
        }
    }
    return null;
}

/** A saved endpoint resolves its own protocol, headers and credentials in Core. */
export async function discoverRemoteCatalog(api: typeof import('./api').api,
    endpoint: Pick<RemoteProfile['endpoint'], 'id' | 'baseURL' | 'wireProtocol'>,
    apiKey = '', signal?: AbortSignal): Promise<DiscoveredModel[] | null> {
    const { id, baseURL, wireProtocol } = endpoint;
    const path = id ? '/api/model-endpoints/' + encodeURIComponent(id) + '/discover' : '/api/model-endpoints/discover';
    const data = await api<{ catalog?: DiscoveredModel[]; models?: string[] }>(path, {
        method: 'POST', signal,
        body: JSON.stringify(id ? {} : { base_url: baseURL.trim(), wire_protocol: wireProtocol, api_key: apiKey.trim() }),
    });
    const rows = data.catalog ?? data.models?.map(model_id => ({ model_id }));
    if (!Array.isArray(rows) || !rows.every(row => typeof row?.model_id === 'string' && row.model_id.trim())) return null;
    return [...new Map(rows.map(row => [row.model_id, row])).values()];
}

export function primaryChatModelId(profiles: RemoteProfile[]): string | undefined {
    return profiles.find(model => model.selected && model.enabled && model.endpoint.enabled
        && model.capabilities.includes('chat'))?.id;
}

export function stageEndpoint(draft: RemoteProfile[], id: string, changes: Partial<RemoteProfile['endpoint']>) {
    return draft.map(profile => profile.endpoint.id === id ? { ...profile, endpoint: { ...profile.endpoint, ...changes } } : profile);
}

export function stageModel(draft: RemoteProfile[], id: string, changes: Partial<RemoteProfile>) {
    return draft.map(profile => profile.id === id ? { ...profile, ...changes } : profile);
}

/** Put the named endpoints, or models of one endpoint, in this order. What is not named follows. */
export function stageCatalogOrder(draft: RemoteProfile[], kind: 'endpoint' | 'model', ids: string[]) {
    const place = (id: string, fallback: number) => ids.includes(id) ? ids.indexOf(id) : ids.length + fallback;
    return draft.map(profile => kind === 'endpoint'
        ? { ...profile, endpoint: { ...profile.endpoint, order: place(profile.endpoint.id, profile.endpoint.order) } }
        : { ...profile, order: place(profile.id, profile.order) });
}

export function stageCatalogDelete(draft: RemoteProfile[], kind: 'endpoint' | 'model', id: string) {
    const remaining = draft.filter(profile => kind === 'endpoint' ? profile.endpoint.id !== id : profile.id !== id);
    const groups = groupedProfiles(remaining);
    const endpointOrder = new Map(groups.map((group, index) => [group.endpoint.id, index]));
    const modelOrder = new Map(groups.flatMap(group => group.models.map((model, index) => [model.id, index] as const)));
    return remaining.map(profile => ({ ...profile,
        endpoint: { ...profile.endpoint, order: endpointOrder.get(profile.endpoint.id) ?? profile.endpoint.order },
        order: modelOrder.get(profile.id) ?? profile.order,
    }));
}

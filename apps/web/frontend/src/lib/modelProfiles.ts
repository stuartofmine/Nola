import type { ModelValidationIssue } from './modelValidation.ts';

export type RemoteProfile = {
    id: string; provider?: string; connectionId?: string | null; displayName: string; modelName: string; revision: number;
    enabled: boolean; selected: boolean; priority: number; order: number;
    endpoint: { id: string; name: string; baseURL: string; wireProtocol: string; enabled: boolean; order: number };
    capabilities: string[];
    executionCapabilities?: ModelExecutionCapabilities | null;
    executionCapabilityStatus?: 'needs_confirmation' | 'text_only' | 'tools_enabled';
    reasoning?: ReasoningConfiguration | null;
    parameters: Record<string, number | string | boolean | null>;
};

/** Unsaved values are never sent as a declaration without user confirmation. */
export type RemoteProfileDraft = RemoteProfile & { executionCapabilityDraft?: ModelExecutionCapabilities };

export type ModelExecutionCapabilities = {
    toolCalls: boolean;
    imageInput: boolean;
    nativePdfInput?: boolean;
    imageGeneration?: boolean;
    videoGeneration?: boolean;
    reasoning: boolean;
    samplingParameters: boolean;
    samplingRequiresNoReasoning?: boolean;
    chatOutputTokenField?: 'auto' | 'max_tokens' | 'max_completion_tokens';
};

type CapabilityFields = Partial<ModelExecutionCapabilities> & {
    tool_calls?: boolean;
    image_input?: boolean;
    native_pdf_input?: boolean;
    image_generation?: boolean;
    video_generation?: boolean;
    sampling_parameters?: boolean;
    sampling_requires_no_reasoning?: boolean;
    chat_output_token_field?: ModelExecutionCapabilities['chatOutputTokenField'];
};

export type DiscoveredModel = {
    model_id: string;
    display_name?: string;
    context_window?: number | null;
    output_limit?: number | null;
    reasoning_levels?: string[];
    execution_capabilities?: CapabilityFields | null;
};

// Each choice starts with its own declaration, never the previously selected model's flags.
export function importExecutionCapabilities(raw?: CapabilityFields | null): Required<ModelExecutionCapabilities> {
    const reasoning = raw?.reasoning ?? false;
    const samplingParameters = raw?.samplingParameters ?? raw?.sampling_parameters ?? false;
    return {
        toolCalls: raw?.toolCalls ?? raw?.tool_calls ?? true,
        imageInput: raw?.imageInput ?? raw?.image_input ?? true,
        nativePdfInput: raw?.nativePdfInput ?? raw?.native_pdf_input ?? false,
        imageGeneration: raw?.imageGeneration ?? raw?.image_generation ?? false,
        videoGeneration: raw?.videoGeneration ?? raw?.video_generation ?? false,
        reasoning,
        samplingParameters,
        samplingRequiresNoReasoning: reasoning && samplingParameters
            && (raw?.samplingRequiresNoReasoning ?? raw?.sampling_requires_no_reasoning ?? false),
        chatOutputTokenField: raw?.chatOutputTokenField ?? raw?.chat_output_token_field ?? 'auto',
    };
}

export type ReasoningConfiguration = {
    control: 'automatic' | 'effort' | 'budget';
    efforts?: string[]; budgets?: number[];
    responses?: boolean; outputLimit?: number;
    defaultPreference?: string | null;
};

const efforts = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];

export function discoveredReasoning(model: DiscoveredModel | undefined, protocol: string,
    execution: ModelExecutionCapabilities): ReasoningConfiguration | null {
    if (!execution.reasoning || !model) return null;
    const supported = efforts.filter(level => model.reasoning_levels?.includes(level));
    if (execution.samplingRequiresNoReasoning && !supported.includes('none')) supported.unshift('none');
    return supported.length ? {
        control: 'effort', efforts: supported, responses: ['responses', 'siwc_responses'].includes(protocol),
    } : null;
}

export function reasoningOptions(value: ReasoningConfiguration, protocol: string, outputLimit = value.outputLimit ?? 16384) {
    if (value.control === 'effort' && ['responses', 'siwc_responses', 'chat_completions', 'anthropic', 'gemini'].includes(protocol)) {
        return efforts.filter(option => value.efforts?.includes(option));
    }
    return value.control === 'budget' && protocol === 'anthropic'
        && value.budgets?.length === 3
        && value.budgets.every((budget, index, budgets) => Number.isSafeInteger(budget) && budget >= 1024 && budget < outputLimit
            && (index === 0 || budget > budgets[index - 1]))
        ? ['concise', 'balanced', 'detailed'] : [];
}

export function reasoningValidationError(value: ReasoningConfiguration, protocol: string, outputLimit: number): ModelValidationIssue | null {
    if (!['responses', 'siwc_responses', 'chat_completions', 'anthropic', 'gemini'].includes(protocol)) return { code: 'modelValidation.protocol' };
    if (value.efforts?.some(option => !efforts.includes(option))) return { code: 'modelValidation.efforts' };
    if (value.budgets?.some(budget => !Number.isSafeInteger(budget) || budget < 0)) return { code: 'modelValidation.budgets' };
    if (value.control === 'budget' && protocol !== 'anthropic') {
        return { code: 'modelValidation.control' };
    }
    const options = reasoningOptions(value, protocol, outputLimit);
    if (value.control === 'budget' && options.length === 0) return { code: 'modelValidation.budgetTiers', params: { minimum: 1024 } };
    if (value.control === 'effort' && options.length === 0) return { code: 'modelValidation.effortRequired' };
    if (value.defaultPreference != null && value.defaultPreference !== 'automatic' && !options.includes(value.defaultPreference)
        && !(protocol === 'chat_completions' && value.control === 'effort' && ['concise', 'balanced', 'detailed'].includes(value.defaultPreference))) {
        return { code: 'modelValidation.default' };
    }
    return null;
}

export function reasoningExecutionValidationError(value: ReasoningConfiguration | null | undefined,
    execution: ModelExecutionCapabilities | null | undefined): ModelValidationIssue | null {
    if (execution == null) return { code: 'modelValidation.executionDeclaration' };
    const control = value?.control as string | undefined;
    return control !== undefined && control !== 'automatic' && control !== 'unsupported' && !execution?.reasoning
        ? { code: 'modelValidation.executionReasoning' } : null;
}

export function executionParameterValidationError(profile: RemoteProfile): ModelValidationIssue | null {
    if (profile.executionCapabilities == null) return { code: 'modelValidation.executionDeclaration' };
    const parameters = profile.parameters;
    if (profile.executionCapabilities?.samplingRequiresNoReasoning
        && (!profile.executionCapabilities.samplingParameters || !profile.executionCapabilities.reasoning
            || !['responses', 'siwc_responses', 'chat_completions'].includes(profile.endpoint.wireProtocol) || profile.reasoning?.control !== 'effort'
            || !profile.reasoning.efforts?.includes('none'))) return { code: 'modelValidation.executionSamplingReasoning' };
    if (!profile.executionCapabilities?.samplingParameters
        && ((parameters.temperature != null && Number(parameters.temperature) !== 0.7)
            || (parameters.topP != null && Number(parameters.topP) !== 0.9)
            || parameters.topK != null)) {
        return { code: 'modelValidation.executionSampling' };
    }
    const penalty = Number(parameters.presencePenalty ?? 0) !== 0 || Number(parameters.frequencyPenalty ?? 0) !== 0;
    const seed = parameters.seed != null;
    const stop = String(parameters.stopSequences ?? '') !== '';
    if (['responses', 'siwc_responses'].includes(profile.endpoint.wireProtocol) && (penalty || seed || stop)
        || profile.endpoint.wireProtocol === 'anthropic' && (penalty || seed)) {
        return { code: 'modelValidation.protocolParameters' };
    }
    return null;
}

export function metadataDraft(profile: RemoteProfileDraft): {
    displayName: string;
    enabled: boolean;
    priority: number;
    capabilities: string[];
    executionCapabilities: ModelExecutionCapabilities;
    executionCapabilitiesConfirmed: boolean;
} {
    return {
        displayName: profile.displayName,
        enabled: profile.enabled,
        priority: profile.priority ?? 50,
        capabilities: [...(profile.capabilities ?? [])],
        executionCapabilities: importExecutionCapabilities(profile.executionCapabilities ?? profile.executionCapabilityDraft),
        executionCapabilitiesConfirmed: profile.executionCapabilities != null,
    };
}

export function metadataChanges(profile: RemoteProfile, draft: ReturnType<typeof metadataDraft>) {
    const original = metadataDraft(profile);
    const changes: Record<string, unknown> = Object.fromEntries((['displayName', 'enabled', 'priority', 'capabilities'] as const)
        .filter(key => key === 'capabilities'
            ? JSON.stringify([...original.capabilities].sort()) !== JSON.stringify([...draft.capabilities].sort())
            : original[key] !== draft[key])
        .map(key => [key, draft[key]]));
    if (draft.executionCapabilitiesConfirmed && (profile.executionCapabilities == null
        || JSON.stringify(original.executionCapabilities) !== JSON.stringify(draft.executionCapabilities))) {
        changes.executionCapabilities = { ...draft.executionCapabilities };
    }
    return changes;
}

export function reasoningDraft(value: ReasoningConfiguration | null | undefined): ReasoningConfiguration & { efforts: string[]; budgets: number[] } {
    const control = value?.control === 'effort' || value?.control === 'budget' ? value.control : 'automatic';
    return { ...value, control, efforts: [...(value?.efforts ?? [])], budgets: [...(value?.budgets ?? [1024, 4096, 8192])] };
}

export function reasoningChanges(original: RemoteProfile['reasoning'], draft: ReasoningConfiguration) {
    return JSON.stringify(reasoningDraft(original)) === JSON.stringify(draft) ? {} : { reasoning: draft };
}

export function groupedProfiles(profiles: RemoteProfile[]) {
    const groups = new Map<string, { endpoint: RemoteProfile['endpoint']; models: RemoteProfile[] }>();
    for (const model of profiles) {
        const id = model.endpoint.id;
        if (!groups.has(id)) groups.set(id, { endpoint: model.endpoint, models: [] });
        groups.get(id)!.models.push(model);
    }
    return [...groups.values()].sort((a, b) => a.endpoint.order - b.endpoint.order || a.endpoint.id.localeCompare(b.endpoint.id))
        .map(group => ({ ...group, models: [...group.models].sort((a, b) => a.order - b.order || a.id.localeCompare(b.id)) }));
}

export function parameterChanges(original: RemoteProfile['parameters'], draft: RemoteProfile['parameters']) {
    const allowed = ['temperature', 'topP', 'topK', 'maxOutputTokens', 'maxContextLength', 'compactThresholdTokens', 'presencePenalty', 'frequencyPenalty', 'seed', 'stopSequences'];
    return Object.fromEntries(allowed.filter(key => key in draft && draft[key] !== original[key]).map(key => [key, draft[key]]));
}

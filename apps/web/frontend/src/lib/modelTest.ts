import type { RemoteProfile } from './modelProfiles.ts';

export interface LocalTestModel {
    id: string;
    displayName?: string;
    name?: string;
    installed: boolean;
    running: boolean;
    selected: boolean;
}

export function activeApiTestModel(profiles: RemoteProfile[]): RemoteProfile | undefined {
    return profiles.find(profile => profile.selected && profile.enabled && profile.endpoint.enabled !== false
        && profile.capabilities.includes('chat'));
}

export function activeLocalTestModel(models: LocalTestModel[]): LocalTestModel | undefined {
    return models.find(model => model.selected && model.installed);
}

export function requestedModelTarget(params: URLSearchParams): 'local' | 'cloud' {
    const target = params.get('target')?.trim();
    return target === 'local' || (target !== 'cloud' && !!params.get('model')?.trim()) ? 'local' : 'cloud';
}

export function modelTestParent(target: 'local' | 'cloud'): string {
    return target === 'local' ? '/models?tab=local' : '/models?tab=api';
}

export function modelTestParametersUrl(target: 'local' | 'cloud', modelId: string): string {
    if (!modelId.trim()) throw new Error('modelTest.modelUnavailable');
    return `${modelTestParent(target)}&configure=${encodeURIComponent(modelId)}`;
}

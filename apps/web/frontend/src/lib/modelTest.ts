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

export function modelTestParametersUrl(target: 'local' | 'cloud', modelId: string): string {
    if (!modelId.trim()) throw new Error('modelTest.modelUnavailable');
    const tab = target === 'cloud' ? 'api' : 'local';
    return `/models?tab=${tab}&configure=${encodeURIComponent(modelId)}`;
}

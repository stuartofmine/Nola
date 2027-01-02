import type { api as request } from './api';
import type { RemoteProfile } from './modelProfiles';

type Choice = { connection_id: string; model_id: string };
/** Without `model_ids` the whole connection is meant. `default_model_id` also makes a model the default. */
export type ModelSwitch = { connection_id: string; model_ids?: string[]; enabled: boolean; default_model_id?: string };
/** Core says what a person should hear about, and with which command the press is taken back. */
export type ModelSwitched = { profiles: RemoteProfile[]; change: {
    default_model: Choice | null; previous_default_model: Choice | null;
    notice: { text: string; name?: string; count?: number } | null; undo: ModelSwitch | null;
} };

export function switchModels(api: typeof request, change: ModelSwitch) {
    return api<ModelSwitched>('/api/model-profiles/availability', { method: 'POST', body: JSON.stringify(change) });
}

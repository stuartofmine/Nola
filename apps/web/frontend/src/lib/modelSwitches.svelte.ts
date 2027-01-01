import type { api as request } from './api';
import { t, type Locale } from './i18n';
import { switchModels, type ModelSwitch } from './modelSwitch';
import type { RemoteProfile } from './modelProfiles';
import { dismissToasts, pushToast } from './toast';

type Host = {
    api: typeof request;
    locale: () => Locale;
    saved: (profiles: RemoteProfile[]) => void;
    /** Without a cause the last problem of the connection is over. */
    problem: (connection: string, cause?: unknown) => void;
};

/** The switches of models and connections. A press counts at once; Core keeps every other value
 *  and picks the next default, and a notice offers to take the change back. */
export class ModelSwitches {
    /** What a switch shows from the press until Core has answered. */
    #wanted = $state<Record<string, boolean>>({});
    // One after another: the last press of a switch must be the one that stays.
    #queue: Promise<unknown> = Promise.resolve();
    #host: Host;

    constructor(host: Host) { this.#host = host; }

    isOn = (model: RemoteProfile) => this.#wanted[model.id] ?? model.enabled;
    isConnected = (endpoint: RemoteProfile['endpoint']) => this.#wanted[endpoint.id] ?? endpoint.enabled;
    get settled() { return this.#queue; }

    /** Without `models` the whole connection is meant. `defaultModel` also makes that model the default. */
    press(connection: string, models: RemoteProfile[] | null, enabled: boolean, defaultModel?: string): Promise<boolean> {
        return this.#send(models?.map(model => model.id) ?? [connection], { connection_id: connection, enabled,
            ...(models ? { model_ids: models.map(model => model.modelName) } : {}), ...(defaultModel ? { default_model_id: defaultModel } : {}) });
    }

    #send(keys: string[], change: ModelSwitch): Promise<boolean> {
        const { api, locale, saved, problem } = this.#host, { connection_id: connection, enabled } = change;
        for (const key of keys) this.#wanted[key] = enabled;
        problem(connection);
        dismissToasts('models');
        const done = this.#queue.then(async () => {
            try {
                const { profiles, change: { notice, undo } } = await switchModels(api, change);
                saved(profiles);
                window.dispatchEvent(new CustomEvent('nola:models-updated'));
                if (notice && undo) pushToast(t(locale(), 'modelChoice.' + notice.text, { name: notice.name ?? '', count: notice.count ?? 0 }), 'info', 8000, 'models', {
                    label: t(locale(), 'modelChoice.undo'),
                    run: () => void this.#send(undo.model_ids ? profiles.filter(row => row.endpoint.id === connection && undo.model_ids?.includes(row.modelName)).map(row => row.id) : [connection], undo),
                });
                return true;
            } catch (cause) { problem(connection, cause); return false; }
            finally { for (const key of keys) if (this.#wanted[key] === enabled) delete this.#wanted[key]; }
        });
        this.#queue = done;
        return done;
    }
}

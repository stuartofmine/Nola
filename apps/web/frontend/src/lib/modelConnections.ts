export type Connection = {id: string; display_name: string; base_url: string; protocols: string[]; source: string; source_id: string | null; account_id: string | null; enabled: boolean};
export type CatalogModel = {model_id: string; display_name: string; protocol: string; context_window: number | null; modalities: string[]; reasoning_levels: string[]; summary_supported?: boolean | null};
export type ExecutionCapabilities = {toolCalls: boolean; imageInput: boolean; imageGeneration?: boolean; videoGeneration?: boolean; reasoning: boolean; samplingParameters: boolean; samplingRequiresNoReasoning: boolean; chatOutputTokenField: string};
export function normalizeExecutionCapabilities(raw: Partial<ExecutionCapabilities> & { image_generation?: boolean; video_generation?: boolean } | null | undefined): ExecutionCapabilities | null {
    if (!raw) return null;
    const imageGeneration = raw.imageGeneration ?? raw.image_generation ?? false;
    const videoGeneration = raw.videoGeneration ?? raw.video_generation ?? false;
    return {
        toolCalls: raw.toolCalls ?? true,
        imageInput: raw.imageInput ?? true,
        imageGeneration,
        videoGeneration,
        reasoning: raw.reasoning ?? false,
        samplingParameters: raw.samplingParameters ?? false,
        samplingRequiresNoReasoning: raw.samplingRequiresNoReasoning ?? false,
        chatOutputTokenField: raw.chatOutputTokenField ?? 'auto',
    };
}
export type CapabilityAssessment = {model_id: string; protocol: string; evidence: {text_generation: boolean; credential_binding: string; account_revision: number | null; observed_at_ms: number; requests_sent: number} | null; user_override: ExecutionCapabilities | null};
export type ConnectionSnapshot = {revision: number; probe_credential_bindings?: Record<string,string>; document: {format_version: number; connection: Connection; catalog: {observed_at_ms: number; models: CatalogModel[]} | null; capability_assessments?: CapabilityAssessment[] | null}};
export type ConnectionInventory = {connections: ConnectionSnapshot[]; accounts: {revision: number; account: {id: string; display_name: string; source: string; state: string}}[];
    selections: {connection_id: string; catalog_key: string; enabled: boolean; selected: boolean}[]};
export function modelProbeConfirmation(snapshot: ConnectionSnapshot, model: CatalogModel, accountRevision: number | null, requestID: string, acknowledged: boolean) {
    const connection = snapshot.document.connection;
    const binding = snapshot.probe_credential_bindings?.[model.protocol];
    if (!acknowledged || !connection.enabled || !binding || (connection.account_id !== null && accountRevision === null)
        || !snapshot.document.catalog?.models.some(item => item.model_id === model.model_id && item.protocol === model.protocol)) {
        throw new Error('Explicit current account/model/protocol and possible-charge confirmation required');
    }
    return {request_id:requestID, connection_id:connection.id, expected_revision:snapshot.revision,
        account_id:connection.account_id, account_revision:accountRevision, credential_binding:binding,
        model_id:model.model_id, protocol:model.protocol, max_requests:1, acknowledge_possible_charges:true};
}

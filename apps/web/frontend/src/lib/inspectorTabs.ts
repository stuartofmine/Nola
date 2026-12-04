export type InspectorRegion = 'tasks' | 'artifacts' | 'context';

export type LegacyInspectorTab =
    | InspectorRegion
    | 'recall'
    | 'diff'
    | 'browser'
    | 'data-sources'
    | 'knowledge';

export const INSPECTOR_REGIONS: ReadonlyArray<{
    id: InspectorRegion;
    labelKey: string;
    shortLabelKey: string;
}> = [
    { id: 'tasks', labelKey: 'chatInspector.tabTasks', shortLabelKey: 'chatInspector.shortTabTasks' },
    { id: 'artifacts', labelKey: 'chatInspector.tabArtifacts', shortLabelKey: 'chatInspector.shortTabArtifacts' },
    { id: 'context', labelKey: 'chatInspector.tabContext', shortLabelKey: 'chatInspector.shortTabContext' },
];

export function normalizeInspectorTab(tab?: string | null): InspectorRegion {
    switch (tab) {
        case 'artifacts':
        case 'diff':
            return 'artifacts';
        case 'context':
        case 'recall':
        case 'data-sources':
        case 'knowledge':
            return 'context';
        case 'tasks':
        case 'browser':
        default:
            return 'tasks';
    }
}

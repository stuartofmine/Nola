import { ApiError } from './api';
import type { ChangeList } from './changeList';

export interface WorkspaceFileEntry {
    path: string;
    size: number;
    isDir: boolean;
    modifiedAtMs: number | null;
}
export interface WorkspaceReview {
    root: string;
    isGitRepository: boolean;
    isSessionSandbox: boolean;
    truncated: boolean;
    failed: boolean;
    /** The files of a folder without Git. */
    files: WorkspaceFileEntry[];
    changes: ChangeList;
}
const none: ChangeList = {count: 0, added: 0, removed: 0, summary: '', groups: []};
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
export function parseWorkspaceReview(value: unknown, host: string, conversation: string): WorkspaceReview {
    if (!object(value) || value.source_host_id !== host || value.conversation_id !== conversation || typeof value.workspace_root !== 'string') throw new Error('review.owner');
    const isGitRepository = value.is_git_repository !== false && value.isGitRepository !== false;
    const isSessionSandbox = value.is_session_sandbox === true || value.isSessionSandbox === true;
    if (!isGitRepository) {
        if (!Array.isArray(value.files) || typeof value.truncated !== 'boolean') throw new Error('review.invalid');
        const files = value.files.map(entry => {
            if (!object(entry) || typeof entry.path !== 'string' || !entry.path || typeof entry.size !== 'number' || typeof entry.is_dir !== 'boolean') throw new Error('review.invalid');
            const modifiedAtMs = typeof entry.modified_at_ms === 'number' ? entry.modified_at_ms : null;
            return {path: entry.path, size: entry.size, isDir: entry.is_dir, modifiedAtMs};
        });
        return {
            root: value.workspace_root,
            isGitRepository: false,
            isSessionSandbox,
            truncated: value.truncated,
            failed: Boolean(value.error),
            files,
            changes: none,
        };
    }
    if (!object(value.changes) || !Array.isArray(value.changes.groups)) throw new Error('review.invalid');
    return {
        root: value.workspace_root,
        isGitRepository: true,
        isSessionSandbox,
        truncated: value.truncated === true,
        failed: Boolean(value.error),
        files: [],
        changes: value.changes as unknown as ChangeList,
    };
}

// Keep provider output and Git diagnostics out of translated UI labels.
export function workspaceErrorKey(error: unknown, fallback = 'chatInspector.reviewUnavailable'): string {
    if (!(error instanceof ApiError)) return fallback;
    switch (error.code) {
        case 'workspace_busy': return 'chatInspector.workspaceBusy';
        case 'workspace_repository_root_required': return 'chatInspector.workspaceRootRequired';
        case 'workspace_no_changes': return 'chatInspector.workspaceNoChanges';
        case 'workspace_no_matching_undo': return 'chatInspector.workspaceNoStash';
        case 'workspace_has_changes':
        case 'dirty_working_tree':
        case 'dirty_worktree': return 'chatInspector.workspaceHasChanges';
        case 'workspace_head_changed': return 'chatInspector.workspaceHeadChanged';
        case 'workspace_restored_stash_retained': return 'chatInspector.workspaceStashRetained';
        case 'workspace_escape':
        case 'path_outside_workspace': return 'chatInspector.workspaceEscape';
        case 'workspace_unavailable':
        case 'conversation_not_found': return 'chatInspector.workspaceUnavailable';
        case 'integration_conflict': return 'chatInspector.integrationConflict';
        case 'git_identity_missing': return 'chatInspector.gitIdentityMissing';
        case 'worktree_locked': return 'chatInspector.worktreeLocked';
        default: return fallback;
    }
}

import { ApiError } from './api';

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
    entries: {path: string; index: string; worktree: string}[];
    files: WorkspaceFileEntry[];
    staged: {text: string | null; failed: boolean};
    unstaged: {text: string | null; failed: boolean};
}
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
            entries: [],
            files,
            staged: {text: null, failed: false},
            unstaged: {text: null, failed: false},
        };
    }
    if (!object(value.review)) throw new Error('review.owner');
    const review = value.review;
    if (!object(review.inventory) || !Array.isArray(review.inventory.entries) || typeof review.inventory.truncated !== 'boolean') throw new Error('review.invalid');
    const entries = review.inventory.entries.map(entry => {
        if (!object(entry) || typeof entry.path !== 'string' || !entry.path || typeof entry.index_status !== 'string' || typeof entry.worktree_status !== 'string') throw new Error('review.invalid');
        return {path: entry.path, index: entry.index_status, worktree: entry.worktree_status};
    });
    const diff = (value: unknown) => {
        if (!object(value) || (value.text !== null && typeof value.text !== 'string') || (value.error !== null && typeof value.error !== 'string')
            || (value.text === null) === (value.error === null)) throw new Error('review.invalid');
        return {text: value.text as string | null, failed: value.error !== null};
    };
    return {
        root: value.workspace_root,
        isGitRepository: true,
        isSessionSandbox,
        truncated: value.truncated === true || review.inventory.truncated
            || (object(review.staged) && review.staged.truncated === true)
            || (object(review.unstaged) && review.unstaged.truncated === true),
        failed: Boolean(review.inventory.error || value.error),
        entries,
        files: [],
        staged: diff(review.staged),
        unstaged: diff(review.unstaged),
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

export type DiffLineKind = 'context' | 'add' | 'delete' | 'meta';

export interface DiffLine {
    kind: DiffLineKind;
    content: string;
    oldLine: number | null;
    newLine: number | null;
}

export interface DiffHunk {
    header: string;
    oldStart: number;
    oldCount: number;
    newStart: number;
    newCount: number;
    lines: DiffLine[];
}

export type FileDiffStatus = 'M' | 'A' | 'D' | 'R' | 'C' | 'U';

export interface ParsedFileDiff {
    path: string;
    oldPath?: string;
    status: FileDiffStatus;
    additions: number;
    deletions: number;
    isBinary: boolean;
    hunks: DiffHunk[];
    rawText: string;
}

export type GitFileGroup = 'staged' | 'unstaged' | 'untracked';
export type GitBadgeTone = 'modified' | 'added' | 'deleted' | 'renamed' | 'untracked' | 'conflicted';

export interface GitBadgeInfo {
    letter: 'M' | 'A' | 'D' | 'R' | 'C' | 'U' | '!';
    tone: GitBadgeTone;
    group: GitFileGroup;
    statusKey: string;
}

const HUNK_HEADER_RE = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/;
const GIT_ESCAPES: Record<string, string> = {
    a: '\x07', b: '\b', f: '\f', n: '\n', r: '\r', t: '\t', v: '\v', '"': '"', '\\': '\\',
};

function unquoteGitPath(raw: string): string {
    // Git C-quotes literal tabs, newlines, backslashes and sometimes UTF-8
    // bytes. Spaces outside the quotes may be part of the filename.
    if (!raw.startsWith('"') || !raw.endsWith('"')) return raw;
    return raw.slice(1, -1).replace(/(?:\\[0-3][0-7]{2})+|\\./g, escape => {
        if (escape.length === 2) return GIT_ESCAPES[escape[1]] ?? escape;
        const bytes = new Uint8Array(escape.length / 4);
        for (let i = 0; i < bytes.length; ++i) bytes[i] = Number.parseInt(escape.slice(4 * i + 1, 4 * i + 4), 8);
        return new TextDecoder().decode(bytes);
    });
}

function stripDiffPrefix(raw: string): string {
    const clean = unquoteGitPath(raw);
    return clean.startsWith('a/') || clean.startsWith('b/') ? clean.slice(2) : clean;
}

function diffHeaderPaths(header: string): [string, string] | null {
    // A path may itself include " b/". Split matching old and new paths at
    // the centre. A rename or copy will also have explicit from/to headers.
    const middle = (header.length - 1) / 2;
    if (Number.isInteger(middle) && header[middle] === ' ') {
        const old = stripDiffPrefix(header.slice(0, middle));
        if (old === stripDiffPrefix(header.slice(middle + 1))) return [old, old];
    }
    const match = /^(?:"((?:[^"\\]|\\.)*)"|(a\/.*?)) ("b\/.*"|b\/.*)$/.exec(header);
    if (!match) return null;
    return [stripDiffPrefix(match[2] ?? '"' + match[1] + '"'), stripDiffPrefix(match[3])];
}

export function parseUnifiedDiffByFile(diffText: string | null | undefined): ParsedFileDiff[] {
    if (!diffText || !diffText.trim()) return [];
    const lines = diffText.split('\n');

    const blocks: string[][] = [];
    let current: string[] = [];

    for (const line of lines) {
        if (line.startsWith('diff --git ')) {
            if (current.length > 0) {
                current.push(''); // preserve the newline before the next file when copying
                blocks.push(current);
            }
            current = [line];
        } else if (
            current.length === 0 &&
            (line.startsWith('--- ') || line.startsWith('@@ '))
        ) {
            current = [line];
        } else if (current.length > 0) {
            current.push(line);
        }
    }
    if (current.length > 0) blocks.push(current);

    const parsedFiles: ParsedFileDiff[] = [];

    for (const block of blocks) {
        let path = '';
        let oldPath: string | undefined;
        let status: FileDiffStatus = 'M';
        let isBinary = false;
        let additions = 0;
        let deletions = 0;
        const hunks: DiffHunk[] = [];
        let activeHunk: DiffHunk | null = null;
        let oldLine = 0;
        let newLine = 0;

        for (let i = 0; i < block.length; i += 1) {
            const line = block[i].endsWith('\r') ? block[i].slice(0, -1) : block[i];

            if (!activeHunk && line.startsWith('diff --git ')) {
                const match = diffHeaderPaths(line.slice('diff --git '.length));
                if (match) {
                    const [aPath, bPath] = match;
                    path = bPath;
                    if (aPath !== bPath) oldPath = aPath;
                }
                continue;
            }

            if (!activeHunk) {
                if (line.startsWith('new file mode ')) {
                    status = 'A';
                    continue;
                }
                if (line.startsWith('deleted file mode ')) {
                    status = 'D';
                    continue;
                }
                if (line.startsWith('rename from ')) {
                    status = 'R';
                    oldPath = unquoteGitPath(line.slice('rename from '.length));
                    continue;
                }
                if (line.startsWith('rename to ')) {
                    status = 'R';
                    path = unquoteGitPath(line.slice('rename to '.length));
                    continue;
                }
                if (line.startsWith('copy from ')) {
                    status = 'C';
                    oldPath = unquoteGitPath(line.slice('copy from '.length));
                    continue;
                }
                if (line.startsWith('copy to ')) {
                    status = 'C';
                    path = unquoteGitPath(line.slice('copy to '.length));
                    continue;
                }
                if (
                    line.startsWith('Binary files ') ||
                    line === 'GIT binary patch'
                ) {
                    isBinary = true;
                    continue;
                }
                if (line.startsWith('--- ')) {
                    const candidate = stripDiffPrefix(line.slice(4).split('\t', 1)[0]);
                    if (candidate === '/dev/null') {
                        status = 'A';
                    } else if (!oldPath && !path) {
                        oldPath = candidate;
                    }
                    continue;
                }
                if (line.startsWith('+++ ')) {
                    const candidate = stripDiffPrefix(line.slice(4).split('\t', 1)[0]);
                    if (candidate === '/dev/null') {
                        status = 'D';
                        if (!path && oldPath) path = oldPath;
                    } else {
                        path = candidate;
                    }
                    continue;
                }
                if (
                    line.startsWith('index ') ||
                    line.startsWith('old mode ') ||
                    line.startsWith('new mode ') ||
                    line.startsWith('similarity index ') ||
                    line.startsWith('dissimilarity index ')
                ) {
                    continue;
                }
            }

            const hunkMatch = HUNK_HEADER_RE.exec(line);
            if (hunkMatch) {
                const oldStart = Number(hunkMatch[1]);
                const oldCount = hunkMatch[2] !== undefined ? Number(hunkMatch[2]) : 1;
                const newStart = Number(hunkMatch[3]);
                const newCount = hunkMatch[4] !== undefined ? Number(hunkMatch[4]) : 1;
                oldLine = oldStart;
                newLine = newStart;
                activeHunk = {
                    header: line,
                    oldStart,
                    oldCount,
                    newStart,
                    newCount,
                    lines: [],
                };
                hunks.push(activeHunk);
                continue;
            }

            if (activeHunk) {
                if (line.startsWith('+')) {
                    additions += 1;
                    activeHunk.lines.push({
                        kind: 'add',
                        content: line.slice(1),
                        oldLine: null,
                        newLine,
                    });
                    newLine += 1;
                } else if (line.startsWith('-')) {
                    deletions += 1;
                    activeHunk.lines.push({
                        kind: 'delete',
                        content: line.slice(1),
                        oldLine,
                        newLine: null,
                    });
                    oldLine += 1;
                } else if (line.startsWith(' ')) {
                    activeHunk.lines.push({
                        kind: 'context',
                        content: line.slice(1),
                        oldLine,
                        newLine,
                    });
                    oldLine += 1;
                    newLine += 1;
                } else if (line.startsWith('\\ ')) {
                    activeHunk.lines.push({
                        kind: 'meta',
                        content: line,
                        oldLine: null,
                        newLine: null,
                    });
                } else if (line === '' && i === block.length - 1) {
                    // Trailing newline at end of diff block.
                }
            }
        }

        if (!path && oldPath) path = oldPath;
        if (!path) continue;
        parsedFiles.push({
            path,
            oldPath: oldPath && oldPath !== path ? oldPath : undefined,
            status,
            additions,
            deletions,
            isBinary,
            hunks,
            rawText: block.join('\n'),
        });
    }

    return parsedFiles;
}

export function splitPathForDisplay(fullPath: string): { fileName: string; dirPath: string } {
    const normalized = fullPath; // Git paths use / on every platform.
    const lastSlash = normalized.lastIndexOf('/');
    if (lastSlash < 0) {
        return { fileName: normalized, dirPath: '' };
    }
    return {
        fileName: normalized.slice(lastSlash + 1),
        dirPath: normalized.slice(0, lastSlash),
    };
}

export function classifyGitEntryBadge(index: string, worktree: string): GitBadgeInfo {
    const idx = index.trim();
    const wt = worktree.trim();
    const code = `${idx}${wt}`;

    if (code === '??' || idx === '?' || wt === '?') {
        return {
            letter: 'U',
            tone: 'untracked',
            group: 'untracked',
            statusKey: 'chatInspector.gitUntracked',
        };
    }

    const isStagedOnly = idx !== '' && idx !== '.' && (wt === '' || wt === '.');
    const group: GitFileGroup = isStagedOnly ? 'staged' : 'unstaged';

    if (code.includes('U') || code === 'AA' || code === 'DD') {
        return { letter: '!', tone: 'conflicted', group, statusKey: 'chatInspector.gitConflicted' };
    }
    if (code.includes('R')) {
        return { letter: 'R', tone: 'renamed', group, statusKey: 'chatInspector.gitRenamed' };
    }
    if (code.includes('C')) {
        return { letter: 'C', tone: 'renamed', group, statusKey: 'chatInspector.gitCopied' };
    }
    if (code.includes('A')) {
        return { letter: 'A', tone: 'added', group, statusKey: 'chatInspector.gitAdded' };
    }
    if (code.includes('D')) {
        return { letter: 'D', tone: 'deleted', group, statusKey: 'chatInspector.gitDeleted' };
    }
    if (code.includes('M')) {
        return { letter: 'M', tone: 'modified', group, statusKey: 'chatInspector.gitModified' };
    }
    return { letter: 'M', tone: 'modified', group, statusKey: 'chatInspector.gitChanged' };
}

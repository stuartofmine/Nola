/** Core reads Git's status and patches. A client only cuts the text of one file into lines. */
export interface ChangedFile {
    id: string; path: string; name: string; folder: string; from: string | null;
    mark: string; tone: string; state: string; note: string | null;
    added: number; removed: number; patch: string;
}
export interface ChangeGroup { id: string; label: string; files: ChangedFile[] }
export interface ChangeList { count: number; added: number; removed: number; summary: string; groups: ChangeGroup[] }

export interface DiffLine { kind: 'context' | 'add' | 'delete' | 'meta'; content: string; oldLine: number | null; newLine: number | null }
export interface DiffHunk { header: string; lines: DiffLine[] }

const HUNK = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/;

export function readHunks(patch: string): DiffHunk[] {
    const hunks: DiffHunk[] = [];
    let oldLine = 0, newLine = 0;
    for (const row of patch.split('\n')) {
        const line = row.endsWith('\r') ? row.slice(0, -1) : row;
        const start = HUNK.exec(line);
        if (start) {
            [oldLine, newLine] = [Number(start[1]), Number(start[2])];
            hunks.push({ header: line, lines: [] });
            continue;
        }
        const lines = hunks.at(-1)?.lines;
        if (!lines || !line) continue;
        const content = line.slice(1);
        if (line[0] === '+') lines.push({ kind: 'add', content, oldLine: null, newLine: newLine++ });
        else if (line[0] === '-') lines.push({ kind: 'delete', content, oldLine: oldLine++, newLine: null });
        else if (line[0] === ' ') lines.push({ kind: 'context', content, oldLine: oldLine++, newLine: newLine++ });
        else if (line[0] === '\\') lines.push({ kind: 'meta', content: line, oldLine: null, newLine: null });
    }
    return hunks;
}

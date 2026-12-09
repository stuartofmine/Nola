import test from 'node:test';
import assert from 'node:assert/strict';
import {
    classifyGitEntryBadge,
    parseUnifiedDiffByFile,
    splitPathForDisplay,
} from './diffParser.ts';

test('parseUnifiedDiffByFile parses multi-file diffs, strips boilerplate, and tracks dual line numbers', () => {
    const rawDiff = [
        'diff --git a/src/app.ts b/src/app.ts',
        'index 1111111..2222222 100644',
        '--- a/src/app.ts',
        '+++ b/src/app.ts',
        '@@ -10,4 +10,5 @@ export function run() {',
        ' const a = 1;',
        '-const b = 2;',
        '+const b = 20;',
        '+const c = 30;',
        ' return a + b;',
        '\\ No newline at end of file',
        'diff --git a/src/newFile.ts b/src/newFile.ts',
        'new file mode 100644',
        'index 0000000..3333333',
        '--- /dev/null',
        '+++ b/src/newFile.ts',
        '@@ -0,0 +1,2 @@',
        '+export const hello = "world";',
        '+export const count = 1;',
        'diff --git a/assets/logo.png b/assets/logo.png',
        'index 4444444..5555555 100644',
        'Binary files a/assets/logo.png and b/assets/logo.png differ',
    ].join('\n');

    const files = parseUnifiedDiffByFile(rawDiff);
    assert.equal(files.length, 3);

    const app = files[0];
    assert.equal(app.path, 'src/app.ts');
    assert.equal(app.status, 'M');
    assert.equal(app.additions, 2);
    assert.equal(app.deletions, 1);
    assert.equal(app.isBinary, false);
    assert.equal(app.hunks.length, 1);
    assert.deepEqual(
        app.hunks[0].lines.map(l => [l.kind, l.oldLine, l.newLine, l.content]),
        [
            ['context', 10, 10, 'const a = 1;'],
            ['delete', 11, null, 'const b = 2;'],
            ['add', null, 11, 'const b = 20;'],
            ['add', null, 12, 'const c = 30;'],
            ['context', 12, 13, 'return a + b;'],
            ['meta', null, null, '\\ No newline at end of file'],
        ],
    );

    const added = files[1];
    assert.equal(added.path, 'src/newFile.ts');
    assert.equal(added.status, 'A');
    assert.equal(added.additions, 2);
    assert.equal(added.deletions, 0);

    const bin = files[2];
    assert.equal(bin.path, 'assets/logo.png');
    assert.equal(bin.isBinary, true);
    assert.equal(bin.hunks.length, 0);
});

test('parseUnifiedDiffByFile handles renames, deletions, and empty inputs', () => {
    assert.deepEqual(parseUnifiedDiffByFile(''), []);
    assert.deepEqual(parseUnifiedDiffByFile(null), []);

    const renameDiff = [
        'diff --git a/old/name.ts b/new/name.ts',
        'similarity index 95%',
        'rename from old/name.ts',
        'rename to new/name.ts',
        '--- a/old/name.ts',
        '+++ b/new/name.ts',
        '@@ -1,1 +1,1 @@',
        '-export const x = 1;',
        '+export const x = 2;',
    ].join('\n');

    const [renamed] = parseUnifiedDiffByFile(renameDiff);
    assert.equal(renamed.status, 'R');
    assert.equal(renamed.oldPath, 'old/name.ts');
    assert.equal(renamed.path, 'new/name.ts');
    assert.equal(renamed.additions, 1);
    assert.equal(renamed.deletions, 1);
});

test('splitPathForDisplay and classifyGitEntryBadge return semantic colors and groups', () => {
    assert.deepEqual(splitPathForDisplay('apps/web/src/App.svelte'), {
        fileName: 'App.svelte',
        dirPath: 'apps/web/src',
    });
    assert.deepEqual(splitPathForDisplay('README.md'), {
        fileName: 'README.md',
        dirPath: '',
    });

    const modified = classifyGitEntryBadge(' ', 'M');
    assert.equal(modified.letter, 'M');
    assert.equal(modified.tone, 'modified');
    assert.equal(modified.group, 'unstaged');

    const stagedAdd = classifyGitEntryBadge('A', ' ');
    assert.equal(stagedAdd.letter, 'A');
    assert.equal(stagedAdd.tone, 'added');
    assert.equal(stagedAdd.group, 'staged');

    const deleted = classifyGitEntryBadge(' ', 'D');
    assert.equal(deleted.letter, 'D');
    assert.equal(deleted.tone, 'deleted');

    const renamed = classifyGitEntryBadge('R', ' ');
    assert.equal(renamed.letter, 'R');
    assert.equal(renamed.tone, 'renamed');
    assert.equal(renamed.group, 'staged');

    const untracked = classifyGitEntryBadge('?', '?');
    assert.equal(untracked.letter, 'U');
    assert.equal(untracked.tone, 'untracked');
    assert.equal(untracked.group, 'untracked');
});

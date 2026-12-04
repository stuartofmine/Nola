import test from 'node:test';
import assert from 'node:assert/strict';
import {
    buildGithubSkillInstallPayload,
    parseGithubSkillInstallResponse,
    parseGithubSkillSearchResponse,
} from './githubSkills.ts';

test('parseGithubSkillSearchResponse parses valid results and ignores malformed entries', () => {
    const parsed = parseGithubSkillSearchResponse({
        ok: true,
        results: [
            {
                repo: 'alice/nola-skill-audit',
                description: 'Security audit workflow',
                stars: 42,
                url: 'https://github.com/alice/nola-skill-audit',
                default_branch: 'main',
                updated_at: '2026-12-01T00:00:00Z',
            },
            { repo: '  ', stars: 10 },
            null,
            { repo: 'bob/minimal', stars: -5 },
        ],
    });
    assert.deepEqual(parsed, [
        {
            repo: 'alice/nola-skill-audit',
            description: 'Security audit workflow',
            stars: 42,
            url: 'https://github.com/alice/nola-skill-audit',
            default_branch: 'main',
            updated_at: '2026-12-01T00:00:00Z',
        },
        {
            repo: 'bob/minimal',
            description: '',
            stars: 0,
            url: '',
            default_branch: '',
            updated_at: '',
        },
    ]);
    assert.deepEqual(parseGithubSkillSearchResponse(null), []);
    assert.deepEqual(parseGithubSkillSearchResponse({ results: 'invalid' }), []);
});

test('buildGithubSkillInstallPayload trims inputs and omits empty optional fields', () => {
    assert.deepEqual(
        buildGithubSkillInstallPayload({ source: '  alice/skill-repo  ', skillPath: '   ', ref: '' }),
        { source: 'alice/skill-repo' },
    );
    assert.deepEqual(
        buildGithubSkillInstallPayload({
            source: 'https://github.com/alice/monorepo',
            skillPath: 'skills/audit',
            ref: 'main',
        }),
        {
            source: 'https://github.com/alice/monorepo',
            skill_path: 'skills/audit',
            ref: 'main',
        },
    );
});

test('parseGithubSkillInstallResponse extracts installed skill metadata with safe fallbacks', () => {
    assert.deepEqual(
        parseGithubSkillInstallResponse(
            { ok: true, installed: { name: 'audit', description: 'Audit skill', repo: 'alice/audit' } },
            'alice/audit',
        ),
        { name: 'audit', description: 'Audit skill', repo: 'alice/audit' },
    );
    assert.deepEqual(
        parseGithubSkillInstallResponse({ ok: true }, 'alice/fallback'),
        { name: 'alice/fallback', description: undefined, repo: 'alice/fallback' },
    );
});

// SPDX-License-Identifier: Apache-2.0
import test from 'node:test';
import assert from 'node:assert/strict';
import {
    CONVERSATION_CAPABILITY_GROUPS,
    DATA_TRUST_TIERS,
    TOOL_DOMAINS,
    fetchConversationAccess,
    fetchSecurityPolicy,
    isCapabilityAllowed,
    isConversationAccessOverridden,
    parseConversationAccessSnapshot,
    parsePrefixLines,
    parseSecurityPolicySnapshot,
    patchConversationAccess,
    patchSecurityPolicy,
    revokeSecurityRule,
    toggleCapabilityBlocked,
    trustTierBadgeMeta,
    type SecurityApiFetcher,
} from './securityPolicy.ts';
import { resolveSettingsCategory, settingsCategories } from './settingsCategories.ts';
import { supportedLocales, t } from './i18n.ts';

test('fetchSecurityPolicy, patchSecurityPolicy, and revokeSecurityRule call canonical endpoints', async () => {
    const calls: Array<{ path: string; method?: string; body?: string }> = [];
    const mockFetcher: SecurityApiFetcher = async <T>(path: string, options?: RequestInit): Promise<T> => {
        calls.push({
            path,
            method: options?.method,
            body: typeof options?.body === 'string' ? options.body : undefined,
        });
        return {
            schema_version: 1,
            default_local_trust_tier: 'local_trusted',
            default_cloud_trust_tier: 'controlled_cloud',
            pii_redaction_mode: 'always',
            auto_recall_memory: true,
            memory_host_allowed: true,
            retrieval_default: false,
            permission_profile: 'workspace_auto',
            tool_domains: {
                files: 'allow',
                shell: 'ask',
                network: 'allow',
                mcp: 'ask',
                browser_desktop: 'deny',
                external_agents: 'ask',
            },
            enable_local_dev_tools: true,
            default_workspace_dir: '/tmp/workspace',
            allowed_dirs: ['/tmp/shared'],
            permission_rules: [
                {
                    id: 'rule-1',
                    action: 'allow',
                    tool_pattern: 'bash',
                    resource_pattern: 'bash_prefix:cargo test',
                    enabled: true,
                },
            ],
            bash_prefixes: ['cargo test', 'git status'],
        } as T;
    };

    const fetched = await fetchSecurityPolicy({}, mockFetcher);
    assert.equal(fetched.schema_version, 1);
    assert.equal(fetched.pii_redaction_mode, 'always');
    assert.equal(fetched.permission_profile, 'workspace_auto');
    assert.equal(fetched.tool_domains.browser_desktop, 'deny');
    assert.equal(fetched.permission_rules.length, 1);
    assert.equal(calls[0].path, '/api/security/policy');
    assert.equal(calls[0].method, 'GET');

    await patchSecurityPolicy({ pii_redaction_mode: 'never', tool_domains: { network: 'deny' } }, {}, mockFetcher);
    assert.equal(calls[1].path, '/api/security/policy');
    assert.equal(calls[1].method, 'PATCH');
    assert.deepEqual(JSON.parse(calls[1].body || '{}'), {
        pii_redaction_mode: 'never',
        tool_domains: { network: 'deny' },
    });

    await revokeSecurityRule('rule/1', {}, mockFetcher);
    assert.equal(calls[2].path, '/api/security/policy/rules/rule%2F1');
    assert.equal(calls[2].method, 'DELETE');

    await revokeSecurityRule(undefined, {}, mockFetcher);
    assert.equal(calls[3].path, '/api/security/policy/rules');
    assert.equal(calls[3].method, 'DELETE');
});

test('parseSecurityPolicySnapshot supports nested sections and normalizes unknown values safely', () => {
    const snap = parseSecurityPolicySnapshot({
        schema_version: 1,
        data_boundary: {
            default_local_trust_tier: 'invalid_tier',
            default_cloud_trust_tier: 'strict_isolated',
            pii_redaction_mode: 'unknown',
            auto_recall_memory: false,
            retrieval_default: true,
            connections: [
                { id: 'conn-1', name: 'OpenAI', kind: 'cloud_api', trust_tier: 'controlled_cloud' },
                { id: 'conn-2', name: 'Local Ollama', kind: 'local', trust_tier: 'local_trusted' },
            ],
            data_sources: [
                { id: 'ds-1', name: 'Notes', cloud_disclosure: 'allow-cloud-context' },
                { id: 'ds-2', name: 'Private Tax', cloud_disclosure: 'local-only' },
            ],
        },
        tool_permissions: {
            permission_profile: 'bogus_mode',
            tool_domains: {
                files: 'allow',
                shell: 'invalid',
                network: 'deny',
            },
            enable_local_dev_tools: true,
            shared_root_dirs: ['/a', '/b'],
        },
        saved_rules: {
            rules: [{ tool: 'read_file', resource: 'exact:/a/foo.txt' }],
            bash_prefixes: ['npm test'],
        },
    });

    assert.equal(snap.default_local_trust_tier, 'local_trusted');
    assert.equal(snap.default_cloud_trust_tier, 'strict_isolated');
    assert.equal(snap.pii_redaction_mode, 'auto');
    assert.equal(snap.permission_profile, 'cautious');
    assert.equal(snap.tool_domains.files, 'allow');
    assert.equal(snap.tool_domains.shell, 'ask');
    assert.equal(snap.tool_domains.network, 'deny');
    assert.equal(snap.connections.length, 2);
    assert.equal(snap.data_sources[0].allow_cloud_context, true);
    assert.equal(snap.data_sources[1].allow_cloud_context, false);
    assert.deepEqual(snap.allowed_dirs, ['/a', '/b']);
    assert.equal(snap.permission_rules.length, 1);
    assert.equal(snap.permission_rules[0].tool_pattern, 'read_file');
    assert.deepEqual(snap.bash_prefixes, ['npm test']);
});

test('trustTierBadgeMeta maps all 3 trust tiers cleanly', () => {
    for (const tier of DATA_TRUST_TIERS) {
        const meta = trustTierBadgeMeta(tier);
        assert.equal(meta.tier, tier);
        assert.ok(meta.labelKey.startsWith('securityPolicy.trustTier.'));
        assert.ok(meta.descriptionKey.startsWith('securityPolicy.trustTierDesc.'));
    }
    assert.equal(trustTierBadgeMeta('local_trusted').tone, 'trusted');
    assert.equal(trustTierBadgeMeta('controlled_cloud').tone, 'controlled');
    assert.equal(trustTierBadgeMeta('strict_isolated').tone, 'isolated');
});

test('fetchConversationAccess, patchConversationAccess, and override helpers work end-to-end', async () => {
    const calls: Array<{ path: string; method?: string; body?: string }> = [];
    const mockFetcher: SecurityApiFetcher = async <T>(path: string, options?: RequestInit): Promise<T> => {
        calls.push({
            path,
            method: options?.method,
            body: typeof options?.body === 'string' ? options.body : undefined,
        });
        if (options?.method === 'PATCH') {
            return {
                conversation_id: 'conv/123',
                blocked: ['web', 'clipboard'],
                blocked_tools: ['web_search', 'device_clipboard_read'],
                blocked_context_kinds: ['web_retrieval'],
            } as T;
        }
        return {
            conversation_id: 'conv/123',
            blocked: [],
            blocked_tools: [],
            blocked_context_kinds: [],
        } as T;
    };

    const initial = await fetchConversationAccess('conv/123', {}, mockFetcher);
    assert.equal(calls[0].path, '/api/chat/conversations/conv%2F123/access');
    assert.equal(calls[0].method, 'GET');
    assert.equal(isConversationAccessOverridden(initial), false);
    assert.equal(isCapabilityAllowed(initial, 'web'), true);

    const updated = await patchConversationAccess('conv/123', { group: 'web', allowed: false }, {}, mockFetcher);
    assert.equal(calls[1].path, '/api/chat/conversations/conv%2F123/access');
    assert.equal(calls[1].method, 'PATCH');
    assert.deepEqual(JSON.parse(calls[1].body || '{}'), { group: 'web', allowed: false });
    assert.equal(isConversationAccessOverridden(updated), true);
    assert.equal(isCapabilityAllowed(updated, 'web'), false);
    assert.equal(isCapabilityAllowed(updated, 'memory'), true);

    assert.deepEqual(toggleCapabilityBlocked(['web'], 'memory'), ['web', 'memory']);
    assert.deepEqual(toggleCapabilityBlocked(['web', 'memory'], 'web'), ['memory']);

    const parsedFallback = parseConversationAccessSnapshot({ blocked: ['location', 'unknown', 'location'] }, 'c-1');
    assert.equal(parsedFallback.conversation_id, 'c-1');
    assert.deepEqual(parsedFallback.blocked, ['location']);
    assert.equal(parsedFallback.is_overridden, true);
});

test('parsePrefixLines trims and deduplicates lines', () => {
    assert.deepEqual(parsePrefixLines('  cargo test \n\ngit status\ncargo test\n'), ['cargo test', 'git status']);
});

test('settingsCategories includes permissions and resolves aliases', () => {
    assert.ok(settingsCategories.includes('permissions'));
    assert.ok(!settingsCategories.includes('data' as never));
    assert.equal(resolveSettingsCategory('permissions'), 'permissions');
    assert.equal(resolveSettingsCategory('security'), 'permissions');
    assert.equal(resolveSettingsCategory('permissions_and_data'), 'permissions');
    assert.equal(resolveSettingsCategory('data'), 'permissions');
});

test('securityPolicy and conversationAccess keys localize cleanly across all 9 locales', () => {
    assert.equal(t('zh-Hans', 'settings.category.permissions'), '权限与数据');
    assert.equal(t('en', 'settings.category.permissions'), 'Permissions & Data');
    assert.equal(t('zh-Hans', 'conversationAccess.title'), '当前会话权限覆盖');
    assert.equal(
        t('zh-Hans', 'conversationAccess.pillAria', { capability: '联网', status: '已拦截' }),
        '联网：已拦截',
    );
    for (const lang of supportedLocales) {
        for (const domain of TOOL_DOMAINS) {
            const label = t(lang, `securityPolicy.domain.${domain}`);
            assert.ok(label && !label.startsWith('securityPolicy.'), `Missing ${lang} label for ${domain}`);
        }
        for (const group of CONVERSATION_CAPABILITY_GROUPS) {
            const label = t(lang, `conversationAccess.group.${group}`);
            assert.ok(label && !label.startsWith('conversationAccess.'), `Missing ${lang} label for ${group}`);
        }
    }
});

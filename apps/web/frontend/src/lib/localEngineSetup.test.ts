// SPDX-License-Identifier: Apache-2.0
import test from 'node:test';
import assert from 'node:assert/strict';
import {
    fetchLocalEngineStatus,
    removeLocalEngineRuntime,
    setupLocalEngine,
} from './api.ts';
import { supportedLocales, t } from './i18n.ts';
import { friendlyRuntimeLabel, normalizeEngineStatus } from './modelAcquisition.ts';

test('normalizeEngineStatus parses camelCase and snake_case runtime variant fields', () => {
    const camel = normalizeEngineStatus({
        engine: 'llama.cpp',
        ready: true,
        canInstall: true,
        reason: 'ready',
        availableVariants: [
            { id: 'win-x64-cuda-13.3', label: 'Windows x64 (CUDA 13.3)', backend: 'cuda', architecture: 'x64', recommended: true },
            { id: 'win-x64-vulkan', label: 'Windows x64 (Vulkan)', backend: 'vulkan', architecture: 'x64' },
        ],
        recommendedVariant: 'win-x64-cuda-13.3',
        installedVariant: 'win-x64-cuda-13.3',
        releaseTag: 'b9631',
        managed: true,
    });
    assert.ok(camel);
    assert.equal(camel.ready, true);
    assert.equal(camel.managed, true);
    assert.equal(camel.releaseTag, 'b9631');
    assert.equal(camel.recommendedVariant, 'win-x64-cuda-13.3');
    assert.equal(camel.installedVariant, 'win-x64-cuda-13.3');
    assert.equal(camel.availableVariants?.length, 2);
    assert.equal(camel.availableVariants?.[0].recommended, true);

    const snake = normalizeEngineStatus({
        engine: 'llama.cpp',
        ready: false,
        can_install: true,
        guide_url: 'https://github.com/ggml-org/llama.cpp',
        reason: 'installable',
        available_variants: [
            { id: 'win-arm64-cpu', name: 'Windows ARM64 (CPU)', backend: 'cpu', arch: 'arm64' },
        ],
        recommended_variant: 'win-arm64-cpu',
        installed_variant: null,
        release_tag: 'b9631',
        managed: false,
    });
    assert.ok(snake);
    assert.equal(snake.ready, false);
    assert.equal(snake.canInstall, true);
    assert.equal(snake.recommendedVariant, 'win-arm64-cpu');
    assert.equal(snake.installedVariant, null);
    assert.equal(snake.releaseTag, 'b9631');
    assert.equal(snake.managed, false);
    assert.equal(snake.availableVariants?.[0].label, 'Windows ARM64 (CPU)');
    assert.equal(snake.availableVariants?.[0].architecture, 'arm64');
});

test('local engine API helpers hit canonical endpoints with variant and DELETE support', async () => {
    const calls: Array<{ path: string; options?: RequestInit }> = [];
    const mockClient = async <T>(path: string, options?: RequestInit): Promise<T> => {
        calls.push({ path, options });
        return {
            engineStatus: {
                engine: 'llama.cpp',
                ready: path.includes('setup-engine'),
                canInstall: true,
                reason: path.includes('setup-engine') ? 'ready' : 'installable',
                availableVariants: [
                    { id: 'win-x64-cuda', label: 'Windows x64 (CUDA)', recommended: true },
                ],
                recommendedVariant: 'win-x64-cuda',
                installedVariant: path.includes('setup-engine') ? 'win-x64-cuda' : null,
                releaseTag: 'b9631',
                managed: path.includes('setup-engine'),
            },
        } as T;
    };

    const statusRes = await fetchLocalEngineStatus('llama.cpp', { client: mockClient });
    assert.equal(calls[0].path, '/api/local-models/engine-status?engine=llama.cpp');
    assert.equal(statusRes.engineStatus?.recommendedVariant, 'win-x64-cuda');

    const setupRes = await setupLocalEngine('llama.cpp', {
        optInInstall: true,
        variant: 'win-x64-cuda',
        client: mockClient,
    });
    assert.equal(calls[1].path, '/api/local-models/setup-engine');
    assert.equal(calls[1].options?.method, 'POST');
    assert.deepEqual(JSON.parse(String(calls[1].options?.body)), {
        engine: 'llama.cpp',
        opt_in_install: true,
        variant: 'win-x64-cuda',
    });
    assert.equal(setupRes.engineStatus?.ready, true);
    assert.equal(setupRes.engineStatus?.managed, true);

    const removeRes = await removeLocalEngineRuntime('llama.cpp', { client: mockClient });
    assert.equal(calls[2].path, '/api/local-models/engine-runtime?engine=llama.cpp');
    assert.equal(calls[2].options?.method, 'DELETE');
    assert.equal(removeRes.engineStatus?.ready, false);
});

test('friendlyRuntimeLabel hides on_demand sentinel and preserves concrete accelerators', () => {
    assert.equal(friendlyRuntimeLabel('on_demand', 'x64', 'en'), '');
    assert.equal(friendlyRuntimeLabel('vulkan', 'x64', 'en'), 'GPU accelerated (Vulkan)');
    assert.equal(friendlyRuntimeLabel('cuda', 'x64', 'zh-Hans'), 'GPU 加速 (CUDA)');
});

test('local engine setup runtime UI copy is localized across all 9 locales with real non-English output', () => {
    const keys = [
        'local.setup.runtimeTitle',
        'local.setup.statusReady',
        'local.setup.statusNotInstalled',
        'local.setup.variantLabel',
        'local.setup.recommendedTag',
        'local.setup.downloadInstall',
        'local.setup.switchVariant',
        'local.setup.remove',
        'local.setup.confirmRemove',
        'local.setup.cancelRemove',
        'local.setup.downloadingRuntime',
        'local.setup.removingRuntime',
    ] as const;

    for (const loc of supportedLocales) {
        for (const key of keys) {
            const rendered = t(loc, key, { engine: 'llama.cpp' });
            assert.ok(rendered && rendered !== key, `${loc}.${key} must resolve`);
            assert.equal(rendered.includes('{engine}'), false, `${loc}.${key} must interpolate {engine}`);
            if (loc !== 'en') {
                assert.notEqual(rendered, t('en', key, { engine: 'llama.cpp' }), `${loc}.${key} must be localized`);
            }
        }
    }

    assert.equal(t('zh-Hans', 'local.setup.runtimeTitle', { engine: 'llama.cpp' }), '本地运行时（llama.cpp）');
    assert.equal(t('zh-Hans', 'local.setup.downloadInstall'), '下载并安装');
    assert.equal(t('zh-Hans', 'local.setup.downloadingRuntime', { engine: 'llama.cpp' }), '正在下载 llama.cpp 运行时…');
    assert.equal(t('ja', 'local.setup.switchVariant'), '種別を切り替え');
});

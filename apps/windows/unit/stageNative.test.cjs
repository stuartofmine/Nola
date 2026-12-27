// SPDX-License-Identifier: AGPL-3.0-only
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const stageScript = path.resolve(__dirname, '../scripts/stage-native.mjs');

test('stage-native.mjs stages lean on-demand runtime by default and cleans stale llama artifacts', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-stage-lean-'));
    try {
        const fakeCli = path.join(tmp, 'nola.exe');
        fs.writeFileSync(fakeCli, 'fake-nola-binary');

        const resourcesDir = path.join(tmp, 'resources');
        const binDir = path.join(resourcesDir, 'bin');
        const licensesDir = path.join(resourcesDir, 'licenses');
        fs.mkdirSync(binDir, { recursive: true });
        fs.mkdirSync(licensesDir, { recursive: true });
        // Seed stale artifacts from an earlier bundled build.
        fs.writeFileSync(path.join(binDir, 'llama-server.exe'), 'stale-llama');
        fs.writeFileSync(path.join(binDir, 'ggml-cuda.dll'), 'stale-dll');
        fs.writeFileSync(path.join(binDir, 'native-runtime.json'), 'stale-nested');
        fs.writeFileSync(path.join(licensesDir, 'llama.cpp.txt'), 'stale-license');

        const env = { ...process.env, NOLA_WINDOWS_CLI_PATH: fakeCli };
        delete env.NOLA_LLAMA_SERVER;
        delete env.NOLA_LLAMA_CPP_SOURCE;
        delete env.NOLA_LLAMA_BACKEND;
        delete env.NOLA_LLAMA_COMMIT;

        execFileSync(process.execPath, [stageScript, '--arch', 'x64', '--resources-dir', resourcesDir], { env });

        assert.equal(fs.readFileSync(path.join(binDir, 'nola.exe'), 'utf8'), 'fake-nola-binary');
        assert.equal(fs.existsSync(path.join(binDir, 'llama-server.exe')), false);
        assert.equal(fs.existsSync(path.join(binDir, 'ggml-cuda.dll')), false);
        assert.equal(fs.existsSync(path.join(binDir, 'native-runtime.json')), false);
        assert.equal(fs.existsSync(path.join(licensesDir, 'llama.cpp.txt')), false);
        assert.equal(fs.existsSync(licensesDir), true);

        const manifest = JSON.parse(fs.readFileSync(path.join(resourcesDir, 'native-runtime.json'), 'utf8'));
        assert.deepEqual(manifest, {
            architecture: 'x64',
            backend: 'on_demand',
            bundledLlama: false,
        });
    } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('stage-native.mjs stages bundled llama-server.exe, sibling DLLs, and license when NOLA_LLAMA_SERVER is set', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-stage-bundled-'));
    try {
        const fakeCli = path.join(tmp, 'nola.exe');
        fs.writeFileSync(fakeCli, 'fake-nola-binary');

        const llamaDir = path.join(tmp, 'llama-dist');
        fs.mkdirSync(llamaDir, { recursive: true });
        const fakeLlama = path.join(llamaDir, 'llama-server.exe');
        fs.writeFileSync(fakeLlama, 'fake-llama-server');
        fs.writeFileSync(path.join(llamaDir, 'ggml.dll'), 'fake-ggml-dll');

        const llamaSrc = path.join(tmp, 'llama-src');
        fs.mkdirSync(llamaSrc, { recursive: true });
        fs.writeFileSync(path.join(llamaSrc, 'LICENSE'), 'MIT License');

        const resourcesDir = path.join(tmp, 'resources');
        const env = {
            ...process.env,
            NOLA_WINDOWS_CLI_PATH: fakeCli,
            NOLA_LLAMA_SERVER: fakeLlama,
            NOLA_LLAMA_CPP_SOURCE: llamaSrc,
            NOLA_LLAMA_BACKEND: 'cuda',
            NOLA_LLAMA_COMMIT: 'deadbeef',
        };

        execFileSync(process.execPath, [stageScript, '--arch', 'x64', '--resources-dir', resourcesDir], { env });

        const binDir = path.join(resourcesDir, 'bin');
        assert.equal(fs.readFileSync(path.join(binDir, 'nola.exe'), 'utf8'), 'fake-nola-binary');
        assert.equal(fs.readFileSync(path.join(binDir, 'llama-server.exe'), 'utf8'), 'fake-llama-server');
        assert.equal(fs.readFileSync(path.join(binDir, 'ggml.dll'), 'utf8'), 'fake-ggml-dll');
        assert.equal(fs.readFileSync(path.join(resourcesDir, 'licenses', 'llama.cpp.txt'), 'utf8'), 'MIT License');

        const manifest = JSON.parse(fs.readFileSync(path.join(resourcesDir, 'native-runtime.json'), 'utf8'));
        assert.equal(manifest.architecture, 'x64');
        assert.equal(manifest.backend, 'cuda');
        assert.equal(manifest.bundledLlama, true);
        assert.equal(manifest.llamaCppCommit, 'deadbeef');
        assert.equal(typeof manifest.llamaCppRelease, 'string');
    } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

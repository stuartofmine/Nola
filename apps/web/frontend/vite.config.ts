import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { localeBundlesPlugin } from './src/lib/localeBundlesPlugin.ts';

// Tesseract resolves language files by their exact names under langPath.
function localOCRLanguages(): Plugin {
    const resolve = createRequire(import.meta.url).resolve;
    const files = ['chi_sim', 'eng'].map(code => {
        const name = code + '.traineddata.gz';
        const model = code === 'chi_sim' ? '4.0.0' : '4.0.0_best_int';
        const path = resolve(`@tesseract.js-data/${code}/${model}/${name}`);
        return { fileName: 'ocr/' + name, path };
    });
    return {
        name: 'nola-ocr-languages',
        generateBundle() {
            for (const { fileName, path } of files) {
                this.emitFile({ type: 'asset', fileName, source: readFileSync(path) });
            }
        },
        configureServer(server) {
            for (const { fileName, path } of files) {
                server.middlewares.use(server.config.base + fileName, (_req, res) => {
                    res.setHeader('Content-Type', 'application/octet-stream');
                    res.end(readFileSync(path));
                });
            }
        },
    };
}

export default defineConfig({
    plugins: [svelte(), localOCRLanguages(), localeBundlesPlugin()],
    base: '/ui/',
    build: { outDir: '../app/static/ui', emptyOutDir: true },
    server: { proxy: { '/api': 'http://127.0.0.1:5001' } },
});

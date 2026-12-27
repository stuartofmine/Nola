// SPDX-License-Identifier: AGPL-3.0-only
// Only loaded for pages Core could not read. All workers and language data
// are bundled with the client, including offline and LAN deployments.
import { MAX_PDF_OCR_PAGES } from './documentLimits';
import { getDocument, GlobalWorkerOptions } from 'pdfjs-dist';
import pdfWorker from 'pdfjs-dist/build/pdf.worker.min.mjs?url';
import { createWorker, OEM, PSM } from 'tesseract.js';
import workerPath from 'tesseract.js/dist/worker.min.js?url';
import corePath from 'tesseract.js-core/tesseract-core-lstm.wasm.js?url';

// The worker can report language-loading failures only via errorHandler.
// Release the composer even if a worker fails to reply during startup.
function startOCR(): ReturnType<typeof createWorker> {
    return new Promise((resolve, reject) => {
        let expired = false;
        const timeout = window.setTimeout(() => {
            expired = true;
            reject(new Error('OCR startup timeout'));
        }, 90_000);
        createWorker(['chi_sim', 'eng'], OEM.LSTM_ONLY, {
            langPath: new URL(import.meta.env.BASE_URL + 'ocr', window.location.origin).href,
            workerPath, corePath, workerBlobURL: false, cacheMethod: 'none',
            errorHandler: reject,
        }).then(worker => {
            if (expired) void worker.terminate();
            else resolve(worker);
        }, reject).finally(() => window.clearTimeout(timeout));
    });
}

export async function scanPDF(file: File, pages: number[]): Promise<{ page: number; text: string }[]> {
    GlobalWorkerOptions.workerSrc = pdfWorker;
    const task = getDocument({
        data: await file.arrayBuffer(),
        maxImageSize: 24_000_000,
        canvasMaxAreaInBytes: 24_000_000,
        useSystemFonts: false,
    });
    const sections: { page: number; text: string }[] = [];
    let worker: Awaited<ReturnType<typeof createWorker>> | undefined;
    try {
        const pdf = await task.promise;
        worker = await startOCR();
        await worker.setParameters({ tessedit_pageseg_mode: PSM.AUTO });
        for (const number of pages.slice(0, MAX_PDF_OCR_PAGES)) {
            const canvas = document.createElement('canvas');
            try {
                const page = await pdf.getPage(number);
                const { width, height } = page.getViewport({ scale: 1 });
                const longest = Math.max(width, height);
                if (!Number.isFinite(longest) || longest <= 0) continue;
                const viewport = page.getViewport({ scale: 1800 / longest });
                canvas.width = Math.ceil(viewport.width);
                canvas.height = Math.ceil(viewport.height);
                await page.render({ canvas, viewport }).promise;
                const { data } = await worker.recognize(canvas);
                if (data.text.trim()) sections.push({ page: number, text: data.text.trim() });
            } catch {
                // Keep all other pages, including Core's selectable text.
            } finally {
                canvas.width = canvas.height = 0;
                await pdf.cleanup();
            }
        }
        return sections;
    } finally {
        await worker?.terminate();
        await task.destroy();
    }
}

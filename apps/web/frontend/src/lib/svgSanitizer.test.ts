import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { sanitizeInlineSvg, svgSandboxDocument } from './svgSanitizer.ts';

describe('sanitizeInlineSvg', () => {
    it('preserves valid SVG and extracts viewBox dimensions', () => {
        const res = sanitizeInlineSvg(
            '<svg viewBox="0 0 800 450"><defs><linearGradient id="g1"/></defs><rect width="800" height="450" fill="url(#g1)"/></svg>',
        );
        assert.ok(res);
        assert.equal(res.width, 800);
        assert.equal(res.height, 450);
        assert.ok(res.svg.includes('xmlns="http://www.w3.org/2000/svg"'));
        assert.ok(res.svg.includes('url(#g1)'));
    });

    it('strips scripts, foreignObject, event handlers, javascript: hrefs, and external URLs', () => {
        const malicious = `
            <svg viewBox="0 0 400 200" onload="alert(1)">
                <script>alert('xss')</script>
                <foreignObject><div>evil</div></foreignObject>
                <a href="javascript:alert(2)"><rect onclick="evil()" width="100" height="50"/></a>
                <image xlink:href="https://evil.example/pixel.png" width="10" height="10"/>
                <style>@import url("https://evil.example/a.css"); rect { fill: url(https://evil.example/bg.png); }</style>
                <text x="10" y="20">Safe</text>
            </svg>
        `;
        const res = sanitizeInlineSvg(malicious);
        assert.ok(res);
        assert.ok(!res.svg.includes('<script'));
        assert.ok(!res.svg.includes('foreignObject'));
        assert.ok(!res.svg.includes('onload'));
        assert.ok(!res.svg.includes('onclick'));
        assert.ok(!res.svg.includes('javascript:'));
        assert.ok(!res.svg.includes('evil.example'));
        assert.ok(res.svg.includes('Safe'));
    });

    it('returns null for non-SVG text', () => {
        assert.equal(sanitizeInlineSvg('<div>not an svg</div>'), null);
    });

    it('builds strict CSP zero-script sandbox document', () => {
        const doc = svgSandboxDocument('<svg viewBox="0 0 100 100"></svg>', true);
        assert.ok(doc.includes("default-src 'none'"));
        assert.ok(!doc.includes('<script'));
    });
});

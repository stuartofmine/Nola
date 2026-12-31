/** Strict allowlist sanitizer & sandbox document builder for LLM-generated inline SVG blocks.
 * Blocks scripts, foreignObject, event handlers, javascript: URLs, and external network fetches. */

export interface SanitizedSvg {
    svg: string;
    width: number;
    height: number;
}

const FORBIDDEN_ELEMENTS_RE =
    /<\s*(script|foreignobject|iframe|object|embed|applet|audio|video|meta|link|base|form|input|button|textarea|select)\b[^>]*>[\s\S]*?<\s*\/\s*\1\s*>|<\s*(script|foreignobject|iframe|object|embed|applet|audio|video|meta|link|base|form|input|button|textarea|select)\b[^>]*\/?>/gi;

const EVENT_HANDLER_ATTR_RE = /\s+on[a-z0-9_-]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)/gi;
// Strict allowlist for href/src/action attributes in inline SVG: only local `#fragment` references
// are permitted (defeats entity-encoded `&#106;avascript:`, `data:`, and external fetches).
const NON_FRAGMENT_HREF_RE =
    /\s+(?:xlink:)?(?:href|src|action|formaction)\s*=\s*(?:"\s*(?!#)[^"]*"|'\s*(?!#)[^']*'|(?![#"'])[^\s>]+)/gi;
const EXTERNAL_CSS_URL_RE = /url\(\s*['"]?\s*(?!#)[^)]+\)/gi;
const CSS_IMPORT_RE = /@import\b[^;]*;?/gi;
const CSS_EXPRESSION_RE = /expression\s*\([^)]*\)/gi;

export function sanitizeInlineSvg(raw: string): SanitizedSvg | null {
    if (!raw || raw.length > 512_000) return null;
    const trimmed = raw
        .replace(/<\?xml[\s\S]*?\?>/gi, '')
        .replace(/<!DOCTYPE[\s\S]*?>/gi, '')
        .replace(/<!--[\s\S]*?-->/g, '')
        .trim();

    const startIdx = trimmed.search(/<svg\b/i);
    if (startIdx === -1) return null;
    // Match the LAST </svg> so valid nested <svg> diagrams are never truncated early.
    const rest = trimmed.slice(startIdx);
    let lastEndMatch: RegExpExecArray | null = null;
    const closeRe = /<\/svg\s*>/gi;
    let m: RegExpExecArray | null;
    while ((m = closeRe.exec(rest)) !== null) {
        lastEndMatch = m;
    }
    if (!lastEndMatch) return null;

    let svg = rest.slice(0, lastEndMatch.index + lastEndMatch[0].length);

    // Strip forbidden tags iteratively to defeat nested tag tricks (e.g. <scr<script>ipt>)
    let prev = '';
    for (let i = 0; i < 4 && svg !== prev; i++) {
        prev = svg;
        svg = svg.replace(FORBIDDEN_ELEMENTS_RE, '');
    }

    svg = svg
        .replace(EVENT_HANDLER_ATTR_RE, '')
        .replace(NON_FRAGMENT_HREF_RE, '')
        .replace(CSS_IMPORT_RE, '')
        .replace(EXTERNAL_CSS_URL_RE, 'none')
        .replace(CSS_EXPRESSION_RE, 'none');

    // Ensure xmlns is present on root <svg>
    if (!/\bxmlns\s*=/i.test(svg.slice(0, svg.indexOf('>') + 1))) {
        svg = svg.replace(/<svg\b/i, '<svg xmlns="http://www.w3.org/2000/svg"');
    }

    const { width, height } = extractSvgDimensions(svg);
    return { svg, width, height };
}

function extractSvgDimensions(svg: string): { width: number; height: number } {
    const openTag = svg.slice(0, svg.indexOf('>') + 1);
    const vbMatch = /\bviewBox\s*=\s*["']\s*([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)\s*["']/i.exec(
        openTag,
    );
    if (vbMatch) {
        const w = Number.parseFloat(vbMatch[3]);
        const h = Number.parseFloat(vbMatch[4]);
        if (Number.isFinite(w) && Number.isFinite(h) && w > 0 && h > 0) {
            return {
                width: Math.min(2400, Math.max(240, Math.round(w))),
                height: Math.min(1800, Math.max(140, Math.round(h))),
            };
        }
    }
    const wMatch = /\bwidth\s*=\s*["']\s*([\d.]+)/i.exec(openTag);
    const hMatch = /\bheight\s*=\s*["']\s*([\d.]+)/i.exec(openTag);
    const w = wMatch ? Number.parseFloat(wMatch[1]) : 720;
    const h = hMatch ? Number.parseFloat(hMatch[1]) : 420;
    return {
        width: Number.isFinite(w) && w > 0 ? Math.min(2400, Math.max(240, Math.round(w))) : 720,
        height: Number.isFinite(h) && h > 0 ? Math.min(1800, Math.max(140, Math.round(h))) : 420,
    };
}

export function svgSandboxDocument(sanitizedSvg: string, dark: boolean): string {
    const bg = dark ? '#0b0f17' : '#fafcff';
    const dot = dark ? 'rgba(148,163,184,0.14)' : 'rgba(15,23,42,0.08)';
    const fg = dark ? '#f1f5f9' : '#0f172a';
    return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
<style>
html,body{margin:0;padding:0;width:100%;min-height:100%;background-color:${bg};background-image:radial-gradient(${dot} 1px,transparent 1px);background-size:18px 18px;color:${fg};display:flex;align-items:center;justify-content:center;font-family:Inter,-apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased}
.stage{padding:18px;box-sizing:border-box;display:flex;align-items:center;justify-content:center;width:100%}
svg{max-width:100%;height:auto;display:block}
a{pointer-events:none}
</style></head><body><div class="stage">${sanitizedSvg}</div></body></html>`;
}

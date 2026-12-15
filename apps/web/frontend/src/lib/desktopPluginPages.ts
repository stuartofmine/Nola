// SPDX-License-Identifier: Apache-2.0
import { readable, writable } from 'svelte/store';
import { api, errorMessage } from './api';
import type { Locale } from './i18n';

export type PluginRenderMode = 'html' | 'dsh_cordis' | 'a2ui' | 'local_service';

export type PluginSidebarMeta = {
    default_pinned?: boolean;
    order?: number;
};

export type DesktopPluginPage = {
    id: string;
    title: string;
    title_i18n?: Record<string, string>;
    package: string;
    plugin_id?: string;
    icon?: string;
    render_mode?: PluginRenderMode;
    entry?: string;
    url?: string;
    sidebar?: PluginSidebarMeta;
    keep_alive?: boolean;
    permissions?: string[];
    dsh_cli_available?: boolean;
    a2ui?: unknown;
};

export type DesktopPluginDocument = DesktopPluginPage & {
    html?: string;
};

export type PluginThemeTokens = {
    canvas: string;
    surface: string;
    content: string;
    muted: string;
    border: string;
    accent: string;
};

export type PluginBridgeContext = {
    pageId: string;
    pluginId: string;
    theme: 'light' | 'dark';
    locale: Locale;
    tokens: PluginThemeTokens;
};

export type OpenChatWithPromptDetail = {
    prompt: string;
    newConversation?: boolean;
};

type Catalog = { pages: DesktopPluginPage[]; ready: boolean; error?: string };

export const desktopPluginsChanged = 'nola:desktop-plugins-changed';
export const openChatWithPromptEvent = 'nola:open-chat-with-prompt';

export const desktopPluginPath = (id: string) => '/plugin?' + new URLSearchParams({ id });

export function extractPluginPageId(pathOrHref: string): string | null {
    if (!pathOrHref) return null;
    try {
        const url = new URL(pathOrHref, 'http://nola.invalid');
        if (url.pathname !== '/plugin' && url.pathname !== '/plugin-page') return null;
        return url.searchParams.get('id');
    } catch {
        return null;
    }
}

export function localizedPluginPageTitle(page: Pick<DesktopPluginPage, 'title' | 'title_i18n'>, lang: Locale): string {
    const localized = page.title_i18n?.[lang]?.trim();
    if (localized) return localized;
    const english = page.title_i18n?.en?.trim();
    if (english && lang === 'en') return english;
    return page.title;
}

export function normalizeRenderMode(mode: unknown): PluginRenderMode {
    if (mode === 'dsh_cordis' || mode === 'a2ui' || mode === 'local_service' || mode === 'html') {
        return mode;
    }
    return 'html';
}

export function isLoopbackPluginUrl(raw: string | undefined | null): boolean {
    if (!raw || typeof raw !== 'string') return false;
    try {
        const url = new URL(raw);
        if (url.protocol !== 'http:' && url.protocol !== 'https:') return false;
        const host = url.hostname.toLowerCase();
        return host === '127.0.0.1' || host === 'localhost' || host === '[::1]' || host === '::1';
    } catch {
        return false;
    }
}

export const pluginPageBadges = writable<Record<string, number>>({});

export function setPluginPageBadge(pageId: string, count: number | null | undefined): void {
    if (!pageId) return;
    pluginPageBadges.update(current => {
        const next = { ...current };
        if (typeof count === 'number' && Number.isFinite(count) && count > 0) {
            next[pageId] = Math.min(999, Math.floor(count));
        } else {
            delete next[pageId];
        }
        return next;
    });
}

export function dispatchOpenChatWithPrompt(detail: OpenChatWithPromptDetail): boolean {
    if (typeof window === 'undefined') return false;
    const event = new CustomEvent<OpenChatWithPromptDetail>(openChatWithPromptEvent, {
        detail,
        cancelable: true,
    });
    return !window.dispatchEvent(event);
}

function normalizePageRecord(raw: unknown): DesktopPluginPage | null {
    if (!raw || typeof raw !== 'object') return null;
    const obj = raw as Record<string, unknown>;
    const id = typeof obj.id === 'string' && obj.id.trim()
        ? obj.id.trim()
        : typeof obj.full_id === 'string' && obj.full_id.trim()
            ? obj.full_id.trim()
            : '';
    if (!id) return null;
    const title = typeof obj.title === 'string' && obj.title.trim() ? obj.title.trim() : id;
    const pkg = typeof obj.package === 'string' && obj.package.trim()
        ? obj.package.trim()
        : typeof obj.plugin_id === 'string' && obj.plugin_id.trim()
            ? obj.plugin_id.trim()
            : 'plugin';
    const title_i18n = obj.title_i18n && typeof obj.title_i18n === 'object' && !Array.isArray(obj.title_i18n)
        ? Object.fromEntries(
            Object.entries(obj.title_i18n as Record<string, unknown>)
                .filter(([, v]) => typeof v === 'string' && v.trim().length > 0)
                .map(([k, v]) => [k, (v as string).trim()]),
        )
        : undefined;
    const sidebarRaw = obj.sidebar && typeof obj.sidebar === 'object' && !Array.isArray(obj.sidebar)
        ? (obj.sidebar as Record<string, unknown>)
        : undefined;
    const sidebar: PluginSidebarMeta | undefined = sidebarRaw
        ? {
            default_pinned: typeof sidebarRaw.default_pinned === 'boolean' ? sidebarRaw.default_pinned : undefined,
            order: typeof sidebarRaw.order === 'number' && Number.isFinite(sidebarRaw.order) ? sidebarRaw.order : undefined,
        }
        : undefined;
    const permissions = Array.isArray(obj.permissions)
        ? obj.permissions.filter((item): item is string => typeof item === 'string')
        : undefined;

    return {
        id,
        title,
        title_i18n,
        package: pkg,
        plugin_id: typeof obj.plugin_id === 'string' && obj.plugin_id.trim() ? obj.plugin_id.trim() : undefined,
        icon: typeof obj.icon === 'string' && obj.icon.trim() ? obj.icon.trim() : undefined,
        render_mode: obj.render_mode !== undefined ? normalizeRenderMode(obj.render_mode) : undefined,
        entry: typeof obj.entry === 'string' ? obj.entry : undefined,
        url: typeof obj.url === 'string' ? obj.url : undefined,
        sidebar,
        keep_alive: typeof obj.keep_alive === 'boolean' ? obj.keep_alive : undefined,
        permissions,
        dsh_cli_available: typeof obj.dsh_cli_available === 'boolean' ? obj.dsh_cli_available : undefined,
        a2ui: obj.a2ui,
    };
}

function extractPageList(payload: unknown): DesktopPluginPage[] {
    const rawList = Array.isArray(payload)
        ? payload
        : payload && typeof payload === 'object' && Array.isArray((payload as { pages?: unknown[] }).pages)
            ? (payload as { pages: unknown[] }).pages
            : [];
    const result: DesktopPluginPage[] = [];
    for (const item of rawList) {
        const parsed = normalizePageRecord(item);
        if (parsed) result.push(parsed);
    }
    return result;
}

function mergePluginPages(primary: DesktopPluginPage[], legacy: DesktopPluginPage[]): DesktopPluginPage[] {
    const merged = new Map<string, DesktopPluginPage>();
    for (const page of legacy) {
        merged.set(page.id, page);
    }
    for (const page of primary) {
        const existing = merged.get(page.id);
        merged.set(page.id, existing ? { ...existing, ...page } : page);
    }
    return [...merged.values()].sort((a, b) => {
        const pinnedA = a.sidebar?.default_pinned !== false ? 0 : 1;
        const pinnedB = b.sidebar?.default_pinned !== false ? 0 : 1;
        if (pinnedA !== pinnedB) return pinnedA - pinnedB;
        const orderA = a.sidebar?.order ?? 1000;
        const orderB = b.sidebar?.order ?? 1000;
        if (orderA !== orderB) return orderA - orderB;
        return a.title.localeCompare(b.title);
    });
}

export const desktopPluginCatalog = readable<Catalog>({ pages: [], ready: false }, set => {
    let controller: AbortController | undefined;
    let lastFetchedAt = 0;
    const FOCUS_TTL_MS = 30_000;
    async function refresh(force = false) {
        if (document.hidden) return;
        const now = Date.now();
        if (!force && lastFetchedAt > 0 && now - lastFetchedAt < FOCUS_TTL_MS) return;
        lastFetchedAt = now;
        controller?.abort();
        const request = new AbortController();
        controller = request;
        try {
            const [primaryRes, legacyRes] = await Promise.allSettled([
                api<unknown>('/api/plugins/pages', { method: 'GET', signal: request.signal }),
                api<unknown>('/api/desktop-plugin-pages', { method: 'POST', body: '{}', signal: request.signal }),
            ]);
            if (request.signal.aborted) return;
            if (primaryRes.status === 'rejected' && legacyRes.status === 'rejected') {
                throw legacyRes.reason ?? primaryRes.reason;
            }
            const primaryPages = primaryRes.status === 'fulfilled' ? extractPageList(primaryRes.value) : [];
            const legacyPages = legacyRes.status === 'fulfilled' ? extractPageList(legacyRes.value) : [];
            const pages = mergePluginPages(primaryPages, legacyPages);
            set({ pages, ready: true });
        } catch (error) {
            if (!request.signal.aborted) set({ pages: [], ready: false, error: errorMessage(error) });
        }
    }
    const forceRefresh = () => { void refresh(true); };
    const passiveRefresh = () => { void refresh(false); };
    void refresh(true);
    window.addEventListener(desktopPluginsChanged, forceRefresh);
    window.addEventListener('focus', passiveRefresh);
    document.addEventListener('visibilitychange', passiveRefresh);
    return () => {
        controller?.abort();
        window.removeEventListener(desktopPluginsChanged, forceRefresh);
        window.removeEventListener('focus', passiveRefresh);
        document.removeEventListener('visibilitychange', passiveRefresh);
    };
});

export function readHostThemeTokens(): PluginThemeTokens {
    if (typeof window === 'undefined' || typeof document === 'undefined') {
        return {
            canvas: '#ffffff',
            surface: '#f6f6f7',
            content: '#141413',
            muted: '#6b6b66',
            border: 'rgba(0, 0, 0, 0.1)',
            accent: '#007aff',
        };
    }
    const style = getComputedStyle(document.documentElement);
    const pick = (names: string[], fallback: string) => {
        for (const name of names) {
            const value = style.getPropertyValue(name).trim();
            if (value) return value;
        }
        return fallback;
    };
    return {
        canvas: pick(['--canvas'], '#ffffff'),
        surface: pick(['--surface', '--canvas'], '#f6f6f7'),
        content: pick(['--content'], '#141413'),
        muted: pick(['--muted'], '#6b6b66'),
        border: pick(['--border', '--hairline'], 'rgba(0, 0, 0, 0.1)'),
        accent: pick(['--accent', '--primary'], '#007aff'),
    };
}

function escapeInlineJson(value: unknown): string {
    return JSON.stringify(value)
        .replaceAll('<', '\\u003c')
        .replaceAll('>', '\\u003e')
        .replaceAll('\u2028', '\\u2028')
        .replaceAll('\u2029', '\\u2029');
}

function buildBridgeBootstrap(context: PluginBridgeContext): string {
    const initialContext = escapeInlineJson(context);
    const tokenCss = [
        `--canvas:${context.tokens.canvas}`,
        `--surface:${context.tokens.surface}`,
        `--content:${context.tokens.content}`,
        `--muted:${context.tokens.muted}`,
        `--border:${context.tokens.border}`,
        `--accent:${context.tokens.accent}`,
    ].join(';');
    const csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data:; connect-src 'none'; base-uri 'none'; form-action 'none';";

    return `<meta http-equiv="Content-Security-Policy" content="${csp}"><style id="nola-host-tokens">:root{${tokenCss};color-scheme:${context.theme}}html,body{background:var(--canvas);color:var(--content)}</style><script>(function(){
var ctx=${initialContext};
var listeners={themeChange:[],localeChange:[],workspaceChange:[]};
var pending=new Map();
var seq=1;
function applyTokens(theme,tokens){
  if(theme==='light'||theme==='dark'){ctx.theme=theme;document.documentElement.style.colorScheme=theme;document.documentElement.dataset.theme=theme;}
  if(tokens&&typeof tokens==='object'){
    ctx.tokens=Object.assign({},ctx.tokens,tokens);
    var keys=['canvas','surface','content','muted','border','accent'];
    for(var i=0;i<keys.length;i++){var k=keys[i];if(typeof tokens[k]==='string')document.documentElement.style.setProperty('--'+k,tokens[k]);}
  }
}
function emit(name,payload){
  var list=listeners[name];if(!list)return;
  for(var i=0;i<list.length;i++){try{list[i](payload);}catch(_){}}
}
function rpc(method,params){
  return new Promise(function(resolve,reject){
    var requestId='nola-rpc-'+(seq++);
    var timer=setTimeout(function(){pending.delete(requestId);reject(new Error('Nola RPC timeout'));},15000);
    pending.set(requestId,{resolve:function(v){clearTimeout(timer);resolve(v);},reject:function(e){clearTimeout(timer);reject(e);}});
    window.parent.postMessage({type:'nola:rpc',requestId:requestId,method:method,params:params||{}},'*');
  });
}
window.addEventListener('message',function(event){
  var msg=event&&event.data;
  if(!msg||typeof msg!=='object')return;
  if(msg.type==='nola:theme'){applyTokens(msg.theme,msg.tokens);emit('themeChange',{theme:ctx.theme,tokens:ctx.tokens});}
  else if(msg.type==='nola:locale'&&typeof msg.locale==='string'){ctx.locale=msg.locale;emit('localeChange',{locale:ctx.locale});}
  else if(msg.type==='nola:rpc:result'&&typeof msg.requestId==='string'){
    var entry=pending.get(msg.requestId);if(!entry)return;
    pending.delete(msg.requestId);
    if(msg.ok)entry.resolve(msg.result);else entry.reject(new Error(msg.error||'RPC failed'));
  }
});
applyTokens(ctx.theme,ctx.tokens);
window.nola=Object.freeze({
  context:Object.freeze({get:function(){return Promise.resolve(Object.assign({},ctx,{tokens:Object.assign({},ctx.tokens)}));}}),
  on:function(event,cb){
    if(typeof cb!=='function'||!listeners[event])return function(){};
    listeners[event].push(cb);
    return function(){var idx=listeners[event].indexOf(cb);if(idx>=0)listeners[event].splice(idx,1);};
  },
  storage:Object.freeze({
    get:function(key){return rpc('storage.get',{key:String(key)});},
    set:function(key,value){return rpc('storage.set',{key:String(key),value:value});},
    delete:function(key){return rpc('storage.delete',{key:String(key)});}
  }),
  tools:Object.freeze({
    invoke:function(toolName,args){return rpc('tools.invoke',{toolName:String(toolName),args:args||{}});}
  }),
  chat:Object.freeze({
    openWithPrompt:function(opts){
      var payload=typeof opts==='string'?{prompt:opts}:{prompt:String((opts&&opts.prompt)||''),newConversation:Boolean(opts&&opts.newConversation)};
      window.parent.postMessage({type:'nola:openWithPrompt',prompt:payload.prompt,newConversation:Boolean(payload.newConversation)},'*');
    }
  }),
  ui:Object.freeze({
    setBadge:function(count){window.parent.postMessage({type:'nola:setBadge',count:count===null||count===undefined?null:Number(count)},'*');},
    toast:function(message,level){window.parent.postMessage({type:'nola:toast',message:String(message||''),level:level||'info'},'*');}
  })
});
})();</script>`;
}

/**
 * Wraps a plugin's HTML document with strict CSP, synced Nola theme CSS variables,
 * and the sandboxed `window.nola` postMessage bridge. The caller MUST render this
 * document inside `<iframe sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer">`
 * (NEVER `allow-same-origin`).
 */
export function pluginFrameDocument(
    html: string,
    title: string,
    context?: PluginBridgeContext,
): string {
    const resolvedContext: PluginBridgeContext = context ?? {
        pageId: '',
        pluginId: '',
        theme: 'light',
        locale: 'en',
        tokens: readHostThemeTokens(),
    };
    const bootstrap = buildBridgeBootstrap(resolvedContext);
    const trimmed = html.trim();
    if (/<head[\s>]/i.test(trimmed)) {
        return trimmed.replace(/<head([^>]*)>/i, `<head$1>${bootstrap}`);
    }
    if (/<html[\s>]/i.test(trimmed)) {
        return trimmed.replace(/<html([^>]*)>/i, `<html$1><head><meta charset="utf-8">${bootstrap}</head>`);
    }
    const safeTitle = title.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
    return `<!doctype html><html><head><meta charset="utf-8"><title>${safeTitle}</title>${bootstrap}</head><body>${html}</body></html>`;
}

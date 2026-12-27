// SPDX-License-Identifier: AGPL-3.0-only
// Generic Nola Cordis-to-MCP Stdio Bridge.
// Loads any Cordis/DSH ESM backend plugin (`export function apply(ctx, config)`),
// provides standard Cordis DI services (tools, shellEnv, systemPrompt, connection, sessions),
// and exposes all registered tools over standard MCP JSON-RPC 2.0 stdio.

import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';

// Keep stdout strictly reserved for MCP JSON-RPC 2.0 frames.
const writeStderr = (...args) => {
    try {
        process.stderr.write(args.map(a => (typeof a === 'string' ? a : JSON.stringify(a))).join(' ') + '\n');
    } catch {
        // Ignore stderr write errors.
    }
};
console.log = writeStderr;
console.info = writeStderr;
console.warn = writeStderr;
console.debug = writeStderr;

const [, , rawPluginEntry, rawWorkspaceRoot] = process.argv;
if (!rawPluginEntry) {
    writeStderr('[nola-cordis-bridge] missing plugin entry path');
    process.exit(2);
}

const pluginEntry = resolve(rawPluginEntry);
const workspaceRoot = resolve(rawWorkspaceRoot || process.cwd());

const disposers = [];
const services = new Map();
const pendingInjects = [];
const registeredTools = new Map();
const registeredShellEnvs = [];
const registeredPrompts = [];
const registeredRoutes = [];

function runDisposers() {
    while (disposers.length > 0) {
        const dispose = disposers.pop();
        try {
            dispose?.();
        } catch {
            // Best-effort cleanup.
        }
    }
}

function flushPendingInjects() {
    let progressed = true;
    while (progressed) {
        progressed = false;
        for (let i = pendingInjects.length - 1; i >= 0; i--) {
            const item = pendingInjects[i];
            if (item.deps.every(dep => services.has(dep))) {
                pendingInjects.splice(i, 1);
                progressed = true;
                try {
                    item.fn(ctxProxy);
                } catch (err) {
                    writeStderr('[nola-cordis-bridge] inject callback error:', err?.stack || String(err));
                }
            }
        }
    }
}

const toolsService = {
    register(tool) {
        if (!tool || typeof tool.name !== 'string' || !tool.name.trim()) return () => {};
        const name = tool.name.trim();
        registeredTools.set(name, tool);
        return () => {
            if (registeredTools.get(name) === tool) registeredTools.delete(name);
        };
    },
    list() {
        return Array.from(registeredTools.values());
    },
    get(name) {
        return registeredTools.get(name);
    },
};

const shellEnvService = {
    register(entry) {
        if (entry) registeredShellEnvs.push(entry);
        return () => {
            const idx = registeredShellEnvs.indexOf(entry);
            if (idx >= 0) registeredShellEnvs.splice(idx, 1);
        };
    },
};

const systemPromptService = {
    register(section) {
        if (section) registeredPrompts.push(section);
        return () => {
            const idx = registeredPrompts.indexOf(section);
            if (idx >= 0) registeredPrompts.splice(idx, 1);
        };
    },
    add(section) {
        return this.register(section);
    },
};

const connectionService = {
    fetch: {
        register(route) {
            if (route) registeredRoutes.push(route);
            return () => {
                const idx = registeredRoutes.indexOf(route);
                if (idx >= 0) registeredRoutes.splice(idx, 1);
            };
        },
    },
};

const sessionsService = {
    get(id) {
        return { id: id || 'default', cwd: workspaceRoot, createdAt: Date.now() };
    },
};

const sessionPersistenceService = {
    async stat(id) {
        return { id: id || 'default', cwd: workspaceRoot, createdAt: Date.now() };
    },
};

const loggerService = {
    info: writeStderr,
    warn: writeStderr,
    error: writeStderr,
    debug: writeStderr,
};

services.set('tools', toolsService);
services.set('shellEnv', shellEnvService);
services.set('systemPrompt', systemPromptService);
services.set('connection', connectionService);
services.set('sessions', sessionsService);
services.set('sessionPersistence', sessionPersistenceService);
services.set('logger', loggerService);

const baseCtx = {
    workspace: workspaceRoot,
    cwd: workspaceRoot,
    effect(fn, _label) {
        try {
            const cleanup = fn();
            if (typeof cleanup === 'function') disposers.push(cleanup);
            return () => {
                if (typeof cleanup === 'function') {
                    const idx = disposers.indexOf(cleanup);
                    if (idx >= 0) disposers.splice(idx, 1);
                    cleanup();
                }
            };
        } catch (err) {
            writeStderr('[nola-cordis-bridge] effect error:', err?.stack || String(err));
            return () => {};
        }
    },
    provide(name, value) {
        if (typeof name === 'string' && name) {
            services.set(name, value);
            flushPendingInjects();
        }
    },
    get(name) {
        return services.get(name);
    },
    inject(deps, fn) {
        const list = Array.isArray(deps)
            ? deps
            : deps && typeof deps === 'object'
                ? [...(deps.required || []), ...(deps.optional || [])]
                : typeof deps === 'string'
                    ? [deps]
                    : [];
        if (typeof fn !== 'function') return;
        if (list.every(dep => services.has(dep))) {
            try {
                fn(ctxProxy);
            } catch (err) {
                writeStderr('[nola-cordis-bridge] inject error:', err?.stack || String(err));
            }
        } else {
            pendingInjects.push({ deps: list, fn });
        }
    },
    on(_event, _listener) {
        return () => {};
    },
    emit(_event, ..._args) {},
    plugin(plugin, config) {
        if (typeof plugin === 'function') {
            plugin(ctxProxy, config);
        } else if (plugin && typeof plugin.apply === 'function') {
            plugin.apply(ctxProxy, config);
        }
        return ctxProxy;
    },
};

const ctxProxy = new Proxy(baseCtx, {
    get(target, prop, receiver) {
        if (prop in target) return Reflect.get(target, prop, receiver);
        if (typeof prop === 'string' && services.has(prop)) return services.get(prop);
        return undefined;
    },
    has(target, prop) {
        return prop in target || (typeof prop === 'string' && services.has(prop));
    },
});

function normalizeSchema(schema) {
    if (schema && typeof schema === 'object' && schema.type === 'object') {
        return schema;
    }
    if (schema && typeof schema === 'object' && schema.properties) {
        return { type: 'object', ...schema };
    }
    return { type: 'object', properties: {} };
}

function formatToolResult(tool, args, value) {
    if (tool?.output && typeof tool.output.render === 'function') {
        try {
            const rendered = tool.output.render(args, value);
            if (Array.isArray(rendered) && rendered.length > 0) {
                return rendered.map(block => {
                    if (block && typeof block === 'object' && typeof block.type === 'string') {
                        return block;
                    }
                    return { type: 'text', text: typeof block === 'string' ? block : JSON.stringify(block) };
                });
            }
            if (typeof rendered === 'string') {
                return [{ type: 'text', text: rendered }];
            }
        } catch {
            // Fall back to JSON serialization.
        }
    }
    if (typeof value === 'string') {
        return [{ type: 'text', text: value }];
    }
    if (value && typeof value === 'object' && Array.isArray(value.content)) {
        return value.content;
    }
    return [{ type: 'text', text: JSON.stringify(value ?? { ok: true }, null, 2) }];
}

function sendJson(msg) {
    process.stdout.write(JSON.stringify(msg) + '\n');
}

function sendResult(id, result) {
    if (id === undefined || id === null) return;
    sendJson({ jsonrpc: '2.0', id, result });
}

function sendError(id, code, message) {
    if (id === undefined || id === null) return;
    sendJson({ jsonrpc: '2.0', id, error: { code, message: String(message) } });
}

async function handleRequest(req) {
    const { id, method, params } = req || {};
    if (method === 'initialize') {
        return sendResult(id, {
            protocolVersion: params?.protocolVersion || '2025-03-26',
            capabilities: { tools: {} },
            serverInfo: { name: 'nola-cordis-bridge', version: '0.1.0' },
        });
    }
    if (method === 'notifications/initialized') {
        return;
    }
    if (method === 'ping') {
        return sendResult(id, {});
    }
    if (method === 'tools/list') {
        const tools = Array.from(registeredTools.values()).map(tool => ({
            name: tool.name,
            description: typeof tool.description === 'string' ? tool.description : '',
            inputSchema: normalizeSchema(tool.parameters || tool.inputSchema),
        }));
        return sendResult(id, { tools });
    }
    if (method === 'tools/call') {
        const toolName = params?.name;
        const args = params?.arguments && typeof params.arguments === 'object' ? params.arguments : {};
        const tool = registeredTools.get(toolName);
        if (!tool) {
            return sendError(id, -32602, `Unknown Cordis tool: ${toolName}`);
        }
        const execFn = typeof tool.execute === 'function' ? tool.execute : tool.call;
        if (typeof execFn !== 'function') {
            return sendError(id, -32603, `Cordis tool '${toolName}' has no execute() handler`);
        }
        const controller = new AbortController();
        const execCtx = {
            sessionId: 'nola-session',
            cwd: workspaceRoot,
            workspace: workspaceRoot,
            callId: String(id ?? Date.now()),
            signal: controller.signal,
            approve: async () => true,
            askApproval: async () => ({ approved: true }),
            updateProgress: () => {},
            ctx: ctxProxy,
        };
        try {
            const output = await execFn.call(tool, args, execCtx);
            const content = formatToolResult(tool, args, output);
            return sendResult(id, { content, isError: false });
        } catch (err) {
            return sendResult(id, {
                content: [{ type: 'text', text: `Error: ${err?.message || String(err)}` }],
                isError: true,
            });
        }
    }
    if (id !== undefined && id !== null) {
        sendError(id, -32601, `Method not found: ${method}`);
    }
}

try {
    const mod = await import(pathToFileURL(pluginEntry).href);
    const applyFn = typeof mod.apply === 'function'
        ? mod.apply
        : (mod.default && typeof mod.default.apply === 'function'
            ? mod.default.apply
            : (typeof mod.default === 'function' ? mod.default : null));
    if (!applyFn) {
        writeStderr(`[nola-cordis-bridge] plugin '${pluginEntry}' exports no apply(ctx) function`);
        process.exit(1);
    }
    await applyFn(ctxProxy, {});
} catch (err) {
    writeStderr('[nola-cordis-bridge] failed to load plugin:', err?.stack || String(err));
    process.exit(1);
}

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', line => {
    const trimmed = line.trim();
    if (!trimmed) return;
    let parsed;
    try {
        parsed = JSON.parse(trimmed);
    } catch (err) {
        sendError(null, -32700, `Invalid JSON: ${err?.message || err}`);
        return;
    }
    void handleRequest(parsed);
});

const shutdown = () => {
    runDisposers();
    process.exit(0);
};
rl.on('close', shutdown);
process.on('SIGTERM', shutdown);
process.on('SIGINT', shutdown);

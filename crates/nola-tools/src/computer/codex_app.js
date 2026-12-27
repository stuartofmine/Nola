// SPDX-License-Identifier: AGPL-3.0-only
// Executed only in the signed, app-only MCP. No file, network or browser APIs.
// The Rust side sends a narrow JSON value, never source code from tool arguments.
await (async () => {
    const {input, token} = JSON.parse(Buffer.from("__NOLA_BASE64__", "base64").toString("utf8"));
    const send = data => nodeRepl.write(token + JSON.stringify(data));
    const apps = (await cua.listApps({emit: false})).filter(app => app.isRunning && app.id);
    const key = s => (s ?? "").trim().toLowerCase();
    if (input.action === "list_apps") {
        const rows = [];
        let bytes = 2;
        for (const app of apps.slice(0, input.limit)) {
            const row = {name: app.displayName || app.id, bundle_id: app.id};
            bytes += Buffer.byteLength(JSON.stringify(row)) + 1;
            if (bytes > 15500) break;
            rows.push(row);
        }
        return send({outcome: "ok", details: {apps: rows, truncated: apps.length > rows.length}});
    }

    const resolving = input.action === "resolve";
    const matches = apps.filter(app => key(resolving ? app.displayName : app.id) === key(input.app));
    // getApp can open a closed app. Don't silently start one for an observation.
    if (matches.length !== 1) return send({outcome: "inactive"});
    const id = matches[0].id;
    if (resolving) return send({outcome: "ok", application: id});
    const previous = globalThis.nolaAX;
    if (input.element && (!previous || previous.app !== id || input.lease !== previous.lease
        || !previous.elements.includes(input.index))) return send({outcome: "stale"});

    let app;
    try {
        app = await cua.getApp(id);
    } catch (error) {
        // Only selection can return this status. Never replay a dispatched input.
        if (String(error).includes("cgWindowNotFound")) return send({outcome: "no_window"});
        throw error;
    }
    const state = () => app.getAXState({emit: false, disableDiffing: true});
    const result = {outcome: "ok", application: id};
    if (input.element) {
        // Accessibility indices can be recycled. Never use a receipt from a
        // different window, a changed tree or a previous action.
        globalThis.nolaAX = undefined;
        if (previous.state !== await state()) return send({outcome: "stale"});
    }
    switch (input.action) {
        case "accessibility_snapshot":
        case "observe":
        case "read_text": {
            const tree = await state();
            const elements = [];
            const lease = token.slice(5, -1);
            const lines = [];
            let bytes = 0;
            for (const line of tree.split("\n")) {
                const match = line.match(/^\s*(?:\[(\d+)\]|(\d+)\b[.:]?)\s*/);
                const index = match && Number(match[1] || match[2]);
                const label = match && input.action !== "read_text"
                    ? line.replace(match[0], "cua:" + lease + ":" + index + " ") : line;
                bytes += Buffer.byteLength(JSON.stringify(label)) + 2;
                if (bytes > 15000 || lines.length >= input.limit) {
                    result.truncated = true;
                    break;
                }
                if (match) elements.push(index);
                lines.push(label);
            }
            result.text = lines.join("\n");
            if (input.action !== "read_text" && tree.length <= 524288) {
                globalThis.nolaAX = {app: id, state: tree, elements, lease};
            }
            break;
        }
        case "screenshot_window": break;
        case "click_element": await app.click(input.index); break;
        case "set_element_value": await app.setValue(input.index, input.value); break;
        case "type_text": await app.typeText(input.text); break;
        case "hotkey":
        case "press_key": await app.pressKey(input.key); break;
        default: throw new Error("unsupported_action");
    }
    if (input.mutating) {
        globalThis.nolaAX = undefined;
        result.action_completed = true;
    }
    if (input.capture) {
        try {
            await nodeRepl.emitImage(await app.getScreenshot({emit: false}));
        } catch {
            result.post_action_screenshot = false;
        }
    }
    send(result);
})();

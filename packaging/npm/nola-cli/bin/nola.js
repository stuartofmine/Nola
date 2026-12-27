#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const { spawn } = require("child_process");
const { ensureInstalled } = require("../lib/install");

async function main() {
    const { bin, webDir } = await ensureInstalled({ quiet: false });
    const env = { ...process.env };
    if (webDir && !env.NOLA_WEB_ROOT) {
        env.NOLA_WEB_ROOT = webDir;
    }
    const child = spawn(bin, process.argv.slice(2), {
        stdio: "inherit",
        env,
    });
    for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) {
        process.on(sig, () => {
            if (!child.killed) {
                try { child.kill(sig); } catch {}
            }
        });
    }
    child.on("error", (err) => {
        process.stderr.write(`[nola-cli] Failed to launch Nola: ${err.message}\n`);
        process.exit(1);
    });
    child.on("exit", (code, signal) => {
        if (signal) {
            process.kill(process.pid, signal);
            return;
        }
        process.exit(code === null ? 1 : code);
    });
}

main().catch((err) => {
    process.stderr.write(`[nola-cli] ${err.message}\n`);
    process.exit(1);
});

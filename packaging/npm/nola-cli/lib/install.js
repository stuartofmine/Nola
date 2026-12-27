#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const crypto = require("crypto");
const fs = require("fs");
const http = require("http");
const https = require("https");
const os = require("os");
const path = require("path");
const { execFileSync } = require("child_process");

const PKG_ROOT = path.resolve(__dirname, "..");
const MANIFEST = JSON.parse(fs.readFileSync(path.join(PKG_ROOT, "manifest.json"), "utf8"));

function isLinuxMusl() {
    if (process.platform !== "linux") return false;
    try {
        const report = process.report && typeof process.report.getReport === "function"
            ? process.report.getReport()
            : null;
        if (report && report.header && report.header.glibcVersionRuntime) {
            return false;
        }
        return true;
    } catch {
        return false;
    }
}

function resolveTargetKey() {
    const plat = process.platform;
    const arch = process.arch;
    if (plat === "darwin" && arch === "arm64") return "cli-macos-aarch64";
    if (plat === "darwin" && arch === "x64") return "cli-macos-x86_64";
    if (plat === "linux" && arch === "arm64") {
        return isLinuxMusl() ? "cli-linux-aarch64-musl" : "cli-linux-aarch64";
    }
    if (plat === "linux" && arch === "x64") {
        return isLinuxMusl() ? "cli-linux-x86_64-musl" : "cli-linux-x86_64";
    }
    return null;
}

function cacheBaseDir() {
    if (process.env.NOLA_CLI_CACHE_DIR) return process.env.NOLA_CLI_CACHE_DIR;
    if (process.platform === "darwin") {
        return path.join(os.homedir(), "Library", "Caches", "nola-cli");
    }
    if (process.platform === "win32") {
        return path.join(process.env.LOCALAPPDATA || path.join(os.homedir(), "AppData", "Local"), "nola-cli", "cache");
    }
    return path.join(process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache"), "nola-cli");
}

function installDirFor(targetKey) {
    return path.join(cacheBaseDir(), MANIFEST.version, targetKey);
}

function binaryName() {
    return process.platform === "win32" ? "nola.exe" : "nola";
}

function findBinaryRecursive(dir, filename, depth = 0) {
    if (depth > 3 || !fs.existsSync(dir)) return null;
    const direct = path.join(dir, filename);
    if (fs.existsSync(direct) && fs.statSync(direct).isFile()) return direct;
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        if (entry.isDirectory()) {
            const found = findBinaryRecursive(path.join(dir, entry.name), filename, depth + 1);
            if (found) return found;
        }
    }
    return null;
}

function resolveInstalledPaths(targetKey) {
    const dir = installDirFor(targetKey);
    const bin = findBinaryRecursive(dir, binaryName());
    if (!bin) return null;
    const root = path.dirname(bin);
    const webDir = fs.existsSync(path.join(root, "web"))
        ? path.join(root, "web")
        : (fs.existsSync(path.join(path.dirname(root), "web")) ? path.join(path.dirname(root), "web") : null);
    return { bin, webDir, dir };
}

function downloadAndVerify(url, destPath, expectedSha256, redirects = 0) {
    return new Promise((resolve, reject) => {
        if (redirects > 8) {
            return reject(new Error("Too many HTTP redirects while downloading Nola CLI"));
        }
        const client = url.startsWith("https:") ? https : http;
        const req = client.get(url, {
            headers: {
                "User-Agent": `nola-cli/${MANIFEST.version}`,
                "Accept": "application/octet-stream",
            },
        }, (res) => {
            if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
                res.resume();
                const next = new URL(res.headers.location, url).toString();
                return resolve(downloadAndVerify(next, destPath, expectedSha256, redirects + 1));
            }
            if (res.statusCode !== 200) {
                res.resume();
                return reject(new Error(`Download failed (HTTP ${res.statusCode}) from ${url}`));
            }
            const hash = crypto.createHash("sha256");
            const out = fs.createWriteStream(destPath);
            res.on("data", (chunk) => hash.update(chunk));
            res.pipe(out);
            out.on("finish", () => {
                out.close(() => {
                    const actual = hash.digest("hex");
                    if (actual !== expectedSha256) {
                        try { fs.unlinkSync(destPath); } catch {}
                        return reject(new Error(
                            `SHA-256 checksum mismatch for ${url}: expected ${expectedSha256}, got ${actual}`
                        ));
                    }
                    resolve();
                });
            });
            out.on("error", (err) => {
                try { fs.unlinkSync(destPath); } catch {}
                reject(err);
            });
        });
        req.on("error", reject);
        req.setTimeout(120000, () => {
            req.destroy(new Error("Timed out downloading Nola CLI archive"));
        });
    });
}

function extractArchive(archivePath, destDir) {
    fs.mkdirSync(destDir, { recursive: true });
    if (archivePath.endsWith(".zip")) {
        if (process.platform === "win32") {
            execFileSync("powershell.exe", [
                "-NoProfile", "-NonInteractive", "-Command",
                `Expand-Archive -LiteralPath '${archivePath.replace(/'/g, "''")}' -DestinationPath '${destDir.replace(/'/g, "''")}' -Force`,
            ], { stdio: "inherit" });
        } else {
            execFileSync("unzip", ["-q", "-o", archivePath, "-d", destDir], { stdio: "inherit" });
        }
    } else {
        execFileSync("tar", ["-xzf", archivePath, "-C", destDir], { stdio: "inherit" });
    }
}

async function ensureInstalled({ quiet = false } = {}) {
    const targetKey = resolveTargetKey();
    if (!targetKey || !MANIFEST.targets[targetKey]) {
        throw new Error(
            `Unsupported platform ${process.platform}/${process.arch}. `
            + `Supported: macOS (arm64 & x64), Linux (x64 & arm64, glibc & musl). `
            + `For Windows, use the native desktop installer on https://github.com/stuartofmine/Nola/releases`
        );
    }

    const existing = resolveInstalledPaths(targetKey);
    if (existing) return existing;

    const target = MANIFEST.targets[targetKey];
    const finalDir = installDirFor(targetKey);
    const parentDir = path.dirname(finalDir);
    fs.mkdirSync(parentDir, { recursive: true });

    const stageDir = fs.mkdtempSync(path.join(parentDir, `.stage-${targetKey}-`));
    const archivePath = path.join(stageDir, target.filename);
    const extractDir = path.join(stageDir, "extracted");

    try {
        if (!quiet) {
            process.stderr.write(`[nola-cli] Downloading Nola v${MANIFEST.version} (${targetKey})...\n`);
        }
        await downloadAndVerify(target.url, archivePath, target.sha256);
        extractArchive(archivePath, extractDir);

        const bin = findBinaryRecursive(extractDir, binaryName());
        if (!bin) {
            throw new Error(`Extracted archive did not contain ${binaryName()}`);
        }
        if (process.platform !== "win32") {
            fs.chmodSync(bin, 0o755);
        }

        if (fs.existsSync(finalDir)) {
            fs.rmSync(finalDir, { recursive: true, force: true });
        }
        fs.renameSync(extractDir, finalDir);
    } finally {
        fs.rmSync(stageDir, { recursive: true, force: true });
    }

    const installed = resolveInstalledPaths(targetKey);
    if (!installed) {
        throw new Error("Failed to locate installed Nola binary after extraction");
    }
    return installed;
}

module.exports = { ensureInstalled, resolveTargetKey, resolveInstalledPaths };

if (require.main === module) {
    const isPostinstall = process.argv.includes("--postinstall");
    ensureInstalled({ quiet: false }).catch((err) => {
        if (isPostinstall) {
            process.stderr.write(
                `[nola-cli] Warning: pre-download skipped (${err.message}). `
                + `Nola will download automatically on first run.\n`
            );
            process.exit(0);
        }
        process.stderr.write(`[nola-cli] Error: ${err.message}\n`);
        process.exit(1);
    });
}

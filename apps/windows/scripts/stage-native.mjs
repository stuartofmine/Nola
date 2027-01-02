import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const windowsRoot = path.resolve(here, "..");
const repoRoot = path.resolve(windowsRoot, "../..");

function flagValue(flag, fallback) {
    const idx = process.argv.indexOf(flag);
    return idx >= 0 && idx + 1 < process.argv.length ? process.argv[idx + 1] : fallback;
}

const requestedArch = flagValue("--arch", "x64");
const resourcesRoot = path.resolve(flagValue("--resources-dir", path.join(windowsRoot, "resources")));
const rustTarget = requestedArch === "arm64" ? "aarch64-pc-windows-msvc" : "x86_64-pc-windows-msvc";
const destination = path.join(resourcesRoot, "bin");

function firstFile(label, environmentName, override, candidates) {
    const found = [override, ...candidates].filter(Boolean).map((entry) => path.resolve(entry)).find(existsSync);
    if (!found) {
        throw new Error(`${label} was not found. Build it first or set ${environmentName} to its absolute path.`);
    }
    return found;
}

const cli = firstFile("nola.exe", "NOLA_WINDOWS_CLI_PATH", process.env.NOLA_WINDOWS_CLI_PATH, [
    path.join(repoRoot, "target", rustTarget, "release", "nola.exe"),
]);

const configuredLlama = (process.env.NOLA_LLAMA_SERVER || "").trim();
let llamaServer = null;
if (configuredLlama) {
    const resolvedLlama = path.resolve(configuredLlama);
    if (!existsSync(resolvedLlama)) {
        throw new Error(`llama-server.exe was not found at NOLA_LLAMA_SERVER=${resolvedLlama}.`);
    }
    llamaServer = resolvedLlama;
}

mkdirSync(destination, { recursive: true });
for (const entry of readdirSync(destination)) {
    if (/\.(exe|dll|pdb)$/i.test(entry) || entry === "native-runtime.json") {
        rmSync(path.join(destination, entry), { force: true });
    }
}
copyFileSync(cli, path.join(destination, "nola.exe"));

const licenseDirectory = path.join(resourcesRoot, "licenses");
mkdirSync(licenseDirectory, { recursive: true });
if (process.env.NOLA_SRT_WIN_PATH) {
    const helper = firstFile("srt-win.exe", "NOLA_SRT_WIN_PATH", process.env.NOLA_SRT_WIN_PATH, []);
    const license = firstFile("sandbox-runtime license", "NOLA_SRT_LICENSE", process.env.NOLA_SRT_LICENSE, []);
    copyFileSync(helper, path.join(destination, "srt-win.exe"));
    copyFileSync(license, path.join(licenseDirectory, "sandbox-runtime.txt"));
}
const rootLicense = path.join(repoRoot, "LICENSE");
if (existsSync(rootLicense)) {
    copyFileSync(rootLicense, path.join(licenseDirectory, "LICENSE.txt"));
}
for (const entry of readdirSync(path.join(repoRoot, "LICENSES"))) {
    copyFileSync(path.join(repoRoot, "LICENSES", entry), path.join(licenseDirectory, entry));
}

const llamaLicenseDest = path.join(licenseDirectory, "llama.cpp.txt");
const runtimeManifestPath = path.join(resourcesRoot, "native-runtime.json");

if (llamaServer) {
    copyFileSync(llamaServer, path.join(destination, "llama-server.exe"));
    const llamaDirectory = path.dirname(llamaServer);
    for (const entry of readdirSync(llamaDirectory)) {
        if (/\.dll$/i.test(entry)) {
            copyFileSync(path.join(llamaDirectory, entry), path.join(destination, entry));
        }
    }

    const llamaSource = (process.env.NOLA_LLAMA_CPP_SOURCE || "").trim();
    if (llamaSource) {
        const llamaLicense = path.join(path.resolve(llamaSource), "LICENSE");
        if (existsSync(llamaLicense)) {
            copyFileSync(llamaLicense, llamaLicenseDest);
        }
    }

    const ALLOWED_BACKENDS = new Set(["cpu", "vulkan", "cuda"]);
    const backend = (process.env.NOLA_LLAMA_BACKEND || "cpu").trim().toLowerCase();
    if (!ALLOWED_BACKENDS.has(backend)) {
        throw new Error(`Unsupported NOLA_LLAMA_BACKEND "${backend}". Expected one of: cpu, vulkan, cuda.`);
    }

    const nativeLock = JSON.parse(readFileSync(path.join(windowsRoot, "native-lock.json"), "utf8"));
    writeFileSync(runtimeManifestPath, `${JSON.stringify({
        architecture: requestedArch,
        backend,
        bundledLlama: true,
        llamaCppRelease: nativeLock.llamaCpp.release,
        llamaCppCommit: process.env.NOLA_LLAMA_COMMIT || nativeLock.llamaCpp.commitPrefix,
    }, null, 2)}\n`);

    process.stdout.write(`Staged ${requestedArch} native runtime (bundled llama.cpp: ${backend}) in ${destination}\n`);
} else {
    rmSync(llamaLicenseDest, { force: true });
    writeFileSync(runtimeManifestPath, `${JSON.stringify({
        architecture: requestedArch,
        backend: "on_demand",
        bundledLlama: false,
    }, null, 2)}\n`);

    process.stdout.write(`Staged ${requestedArch} native runtime (on-demand llama.cpp) in ${destination}\n`);
}

param(
    [ValidateSet("x64", "arm64")]
    [string]$Architecture = "x64",

    [ValidateSet("cpu", "vulkan", "cuda")]
    [string]$Backend = "cpu",

    [switch]$BundleLlama
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

if ($BundleLlama -and $Architecture -eq "arm64" -and $Backend -ne "cpu") {
    throw "The packaged ARM64 baseline supports the CPU backend. Build a custom llama.cpp runtime for other ARM64 backends."
}

$WindowsRoot = Split-Path -Parent $PSScriptRoot
$RepoRoot = Split-Path -Parent (Split-Path -Parent $WindowsRoot)
$RustTarget = if ($Architecture -eq "arm64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
$CMakeArchitecture = if ($Architecture -eq "arm64") { "ARM64" } else { "x64" }

# Keep native switches inside an array. Windows PowerShell 5.1 otherwise
# binds tar's -C as an abbreviation of -Command before the process starts.
function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$Command,
        [Parameter(Mandatory = $true)][string[]]$Arguments
    )
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Command failed with exit code $LASTEXITCODE"
    }
}

Write-Host "Building Nola Rust runtime for $RustTarget..."
Invoke-Checked -Command rustup -Arguments @("target", "add", $RustTarget)
Invoke-Checked -Command cargo -Arguments @(
    "build", "--manifest-path", (Join-Path $RepoRoot "Cargo.toml"),
    "-p", "nola-app", "--bin", "nola", "--release", "--target", $RustTarget
)
$CargoMetadata = (& cargo metadata --manifest-path (Join-Path $RepoRoot "Cargo.toml") --no-deps --format-version 1 | ConvertFrom-Json)
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace([string]$CargoMetadata.target_directory)) {
    throw "Could not resolve the Cargo workspace target directory"
}
$CargoTargetDirectory = [string]$CargoMetadata.target_directory
$env:NOLA_WINDOWS_CLI_PATH = Join-Path $CargoTargetDirectory "$RustTarget\release\nola.exe"

# Build the unmodified sandbox helper from a pinned archive. No elevation or machine
# provisioning during packaging. Use only the helper crate, outside the Nola workspace.
$NativeLock = Get-Content (Join-Path $WindowsRoot "native-lock.json") -Raw | ConvertFrom-Json
$Revision = [string]$NativeLock.sandboxRuntime.commit
$SandboxCache = Join-Path $WindowsRoot ".cache\srt-win"
$Archive = Join-Path $SandboxCache "$Revision.tar.gz"
New-Item -ItemType Directory -Force -Path $SandboxCache | Out-Null
if (-not (Test-Path -LiteralPath $Archive)) {
    $TempDownload = Join-Path $SandboxCache ([guid]::NewGuid().ToString())
    try {
        Invoke-WebRequest -UseBasicParsing -Uri "https://codeload.github.com/anthropics/sandbox-runtime/tar.gz/$Revision" -OutFile $TempDownload
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $TempDownload).Hash -ne $NativeLock.sandboxRuntime.archiveSha256) {
            throw "Sandbox runtime archive hash mismatch"
        }
        Move-Item -LiteralPath $TempDownload -Destination $Archive
    } finally {
        Remove-Item -LiteralPath $TempDownload -ErrorAction SilentlyContinue
    }
}
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $Archive).Hash -ne $NativeLock.sandboxRuntime.archiveSha256) {
    throw "Sandbox runtime cache hash mismatch"
}
$TempSource = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $TempSource | Out-Null
try {
    Invoke-Checked -Command tar.exe -Arguments @(
        "-xzf", $Archive, "-C", $TempSource,
        "sandbox-runtime-$Revision/vendor/srt-win-src", "sandbox-runtime-$Revision/LICENSE"
    )
    $SourceRoot = Join-Path $TempSource "sandbox-runtime-$Revision"
    $Manifest = Join-Path $SourceRoot "vendor\srt-win-src\Cargo.toml"
    Invoke-Checked -Command cargo -Arguments @(
        "build", "--locked", "--manifest-path", $Manifest, "--target-dir", $SandboxCache,
        "--release", "--target", $RustTarget, "--bin", "srt-win"
    )
    $env:NOLA_SRT_WIN_PATH = Join-Path $SandboxCache "$RustTarget\release\srt-win.exe"
    $env:NOLA_SRT_LICENSE = Join-Path $SandboxCache "sandbox-runtime.txt"
    Copy-Item -LiteralPath (Join-Path $SourceRoot "LICENSE") -Destination $env:NOLA_SRT_LICENSE -Force
} finally {
    Remove-Item -LiteralPath $TempSource -Recurse -Force
}

if (-not $BundleLlama) {
    Remove-Item Env:NOLA_LLAMA_SERVER, Env:NOLA_LLAMA_CPP_SOURCE, Env:NOLA_LLAMA_BACKEND, Env:NOLA_LLAMA_COMMIT -ErrorAction SilentlyContinue
    Write-Host "Skipping build-time llama.cpp bundling (on-demand runtime mode). Pass -BundleLlama to embed llama.cpp."
    Invoke-Checked -Command node -Arguments @((Join-Path $PSScriptRoot "stage-native.mjs"), "--arch", $Architecture)
    Write-Host "Native runtime staged for Tauri packaging (lean on-demand mode)."
    exit 0
}

$LlamaRepository = [string]$NativeLock.llamaCpp.repository
$LlamaVersion = [string]$NativeLock.llamaCpp.release
$LlamaCommitPrefix = [string]$NativeLock.llamaCpp.commitPrefix

$ConfiguredLlamaSource = $env:NOLA_LLAMA_CPP_SOURCE
$LlamaSource = if ([string]::IsNullOrWhiteSpace($ConfiguredLlamaSource)) {
    Join-Path $WindowsRoot ".cache\llama.cpp-$LlamaVersion"
} else {
    [System.IO.Path]::GetFullPath($ConfiguredLlamaSource)
}

if (-not (Test-Path (Join-Path $LlamaSource "CMakeLists.txt"))) {
    if (-not [string]::IsNullOrWhiteSpace($ConfiguredLlamaSource)) {
        throw "NOLA_LLAMA_CPP_SOURCE does not contain a llama.cpp checkout: $LlamaSource"
    }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LlamaSource) | Out-Null
    Write-Host "Fetching the pinned llama.cpp release $LlamaVersion for the build cache..."
    Invoke-Checked -Command git -Arguments @("clone", "--branch", $LlamaVersion, "--depth", "1", $LlamaRepository, $LlamaSource)
}

$ResolvedLlamaCommit = (& git -C $LlamaSource rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0) {
    throw "Could not resolve the llama.cpp revision in $LlamaSource"
}
if (-not $ResolvedLlamaCommit.StartsWith($LlamaCommitPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "llama.cpp revision mismatch: expected $LlamaCommitPrefix, found $ResolvedLlamaCommit"
}
Write-Host "Verified llama.cpp $LlamaVersion at $ResolvedLlamaCommit"

if ($Backend -eq "cuda" -and [string]::IsNullOrWhiteSpace($ConfiguredLlamaSource)) {
    function Get-Sha256Hex {
        param([Parameter(Mandatory = $true)][string]$Path)
        $sha256 = [System.Security.Cryptography.SHA256]::Create()
        try {
            $stream = [System.IO.File]::OpenRead($Path)
            try {
                $hashBytes = $sha256.ComputeHash($stream)
                return ([System.BitConverter]::ToString($hashBytes) -replace '-', '').ToUpperInvariant()
            } finally {
                $stream.Dispose()
            }
        } finally {
            $sha256.Dispose()
        }
    }

    # Ship both the pinned upstream server and matching CUDA redistributables.
    $cache = Join-Path $WindowsRoot ".cache\llama-$LlamaVersion-windows-x64-cuda"
    $runtime = Join-Path $cache "runtime"
    New-Item -ItemType Directory -Force -Path $runtime | Out-Null
    $base = $LlamaRepository -replace '\.git$', ''
    foreach ($archive in $NativeLock.llamaCpp.windowsX64Cuda.archives) {
        $zip = Join-Path $cache $archive.name
        $expectedSha = $archive.sha256.ToUpperInvariant()
        if (!(Test-Path -LiteralPath $zip) -or
            (Get-Sha256Hex -Path $zip) -ne $expectedSha) {
            $partial = "$zip.part"
            Invoke-Checked -Command curl.exe -Arguments @(
                "--proto", "=https", "--fail", "--location", "--retry", "3",
                "--connect-timeout", "20", "--max-time", "600", "--output", $partial,
                "$base/releases/download/$LlamaVersion/$($archive.name)"
            )
            $actualSha = Get-Sha256Hex -Path $partial
            if ($actualSha -ne $expectedSha) {
                throw "Upstream CUDA archive SHA-256 mismatch: $($archive.name) (expected $expectedSha, got $actualSha)"
            }
            Move-Item -LiteralPath $partial -Destination $zip -Force
        }
        & tar.exe -xf $zip -C $runtime
        if ($LASTEXITCODE -ne 0) {
            throw "tar.exe failed extracting $($archive.name) with exit code $LASTEXITCODE"
        }
    }
    $LlamaServer = Get-Item -LiteralPath (Join-Path $runtime "llama-server.exe")
    foreach ($library in @("ggml-cuda.dll", "cudart64_13.dll", "cublas64_13.dll", "cublasLt64_13.dll")) {
        if (!(Test-Path -LiteralPath (Join-Path $runtime $library) -PathType Leaf)) {
            throw "Missing CUDA runtime library: $library"
        }
    }
} else {
    $LlamaBuild = Join-Path $WindowsRoot ".cache\llama-build-$LlamaVersion-$Architecture-$Backend"
    $ConfigureArguments = @(
        "-S", $LlamaSource,
        "-B", $LlamaBuild,
        "-A", $CMakeArchitecture,
        "-DGGML_NATIVE=OFF",
        "-DLLAMA_CURL=OFF",
        "-DBUILD_SHARED_LIBS=ON",
        "-DCMAKE_BUILD_TYPE=Release"
    )

    switch ($Backend) {
        "vulkan" { $ConfigureArguments += "-DGGML_VULKAN=ON" }
        "cuda" { $ConfigureArguments += "-DGGML_CUDA=ON" }
    }

    Write-Host "Building llama.cpp $LlamaVersion ($Architecture/$Backend)..."
    Invoke-Checked -Command cmake -Arguments $ConfigureArguments
    Invoke-Checked -Command cmake -Arguments @(
        "--build", $LlamaBuild, "--config", "Release", "--target", "llama-server", "--parallel"
    )

    $LlamaServer = Get-ChildItem -Path $LlamaBuild -Filter "llama-server.exe" -File -Recurse |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1
    if ($null -eq $LlamaServer) {
        throw "llama-server.exe was not produced under $LlamaBuild"
    }
}

$env:NOLA_WINDOWS_CLI_PATH = Join-Path $CargoTargetDirectory "$RustTarget\release\nola.exe"
$env:NOLA_LLAMA_SERVER = $LlamaServer.FullName
$env:NOLA_LLAMA_CPP_SOURCE = $LlamaSource
$env:NOLA_LLAMA_BACKEND = $Backend
$env:NOLA_LLAMA_COMMIT = $ResolvedLlamaCommit

Invoke-Checked -Command node -Arguments @((Join-Path $PSScriptRoot "stage-native.mjs"), "--arch", $Architecture)
Write-Host "Native runtime staged for Tauri packaging."

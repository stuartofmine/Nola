# GitHub 发布与软件更新

唯一公开项目：[stuartofmine/Nola](https://github.com/stuartofmine/Nola)。源码在 `main`，完整安装包放在 GitHub Releases，签名更新信息位于 `release/feed.json`，客户端匿名下载。

`update-source.json` 是随程序编译的当前 version/build、渠道、公开 feed URL 与 Ed25519 公钥。私钥只保存在发布者本机或 GitHub Actions Secret，不进入源码和安装包。源码、签名信息与安装包统一通过 GitHub 分发。

## GitHub Release 发布顺序

以下流程用于发布以下目标：macOS Apple Silicon (`aarch64`) 与 Intel (`x86_64`) 安装包、Android arm64 APK、macOS (`aarch64` / `x86_64`) CLI、Linux `x86_64` 和 `arm64` CLI（共 7 个本地发布包；Windows 桌面安装包由 GitHub Actions 自动构建上传）。软件版本、数据库格式和会话协议独立演进；数据库基线见[版本兼容策略](../docs/architecture/总体设计/VERSION_COMPATIBILITY.md)。

### 1. 固定版本与源码

在开发仓库运行以下命令。将 `VERSION` 和 `BUILD` 设为待发布版本和递增的构建号。

```sh
python3 scripts/releases/prepare_version.py --version "$VERSION" --build "$BUILD" --dry-run
python3 scripts/releases/prepare_version.py --version "$VERSION" --build "$BUILD"
python3 scripts/releases/prepare_version.py --check
cargo metadata --locked --no-deps --format-version 1 >/dev/null
```

审阅变更、提交并记录开发提交。用 `export_public.py --commit "$DEV_COMMIT" --destination "$SNAPSHOT"` 导出至新目录。在独立检出的公开 main 上应用并审阅快照差异，保留公开仓库独立维护的 feed、工作流及提交历史。推送后用 `git ls-remote origin refs/heads/main` 核对并记录完整 `PUBLIC_COMMIT`。从对应的源码构建制品。

Windows 工作流由 `publish_public.sh` 从指定开发提交的 `scripts/releases/windows-release.yml` 同步至公开仓库的 `.github/workflows/windows-release.yml`，其他公开工作流照常保留。发布 Release 或手动指定标签时，Windows 仅构建并上传 x64 CPU 桌面安装包（`Nola-windows-x86_64-V-setup.exe`），暂不发布 Windows CLI 压缩包。CUDA 版仍可在本地手动构建。

### 2. 单通预构建与准备制品（每个目标架构仅编译一次 Core）

默认使用统一预构建入口 `scripts/releases/stage_release.sh`（或直接运行 `scripts/releases/finalize_release.sh "$VERSION"` 自动调用预构建）：

```sh
./scripts/releases/stage_release.sh "$VERSION"
# 或一键完成预构建、公开源码同步、并行签名公证与 GitHub Release 发布：
./scripts/releases/finalize_release.sh "$VERSION" [--replace] [--no-stage]
```

单通构建保证每个目标平台的 Rust Core（`nola-app`）仅编译一次，不产生跨阶段失效或无用产物链接：

- **Web 静态前端**：`apps/web/frontend` 仅构建并经 `package_cli.py` 校验一次，供全部 macOS / Linux CLI 归档复用。
- **macOS (`aarch64-apple-darwin` / `x86_64-apple-darwin`)**：通过共享缓存包装器 `nola_cargo` 与统一 `MACOSX_DEPLOYMENT_TARGET=15.0`、`CARGO_INCREMENTAL=0` 单通执行 `--bin nola --lib`，产出的 `nola` 与 `libnola_app.a` 同时供独立 CLI 公证包和后续 `xcodebuild archive`（`NolaCore` + `NolaRuntime` 串行复用，`0` 个 Rust crate 重编）直接命中 `Fresh`。两套 macOS CLI 公证请求并行提交至 Apple Notary。
- **Android (`arm64-v8a`)**：固定 `NOLA_ANDROID_ABIS=arm64-v8a` 且 `build_android_core.sh` 全配置仅产出 `staticlib`（`cargo rustc --lib --crate-type=staticlib`），跳过未使用的 `x86_64` 模拟器架构及 `rlib`/`cdylib`（`libnola_app.so`）Thin-LTO 链接。
- **iOS (`iphoneos` / `iphonesimulator`)**：`build_apple_core.sh` 全配置仅产出 `staticlib`，跳过未使用的 `libnola_app.dylib` 链接。
- **Linux (`x86_64-unknown-linux-gnu` / `aarch64-unknown-linux-gnu`)**：经 `cargo zigbuild` 仅构建 `--bin nola`，不重复构建库目标或前端静态资源。
- **Windows (`windows-release.yml`)**：GitHub Actions 同时缓存根 workspace `target`、`apps/windows/src-tauri/target` 与 `srt-win` 沙盒辅助程序产物。

最终 `build/releases/$VERSION/packages` 目录包含以下制品；签名前自动核对应用版本和构建号，避免把旧二进制按新版本重命名。

| 文件（V 表示版本） | 构建和验收 |
| --- | --- |
| Nola-macos-aarch64-V.pkg、Nola-macos-x86_64-V.pkg | 分别从 Apple Silicon (`arm64`) 与 Intel (`x86_64`) 的 Release 导出用 Developer ID Application 签名的 Nola.app，开启 Hardened Runtime 和可信时间戳，用下方命令生成签名、公证的安装包。Intel 构建自动跳过 Apple Silicon 专属的 MLX 运行时。 |
| Nola-android-V.apk | Android Release 构建使用 `NOLA_ANDROID_ABIS=arm64-v8a` 和 direct 分发模式；先 zipalign，再用既有发布密钥签名。用 `apksigner verify --verbose --print-certs` 与上版核对签名证书，用 aapt 检查 versionName/versionCode。 |
| Nola-cli-macos-aarch64-V.tar.gz、Nola-cli-macos-x86_64-V.tar.gz | 分别用 `aarch64-apple-darwin` 与 `x86_64-apple-darwin` 的 Release 二进制和构建后的 Web 静态资源打 tar.gz，保留执行权限。 |
| Nola-cli-linux-x86_64-V.tar.gz、Nola-cli-linux-aarch64-V.tar.gz | 分别用两种 Linux 架构构建，解包后在匹配环境运行 CLI。 |
| Nola-cli-linux-x86_64-musl-V.tar.gz、Nola-cli-linux-aarch64-musl-V.tar.gz | 全静态链接（`static-pie` + `OPENSSL_STATIC=1`）Linux musl CLI，适用于 Alpine/任意容器和旧 glibc 环境；由 `.github/workflows/linux-musl-release.yml` 在 Release 发布后自动构建上传，也可用 `scripts/build_linux_musl_release.sh --arch x86_64\|aarch64 [--upload vV]` 本地构建。 |

CLI 归档应从空暂存目录组装，只复制发行用资源。检查 `tar -tzf` 清单，排除用户生成的 agent_artifacts、日志、数据库和系统杂项文件。带托管浏览器的 CLI ZIP 使用单独的 `package_cli.py` 打包。

覆盖安装验收时，先打开旧版 Nola，再运行新版安装包。macOS 的 `preinstall` 会向安装目录内的主程序和辅助进程发送 SIGTERM，等待 5 秒后强制终止仍在运行的进程。若仍无法退出，安装会中止。安装成功后 `postinstall` 为当前用户启动新版。Windows 的 NSIS 安装器通过 Restart Manager 自动关闭目标程序，权限不足时保留 Tauri 的错误提示。两端都应确认其他目录的副本和独立 CLI 未被关闭。安装会中断正在进行的任务。

### 3. macOS 安装包签名和公证

发布机钥匙串应持有同一 Apple 团队的 Developer ID Application 和 Developer ID Installer 身份及各自私钥。首次配置公证凭据时执行下列命令，输入 Apple 开发者账户邮箱及 App 专用密码。后续发布复用此配置。

```sh
xcrun notarytool store-credentials Nola-Notary --team-id "$TEAM_ID" --apple-id "$APPLE_ID_EMAIL"
```

将 `APP` 指向已导出的签名应用，将 `UNSIGNED_PKG` 指向新的暂存文件。以下命令在 macOS 发布机执行。

```sh
codesign --verify --deep --strict "$APP"
codesign -dv --verbose=4 "$APP" 2>&1
pkgbuild --component "$APP" --install-location /Applications --scripts scripts/releases/pkg_scripts "$COMPONENT_PKG"
productbuild --package "$COMPONENT_PKG" "$UNSIGNED_PKG"
export NOLA_INSTALLER_IDENTITY="Developer ID Installer: $SIGNER_NAME ($TEAM_ID)"
scripts/releases/notarize_pkg.sh "$UNSIGNED_PKG" "$PACKAGES/Nola-macos-$ARCH-$VERSION.pkg"
```

脚本等待 Apple 返回 Accepted，附票并用 stapler 和 Gatekeeper 验证后才生成最终文件。工作目录保留提交回执。若 Apple 拒绝，凭提交 ID 执行 `xcrun notarytool log "$ID" --keychain-profile Nola-Notary` 检查原因。

### macOS CLI 单独签名与公证

在 strip 和所有二进制修改完成后执行。将 `CLI` 指向准备放入 tar.gz 的最终 `nola`，在新的暂存目录运行以下命令。

```sh
codesign --force --identifier com.nola.cli --sign "$NOLA_APPLICATION_IDENTITY" --options runtime --timestamp "$CLI"
ditto -c -k "$CLI" cli-notary.zip
xcrun notarytool submit cli-notary.zip --keychain-profile Nola-Notary --wait
codesign --verify --strict --check-notarization "$CLI"
```

确认 Apple 返回 Accepted 后，将同一文件按 `nola-V-macos-<arch>/nola`（`aarch64` 或 `x86_64`）打入 tar.gz。裸 Mach-O 的公证票据由系统在线查询；GUI 安装包的票据只覆盖该安装包。发布器会从最终 tar.gz 中取出 CLI，检查 Developer ID Application 签名并在线核验公证。

### 4. 发布、重试与旧版清理

在上述 macOS 发布机运行。发布器使用 GitHub token 或 Git 凭据助手。它检查公开提交的版本与构建号、macOS 安装包与 CLI 公证、全部本地发布包的远端大小与 SHA-256，并在草稿上传完毕后公开为 Latest。

```sh
python3 scripts/releases/publish_release.py publish --packages "$PACKAGES" --public-commit "$PUBLIC_COMMIT"
python3 scripts/releases/publish_release.py verify --packages "$PACKAGES" --public-commit "$PUBLIC_COMMIT"
```

上传中断后用原目录和同一提交重跑；已上传且一致的文件会被复用。遇到摘要冲突必须先核对制品。已发布的同版本仅校验。常规发布保留历史 Release；明确要求替换旧版时，在验证新版下载及更新 feed 引用后，按指定 tag 单独清理旧 Release 和对应标签。

## 启用客户端自动更新时签名并发布 feed

使用仓库外、仅本人可读的 Ed25519 私钥；工具要求 OpenSSL 3：

```sh
python3 scripts/releases/sign_update_feed.py public-key \
  --openssl /path/to/openssl-3 --private-key /secure/path/signing.pem
```

只把公钥写入 `update-source.json`。对当前实际发布目标填写 manifest；包 URL 使用明确 tag：`https://github.com/stuartofmine/Nola/releases/download/vVERSION/FILENAME`。说明为纯文本，时间为 UTC Unix 秒，`store_schema` / `store_epoch` 必须匹配当前源码常量。示例不是可直接上传的正式信息。

```sh
python3 scripts/releases/sign_update_feed.py sign \
  --openssl /path/to/openssl-3 --private-key /secure/path/signing.pem \
  --source release/update-source.json --manifest /staging/manifest.json \
  --artifact-dir /staging/packages --output /staging/feed.json
cargo run --locked -p nola-app --bin nola -- update verify-feed \
  --source release/update-source.json --feed /staging/feed.json
```

在 Releases 中先建立 draft、上传真实完整包并确认 GitHub 返回的 SHA-256 与签名 manifest 一致，再发布该 draft，最后将已验证的 feed 提交到公开 `main`。不要上传测试夹具、密钥、数据库或仅替换一个可执行文件。

客户端允许最多五跳 HTTPS；仅允许同源及 GitHub → 官方 `release-assets.githubusercontent.com` 跳转，拒绝降级、嵌入凭据、其他来源。无 GitHub Token 内置到客户端；每个安装包仍须匹配已签名的大小和 SHA-256。

## 启用与续签

完成线上包和 feed 发布后，再检查实际 HTTPS 链路：

```sh
python3 scripts/releases/activate_source.py --source release/update-source.json \
  --target cli-macos-aarch64 --dry-run
```

该守卫先调用当前 Rust 协议验证器，再流式核对线上包。失败不写源，不能把 404 或错误签名当成“最新”。源是构建时数据，已安装的旧二进制不会被脚本偷偷改写。

feed 有效期为 28 天。`refresh-update-feed.yml` 在其配置变更后和每周验证原签名并仅更新时间戳，不改变版本、目标、说明或包摘要，生成新签名并经 Rust 再验证后提交。需要仓库 Actions Secret **NOLA_UPDATE_SIGNING_KEY**；私钥通过 GitHub 加密 Secret 保存，不放进 workflow 文本或日志。没有 Secret 时明确跳过续签，首次本机签名发布仍可用，但维护者必须在到期前手动续签。

```sh
python3 scripts/releases/refresh_feed.py --openssl /path/to/openssl-3 \
  --private-key /secure/path/signing.pem
```

私有源码仓库历史不随首次公开提交发布；后续在公开仓库正常审阅和提交。真实模型验收工作流仍仅手动触发，不因公开仓库 push 自动产生模型费用。

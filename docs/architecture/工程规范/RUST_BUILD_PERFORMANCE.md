# Rust 构建性能

更新于 2026-12-29。目标是缩短稳定工具链下的开发反馈时间，并限制磁盘和内存占用。
构建参数调整不改变 Nola 2.0.0 兼容基线、已发布协议/ABI、SQLite `user_version = 2`、panic 策略或 Release 优化级别。

## 当前策略

- dev/test 的 workspace crate 显式使用 256 个 codegen units。关闭 incremental 时，
  Cargo 原本会使用 16 个；第三方依赖仍固定为 16，避免复制整套依赖编译产物。
- 产品构建及 `test_rust.sh` 共用资源预算：最多 4 个 Cargo job，每 4 GiB 内存一个；
  内存未知时最多 2 个，最低 1 个。Linux 同时读取 cgroup 内存限制。
- 优先保留调用者的 `CARGO_BUILD_JOBS`，Cargo 的 `-j` 仍优先。可用
  `NOLA_RUST_BUILD_JOBS=2` 限制并发；`NOLA_RUST_BUILD_JOBS=cargo` 交回 Cargo 本身。
  直接运行 Cargo 不经过辅助脚本，需要按机器设置 `-j` 或本地配置。
- `dev` 只给 `nola-app` 启用增量编译。每个 SDK 和架构首次构建会生成自己的缓存。
  磁盘紧张时可以用 `CARGO_INCREMENTAL=0` 关闭。Release 的优化级别和产物类型保持原配置。
- Xcode 的 Debug 和 Test 使用 Cargo `dev`。iOS 在 `dev` 与 `release` 下均只生成客户端链接所需的静态库（`--crate-type=staticlib`），不链接未使用的 `cdylib`。
  macOS 的静态库、内嵌命令行程序和独立 CLI 默认统一使用宿主机 `*-apple-darwin` target triple、`MACOSX_DEPLOYMENT_TARGET=15.0`（Release 下固定 `CARGO_INCREMENTAL=0`）与共享 `nola_cargo` 包装器；`NolaCore.xcodeproj` 中 `NolaRuntime` 显式依赖 `NolaCore` 避免双 Cargo 进程并发争抢 `.cargo-lock`，发布预构建单通 `--bin nola --lib` 后 `xcodebuild archive` 直接 `Fresh` 零重编复用。
  Xcode 读取 Cargo 生成的依赖文件，跟踪实际编入的源码、脚本、JSON 和其他资源。
  构建脚本、工具链、锁文件和各包的清单也会触发重新检查。
- Android Studio 调试时按设备 ABI 构建 `dev` 静态库，输出在 `app/build/rust/debug/<abi>`。
  命令行可用 `./gradlew :app:assembleDebug -Pandroid.injected.build.abi=arm64-v8a` 只构建 arm64。
  不指定 ABI 时仍覆盖配置的全部架构。Release 和单独运行 `build_android_core.sh` 默认用 `release`，全配置统一通过 `cargo rustc --lib --crate-type=staticlib` 仅生成 JNI 静态归档，跳过未使用的 `libnola_app.so` Thin-LTO 链接。
  Gradle 每次都让 Cargo 检查输入。调试静态库在同一文件系统上使用硬链接，避免重复读取整份归档。
- 调试移动端的发布性能时，可以给 Xcode 传入 `NOLA_CARGO_PROFILE=release`，
  或给 Gradle 设置环境变量 `NOLA_ANDROID_CARGO_PROFILE=release`。日常开发无需手动清理缓存。

## 开发构建实测

2026-12-29 在 10 核、16 GiB 的 Apple Silicon 上使用已有依赖和真实工程产物计时。
下表记录单次运行的墙钟时间。首次下载依赖、首次为新架构编译和发布构建耗时会更长。

| 场景 | 耗时 | 核对方式 |
| --- | ---: | --- |
| iOS 模拟器 Debug，替换聊天页实现 | 78.15 秒降到 46.86 秒 | 在同一份工程中先构建原版，再构建拆分后的视图。两次均编译 `ChatView.swift` 和 `MainTabView.swift` 并重新链接 |
| iOS 模拟器 arm64，仅重新编译 `nola-app` 静态库 | 11.52 秒降到 2.68 秒 | 同一 `dev` 配置下更新 `lib.rs` 时间戳，对比关闭和开启包级增量编译 |
| iOS 模拟器 Debug，更新嵌入的 `command_contract.json` 时间戳 | 16.55 秒 | Xcode 调用 Cargo 重编 `nola-app` 用了 5.12 秒，未触发 Swift 编译 |
| iOS 模拟器 Debug，无改动 | 6.37 秒 | Xcode 跳过 Rust 和 Swift 编译 |
| macOS Test，无改动 | 5.43 秒 | `build-for-testing` 跳过 Rust 和 Swift 编译 |
| Android Debug，arm64 单架构，更新嵌入 JSON 时间戳 | 11.92 秒 | `assembleDebug` 重编 `nola-app` 并打包 JNI 库 |
| Android Debug，arm64 单架构，无改动 | 1.64 至 1.75 秒 | 两次 `assembleDebug` 检查并复用 Cargo 归档 |

复测时固定架构、配置和 DerivedData 的传参方式。即使解析到了同一目录，显式指定
`-derivedDataPath` 和采用 Xcode 默认值也可能选用不同的模块缓存，触发 SwiftPM 依赖重编。
跨平台共享 Cargo 构建目录时，并发编译可能等待文件锁，测量单个平台时请分别计时。

## 社区方案核对

| 方案 | 采用方式和边界 |
| --- | --- |
| [Cargo 构建性能指南](https://doc.rust-lang.org/cargo/guide/build-performance.html) / [profile](https://doc.rust-lang.org/cargo/reference/profiles.html) | 实测并采用有界并发与 workspace codegen units；保留 debug=0 和依赖产物复用。 |
| [mr-boxington](https://mr-boxington.jdx.dev/limits) | 延续现有接入；最终 staticlib 不能共享缓存，不能把它的重新编译误报成缓存故障。构建脚本不安装工具或改全局设置。 |
| [sccache](https://github.com/mozilla/sccache/blob/v0.19.0/src/compiler/rust.rs) | 开发构建优先使用已有的 sccache 缓存可共享的依赖，`nola-app` 由 Cargo 增量编译。选择规则见[共享编译缓存](RUST_BUILD_CACHE.md)。 |
| LLD / [mold](https://github.com/rui314/mold) / [wild](https://github.com/wild-linker/wild) | 按目标平台评估；Linux 链接器参数不能套到 Apple SDK，也不能消除 staticlib 的代码生成。当前 Apple 链接器保持原配置。 |
| Cranelift、并行前端、workspace feature-unification | Cargo 当前指南中的这些配置需要 nightly/不稳定功能；当前发布路径继续使用 stable。 |
| [cargo-hakari](https://docs.rs/cargo-hakari/latest/cargo_hakari/) | 可统一 features、减少组合重复；其 workspace-hack 会改变依赖特性并集，尚未用于本项目的 Apple/Android/Windows 多目标图。当前保留真实 feature 隔离。 |

## 隔离实测

以下是 2026-11-14 的历史基准：Apple Silicon，10 核、16 GiB；Rust/Cargo 1.99.0；当时的旧 workspace package `nola_application --lib`；opt-level=0、debug=0、incremental=false、无 compiler wrapper。先下载依赖，再离线计时。每种配置使用全新临时 target；两轮反向顺序复测，另补 16 units / 4 jobs 对照。该表没有在当前 8-crate workspace 的 `nola-app` 上重跑，不代表当前 crate 的构建耗时。

| Workspace units / jobs | 冷构建（秒） | 保留依赖、重编本 crate（秒） | target 占用（MiB） |
| --- | --- | --- | --- |
| 16 / 2 | 38.48–42.64 | 9.58 | 741 |
| 256 / 2 | 37.44–38.75 | 9.53 | 747 |
| 16 / 4 | 32.79 | 8.90 | 741 |
| 256 / 4 | 29.55–30.61 | 9.00 | 747 |

该样本冷构建缩短约 23–28%，单 crate 重编约 6%，target 占用增加约 0.8%。
热构建约 0.27–0.37 秒，重新编译产物为 0。主要收益来自依赖并行，不能把冷构建收益
当作每次编辑、全部客户端或移动端 Release 的收益。此表是实际墙钟时间，不使用缓存工具的估算节省值。

```sh
# 下载不计入下面的计时。可换成本机实际 target。
cargo fetch --locked --target aarch64-apple-darwin
python3 scripts/benchmark_rust_build.py --package nola-app \
  --output .artifacts/rust-build-comparison
```

基准保留 JSON 和 Cargo timing HTML，依次测冷构建、热构建和只清理本 crate 后重编。
只清理本轮创建的临时 target，不清空用户 target；成功或失败后均回收临时目录。


## 最终静态库缓存验证

本机单独安装官方 sccache v0.19.0，并在安装前核对 GitHub release asset 的 SHA-256。
该安装步骤不在构建脚本内。缓存默认限制为 4 GiB，可显式覆盖。

以下静态库数据同样是旧 workspace 中 `nola_mobile_bindings` 的历史测量，不是当前 `nola-app` 的实测。旧测试对 Mac ARM64 dev 静态库保留依赖、只清理本 crate：强制重新编译整脚本 5.15 秒，缓存恢复 1.51–1.87 秒；Cargo 阶段分别 4.38 / 0.63–0.73 秒。sccache 统计新增一次 Rust cache hit；恢复后的 `.a` 与先前产物逐字节相同，复制目标的修改时间保持不变。当前 native FFI crate 为 `nola-app`；这些数字不能用来宣称当前 iOS/Android Release 已测得同等加速。

`NOLA_RUST_BUILD_CACHE=sccache` 可显式选择；`mbx` / `off` 可覆盖静态库的 auto 选择。
显式 `RUSTC_WRAPPER` / `RUSTC_WORKSPACE_WRAPPER` 包括空值，仍由调用者控制。
同时启动多个完整客户端构建时，可以显式降低 jobs，避免各进程的并行度累加。

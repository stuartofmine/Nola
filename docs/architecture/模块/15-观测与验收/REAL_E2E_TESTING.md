> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../总体设计/VERSION_COMPATIBILITY.md)

# Real End-to-End Testing

Nola uses one test matrix for evidence that crosses real process, provider, Core,
storage, and UI boundaries. A test name containing `EndToEnd` is not evidence by
itself. Real acceptance scenarios must use the configured model, production
defaults, isolated persisted state, and observable product output.

## Evidence layers

| Layer | Proves | Does not prove |
|---|---|---|
| Contract | Core state transitions and protocol invariants | Host wiring or UI |
| System | Provider, Agent Host, Core, tools, persistence, recovery | Rendered product UI |
| Product UI | The real client process and rendered user-visible result | Other clients |

Mocks and deterministic SSE fixtures remain useful contract tests. They must not
be described as real-provider or full product E2E evidence.

## Running the current product clients

From the repository root, select the platform processes to run and a private evidence directory. Set the provider endpoint, protocol, model and API key as described in the [quality guide](../../../quality/README.md).

```bash
python3 scripts/e2e/run_real_e2e.py --platforms cli,web,macos,ios,android --evidence-dir "$NOLA_E2E_EVIDENCE_DIR"
```

Read `manifest.json` for each selected platform's outcome. An installed Windows Tauri test requires a Windows host. For extended tool, extension and delegation workloads use the individual commands in the quality guide. Preserve failed runs alongside reruns. Report separately which actions were driven by a real provider, a scripted provider or direct user interaction.

## CI tiers

Public pull-request CI runs the matrix parser, receipt schema, fallback failure
evidence, and central Judge tests without credentials. Real product execution is
defined in `.github/workflows/real-e2e.yml` and requires a controlled self-hosted
macOS runner labeled `nola-real-e2e`; that runner owns the required simulators,
Chrome integration, local signing state, and real-model configuration. Configure
the `NOLA_REAL_E2E_CONFIG_JSON` secret and set the
`NOLA_ENABLE_NIGHTLY_REAL_E2E` repository variable to `1` for scheduled full
runs. Manual dispatch can select `smoke` or `full`. Receipts and redacted logs
are uploaded even when a scenario fails.

The Web product scenario uses `apps/web/.venv/bin/python` and requires the Playwright
browser installation owned by that environment. It never falls back to Xcode's
system Python, because doing so makes the same repository pass or fail depending
on shell path ordering.

The native macOS managed-browser scenario does not use that Python environment. Xcode bundles a
pinned standalone Node runtime plus `playwright-core` into `Nola.app`; tests execute the copy inside
the built product and then cross the Rust `browser_*` adapter. Chrome extension tests remain
separate because they validate the attached, signed-in browser path.

Mobile lifecycle scripts accept `NOLA_REAL_SKIP_ANDROID=1` or
`NOLA_REAL_SKIP_IOS=1` for focused failure reproduction. Xcode wrappers create
isolated DerivedData directories by default. Set a wrapper's documented
DerivedData environment variable only when intentionally reusing one build
within a single test run.

Native provider acceptance is split into independent Android and iOS scenarios.
`NOLA_REAL_MOBILE_PLATFORM=android|ios|all` controls the shared wrapper. Android
real-provider tests are force-executed instead of accepting Gradle's
`UP-TO-DATE` result. Both platforms route through the transparent provider probe
and must retain a sanitized `provider_trace`; a passing XCTest/JUnit report with
zero observed upstream requests fails the central judge.

Android device setup is a shared lifecycle contract. The adapter must wait for
`sys.boot_completed=1`, report whether it starts or reuses a device, and validate
the device ABI before Gradle or instrumentation begins. When an adapter owns an
emulator, teardown waits until its serial disappears from ADB before another
scenario can start the same AVD. Sending `emu kill` and returning immediately is
not valid cleanup because it creates a shutdown/start race in sequential suites.

Failure evidence is part of the contract. UI tests must capture the last known
DOM/native accessibility state, visible transcript, timeline, event stream,
provider traffic, durable-store metadata, screenshot when available, and process
log before teardown. A failing test that leaves only a stack trace is itself an
invalid E2E adapter.

Streaming UI timelines must also be monotonic within one assistant delivery.
Once text is visible, a lagging cumulative Core snapshot that is merely a prefix
of the accepted text must not clear and replay the bubble. Genuine divergent
content may replace a projection, but ordinary Part/message-identity transitions
must preserve the stable prefix. The central `ui_progressive` validator rejects
text shrinkage even when the final transcript and screenshot look correct.

As a final safety net, the matrix runner creates a failed `scenario-process`
step when the platform adapter produces no receipt. It retains the process log
and exit metadata without converting infrastructure failure into product success.

## Regression requirements

Every production incident must add a scenario with the same relevant defaults
and persisted-state shape. In particular, multi-tool regressions must not force
`parallel_tool_calls=true`; checkpoint recovery must start from a real persisted
checkpoint; and the next turn must prove the failed task did not leak forward.

Native-client acceptance runs must override their application-support and cache
roots with per-run temporary directories. A test that creates sessions in the
user's production database is invalid even when its assertions pass.

`parallel_tool_calls` is a request preference, not a response-validation rule.
When a provider returns a valid batch of tool calls, the host must forward the
complete batch to Core. The corresponding real-model regression must make a
second, unrelated turn in the same conversation and assert an exact answer with
zero tool calls; this detects both rejected batches and leaked prior intent.

Mocks must cover provider behavior outside requested preferences. A mock that
always obeys `parallel_tool_calls=false` cannot validate recovery from a provider
that still emits multiple calls in one assistant turn.

The smoke matrix must always contain at least one real-model chain for each client
platform: CLI, Web, macOS, iOS, and Android. The full matrix additionally covers
memory, data sources, Skills, compaction, cancellation, permissions, and rendered
structured output.

The macOS full matrix includes an explicit `safe`-mode denial scenario. It
requires exactly one visible permission request, proves the denied tool never
entered execution, and verifies that Core resumes to one persisted assistant
answer. The structured-render scenario requires at least three assistant body
mutations so a final-only Markdown render cannot pass as streaming.

The current product has no independent Backend acceptance lane. Remote execution
acceptance starts an owned Rust Host with an isolated Store and the selected real
model route. Browser/mobile submission, exact approval, committed Run/result,
physical side effects, disconnect/reconnect, cancellation, and cold restoration
must be checked separately. Loopback or adb reverse does not prove real LAN,
Bonjour, firewall, or physical-device background behavior. Standalone prototype
replay is design evidence and never counts as a real-model platform lane.

Both matrix loading and the standalone coverage audit check that referenced
repository entry scripts exist. A missing or moved script is a matrix error and
contributes no declared lane; it must never be compensated for with a synthetic
passing receipt. Declaration completeness still does not mean execution passed.

Real-model assertions verify protocol outcomes, persisted state, tool events,
privacy boundaries, and unique markers. They must not depend on incidental model
wording. Every Agent run must reach exactly one terminal outcome; a run that
remains `running` until the scenario deadline is a product failure, not a test
retry condition.

The normal provider budget is deliberately bounded. Explicit long-running or
academic workflows may raise `NOLA_LLM_HTTP_TIMEOUT_SEC` and the stream timeout
variables at launch; ordinary interactive runs must not inherit an unbounded or
15-minute request stall.

## Integrated CLI and Web acceptance

Exercise the production CLI and Web UI from the platform runner. The CLI checks isolated persisted state and the Web workflow checks rendered pages, including a Skill invoked from the original conversation and memory retrieved by a new conversation. See the [quality guide](../../../quality/README.md) for the separate long-running real-provider workload.

Core v2 assistant output is a stable Part projection, not an append-only delta
stream. E2E adapters must fold `core_part_updated` by stable `part_id`, preserve
first-appearance order, and replace each Part with its latest text. Depending on
the transport, the serialized Part discriminator can be `kind` or `type`.
Concatenating every update duplicates text; reading only legacy
`assistant_delta` produces an empty answer and can create duplicate persisted
assistant messages.

Assertions distinguish product contracts from model phrasing. Unique dynamic
markers, tool terminal outcomes, durable state, artifact contents, and permission
effects are hard requirements. Markdown wrappers, explanatory prose, or a final
newline are not failures unless the product contract explicitly requires exact
bytes. Trace sequence is checked as strictly ordered and unique within each run;
filtered internal events may leave valid gaps.

For external coding agents, verify the installed runtime, the selected model and a persisted child-session result before recording coverage. Verify Goal completion from the worker's stored state and the tool receipts referenced by its acceptance record. The CLI real-provider runner exercises this worker in a new process.

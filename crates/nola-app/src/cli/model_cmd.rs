// SPDX-License-Identifier: AGPL-3.0-only
//! Model management, local model acquisition, catalog, and connection probe CLI handlers.

use crate::json_args::JsonValueExt;
use super::*;

const MAX_MLX_SNAPSHOT_FILE_BYTES: u64 = 128 * 1024 * 1024 * 1024;

fn remove_non_symlink_path(p: &Path) {
    if let Ok(meta) = fs::symlink_metadata(p) {
        if !meta.file_type().is_symlink() {
            let _ = if meta.is_dir() { fs::remove_dir_all(p) } else if meta.is_file() { fs::remove_file(p) } else { Ok(()) };
        }
    }
}

pub(super) fn handle_model_cmd(store: &Store, workspace: &Path, args: &[String], locale: TuiLocale) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("apply-config") => {
            let path = args.get(1).map(PathBuf::from).unwrap_or_else(|| resolve_default_config_path(workspace));
            let route = resolve_model_route(&apply_config_file(store, &path)?)?;
            println!("{}", json!({
                "applied": true, "path": path.display().to_string(),
                "connection": route.connection_id, "model": route.model,
                "protocol": route.protocol.as_str(), "endpoint": route.endpoint
            }));
            Ok(0)
        }
        Some("list") | None => {
            let cfg = load_active_config(store);
            if output::for_programs() || args.iter().any(|arg| arg == "--json") { output::print_value(&redacted_llm_json(&cfg)); return Ok(0); }
            let rows: Vec<Vec<String>> = cfg.llm.connections.iter().flat_map(|connection| connection.models.iter().map(|model| {
                vec![model.id.clone(), model.context_window.map_or_else(|| "-".into(), nola_types::context_size), connection.id.clone(), connection.endpoint.clone()]
            })).collect();
            if rows.is_empty() { println!("{}", output::say("No models yet. Connect one with: nola config")); return Ok(0); }
            output::table(&["MODEL", "CONTEXT", "CONNECTION", "ADDRESS"], &rows);
            if let Some(chosen) = &cfg.llm.default_model { println!("\n{}", output::say_with("Default model: {model}", &[("{model}", &chosen.model)])); }
            Ok(0)
        }
        Some("connections") => {
            let llm = redacted_llm_json(&load_active_config(store));
            output::print_value(&json!({"connections": llm.get("connections").cloned().unwrap_or_else(|| json!([]))}));
            Ok(0)
        }
        Some("antigravity") => match args.get(1).map(String::as_str).unwrap_or("status") {
            "status" | "models" => {
                let probe = nola_llm::discover_agy_models(None);
                output::print_value(&probe);
                Ok(if probe.error.is_none() { 0 } else { 1 })
            }
            "connect" => {
                let set_default = args.iter().any(|a| a == "--default");
                let probe = nola_llm::discover_agy_models(None);
                if let Some(err) = &probe.error { return Err(err.clone()); }
                let mut edit = crate::model_control::edit::ModelConfigEdit::load(store, "antigravity").map_err(|(_, msg)| msg)?;
                let cfg = &mut edit.cfg;
                let default_model = probe.current_model.clone()
                    .or_else(|| probe.models.first().map(|m| m.model_id.clone()))
                    .unwrap_or_else(|| nola_llm::DEFAULT_AGY_MODEL.to_string());
                let model_entries: Vec<ModelEntry> = probe.models.iter().map(|m| ModelEntry {
                    id: m.model_id.clone(), context_window: Some(1_048_576), max_output_tokens: Some(65_536),
                    capabilities: Some(nola_types::ModelCapabilities {
                        tool_calls: true, image_input: true, native_pdf_input: false, reasoning: true,
                        sampling_parameters: false, stream_reasoning: true,
                        supported_reasoning_levels: vec!["low".into(), "medium".into(), "high".into()],
                        ..Default::default()
                    }),
                    ..Default::default()
                }).collect();
                let conn_id = "antigravity".to_string();
                let new_conn = ConnectionConfig {
                    id: conn_id.clone(), endpoint: nola_llm::DEFAULT_AGY_ENDPOINT.to_string(),
                    protocol: Some("antigravity_acp".into()), provider: Some("antigravity".into()),
                    api_key: None, api_key_env: None, headers: Default::default(), models: model_entries,
                };
                if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) { *existing = new_conn; }
                else { cfg.llm.connections.push(new_conn); }
                if set_default || cfg.llm.default_model.is_none() {
                    cfg.llm.default_model = Some(DefaultModelSelection { connection: conn_id.clone(), model: default_model.clone() });
                }
                edit.commit(store, false, None).map_err(|(_, msg)| msg)?;
                output::print_value(&json!({
                    "connected": true, "connection_id": conn_id, "protocol": "antigravity_acp",
                    "binary_path": probe.binary_path, "server_version": probe.server_version,
                    "default_model": default_model, "set_default": set_default, "models_count": probe.models.len(),
                }));
                Ok(0)
            }
            other => Err(format!("unknown `nola model antigravity` subcommand '{other}' (expected: status | connect [--default])")),
        },
        Some("discover") => {
            let cfg = load_active_config(store);
            let (mut target_id, mut save_discovered) = (None, false);
            for a in &args[1..] {
                if a == "--save" || a == "--apply" { save_discovered = true; }
                else if !a.starts_with('-') && target_id.is_none() { target_id = Some(a.as_str()); }
            }
            let conn = catalog_connection(&cfg, target_id)?;
            let (discover_url, rows) = crate::model_control::discovery::discover(conn, cfg.network_policy.as_deref() != Some("deny"))?;
            let discovered: Vec<_> = rows.iter().map(|row| json!({
                "id": row["model_id"], "name": row["display_name"],
                "context_window": row["context_window"], "output_limit": row["output_limit"]
            })).collect();
            if save_discovered { crate::model_control::discovery::save_discovered(store, conn, &rows)?; }
            output::print_value(&json!({
                "ok": true, "connection_id": conn.id, "endpoint": conn.endpoint,
                "discover_url": discover_url, "saved": save_discovered,
                "count": discovered.len(), "models": discovered
            }));
            Ok(0)
        }
        Some("configure") => {
            let (mut conn_id, mut conn_name, mut endpoint, mut protocol, mut provider) = (None, None, None, None, None);
            let (mut model_id, mut model_name, mut api_key, mut api_key_env, mut credential_ref) = (None, None, None, None, None);
            let (mut set_default, mut i) = (false, 1);
            let next_val = |i: &mut usize, msg: &str| -> Result<String, String> {
                *i += 1;
                args.get(*i).cloned().ok_or_else(|| msg.to_string())
            };
            while i < args.len() {
                match args[i].as_str() {
                    "--id" => conn_id = Some(next_val(&mut i, "--id requires a connection id")?),
                    "--name" => conn_name = Some(next_val(&mut i, "--name requires a value")?),
                    "--endpoint" | "--url" => endpoint = Some(next_val(&mut i, "--endpoint requires a URL")?),
                    "--protocol" => protocol = Some(next_val(&mut i, "--protocol requires a value")?),
                    "--provider" => provider = Some(next_val(&mut i, "--provider requires a value")?),
                    "--model" | "-m" => model_id = Some(next_val(&mut i, "--model requires a model id")?),
                    "--model-name" => model_name = Some(next_val(&mut i, "--model-name requires a value")?),
                    "--api-key" => api_key = Some(next_val(&mut i, "--api-key requires a value")?),
                    "--api-key-env" => api_key_env = Some(next_val(&mut i, "--api-key-env requires an env var")?),
                    "--credential-ref" => credential_ref = Some(next_val(&mut i, "--credential-ref requires a vault key")?),
                    "--default" => set_default = true,
                    other => return Err(format!("unknown model configure option '{other}'")),
                }
                i += 1;
            }
            if conn_id.is_none() && endpoint.is_none() && !io::stdin().is_terminal() {
                const MAX_STDIN_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
                let mut raw = String::new();
                io::stdin()
                    .take(MAX_STDIN_CONFIG_BYTES + 1)
                    .read_to_string(&mut raw)
                    .map_err(|e| format!("failed to read stdin: {e}"))?;
                if raw.len() as u64 > MAX_STDIN_CONFIG_BYTES {
                    return Err(format!("model configure JSON from stdin exceeds {} MiB limit", MAX_STDIN_CONFIG_BYTES / (1024 * 1024)));
                }
                if !raw.trim().is_empty() {
                    let v: Value = serde_json::from_str(&strip_jsonc(&raw)).map_err(|e| format!("invalid configure JSON: {e}"))?;
                    conn_id = v.str_any(&["id"]).map(ToString::to_string);
                    conn_name = v.str_any(&["name"]).map(ToString::to_string);
                    endpoint = v.str_any(&["endpoint", "base_url"]).map(ToString::to_string);
                    protocol = v.str_any(&["protocol"]).map(ToString::to_string);
                    provider = v.str_any(&["provider"]).map(ToString::to_string);
                    model_id = v.str_any(&["model", "model_id"]).map(ToString::to_string);
                    model_name = v.str_any(&["model_name"]).map(ToString::to_string);
                    api_key = v.str_any(&["api_key", "apiKey"]).map(ToString::to_string);
                    api_key_env = v.str_any(&["api_key_env"]).map(ToString::to_string);
                    credential_ref = v.str_any(&["credential_ref", "credentialRef"]).map(ToString::to_string);
                    if v.bool_any(&["default"]) == Some(true) { set_default = true; }
                }
            }
            let cid = conn_id.ok_or("usage: nola model configure --id <conn_id> [--endpoint <url>] [--model <id>] [--protocol <proto>] [--name <name>] [--api-key-env <VAR>] [--credential-ref <key>] [--default]")?;
            let mut edit = crate::model_control::edit::ModelConfigEdit::load(store, &cid).map_err(|(_, msg)| msg)?;
            let cfg = &mut edit.cfg;
            api_key = api_key.filter(|s| !s.trim().is_empty());
            api_key_env = api_key_env.filter(|s| !s.trim().is_empty());
            credential_ref = credential_ref.filter(|s| !s.trim().is_empty());
            let changes_key = api_key.is_some() || api_key_env.is_some() || credential_ref.is_some();
            let replace_binding = api_key.is_none() && (api_key_env.is_some() || credential_ref.is_some());
            let conn = cfg.edit_connection(&cid, endpoint, protocol, model_id.as_deref(), api_key, replace_binding)
                .map_err(|code| match code {
                    "missing_endpoint" => locale.pick([
                        "Use --endpoint to specify the address of the new connection.",
                        "请使用 --endpoint 指定新连接的地址。", "請使用 --endpoint 指定新連線的位址。",
                        "--endpoint で新しい接続先を指定してください。", "--endpoint로 새 연결의 주소를 지정하세요.",
                        "Gib die Adresse der neuen Verbindung mit --endpoint an.",
                        "Indica la dirección de la nueva conexión con --endpoint.",
                        "Précisez l’adresse de la nouvelle connexion avec --endpoint.",
                        "Укажите адрес нового подключения с помощью --endpoint.", "Use --endpoint para especificar o endereço da nova conexão.", "استخدم --endpoint لتحديد عنوان الاتصال الجديد.", "Usa --endpoint per specificare l'indirizzo della nuova connessione.", "नए कनेक्शन का पता निर्दिष्ट करने के लिए --endpoint का उपयोग करें।", "Gunakan --endpoint untuk menentukan alamat koneksi baru.",
                    ]),
                    "invalid_credential_binding" => locale.pick([
                        "This address has bound credentials or custom headers. Create a separate connection with a new --id, or provide a new --api-key-env or --credential-ref if no custom headers are used.",
                        "当前地址已绑定凭据或自定义请求头。请用新的 --id 创建连接。未使用自定义请求头时，也可以指定新的 --api-key-env 或 --credential-ref。",
                        "目前位址已綁定憑證或自訂標頭。請用新的 --id 建立連線。若未使用自訂標頭，也可指定新的 --api-key-env 或 --credential-ref。",
                        "このアドレスには認証情報またはカスタムヘッダーが設定されています。新しい --id で接続を作成してください。カスタムヘッダーがなければ、新しい --api-key-env または --credential-ref も指定できます。",
                        "이 주소에는 자격 증명 또는 사용자 지정 헤더가 연결되어 있습니다. 새 --id로 연결을 만드세요. 사용자 지정 헤더가 없으면 새 --api-key-env 또는 --credential-ref를 지정할 수도 있습니다.",
                        "Für diese Adresse sind Zugangsdaten oder eigene Header hinterlegt. Erstelle eine Verbindung mit einer neuen --id. Ohne eigene Header kannst du auch --api-key-env oder --credential-ref neu angeben.",
                        "La dirección tiene credenciales o cabeceras personalizadas. Crea una conexión con un nuevo --id. Si no usas cabeceras personalizadas, también puedes indicar un nuevo --api-key-env o --credential-ref.",
                        "Des identifiants ou des en-têtes personnalisés sont liés à cette adresse. Créez une connexion avec un nouvel --id. Sans en-têtes personnalisés, vous pouvez aussi modifier --api-key-env ou --credential-ref.",
                        "К адресу привязаны учётные данные или свои заголовки. Создайте подключение с новым --id. Если своих заголовков нет, можно указать новый --api-key-env или --credential-ref.", "Este endereço possui credenciais vinculadas ou cabeçalhos personalizados. Crie uma conexão separada com um novo --id ou forneça um novo --api-key-env ou --credential-ref se nenhum cabeçalho personalizado for usado.", "يحتوي هذا العنوان على بيانات اعتماد مرتبطة أو ترويسات مخصصة. أنشئ اتصالاً منفصلاً بمعرّف --id جديد، أو وفّر --api-key-env أو --credential-ref جديدًا إذا لم تُستخدم ترويسات مخصصة.", "Questo indirizzo ha credenziali associate o intestazioni personalizzate. Crea una connessione separata con un nuovo --id, oppure fornisci un nuovo --api-key-env o --credential-ref se non vengono usate intestazioni personalizzate.", "इस पते से क्रेडेंशियल या कस्टम हेडर जुड़े हैं। नए --id के साथ एक अलग कनेक्शन बनाएं, या यदि कोई कस्टम हेडर उपयोग नहीं हो रहे हैं तो नया --api-key-env या --credential-ref दें।", "Alamat ini memiliki kredensial terikat atau header kustom. Buat koneksi terpisah dengan --id baru, atau berikan --api-key-env atau --credential-ref baru jika tidak ada header kustom yang digunakan.",
                    ]),
                    other => other,
                })?;
            if provider.is_some() { conn.provider = provider; }
            if api_key_env.is_some() { conn.api_key_env = api_key_env; }
            if conn_name.is_some() || credential_ref.is_some() || model_name.is_some() {
                let ex = cfg.connection_extras.entry(cid.clone()).or_default();
                if let Some(name) = conn_name { ex.name = Some(name); }
                if let Some(cref) = credential_ref { ex.credential_ref = Some(cref); }
                if let (Some(ref mid), Some(mname)) = (&model_id, model_name) { ex.model_names.insert(mid.clone(), mname); }
            }
            if set_default || cfg.llm.default_model.is_none() {
                if let Some(mid) = model_id.or_else(|| cfg.llm.connections.iter().find(|c| c.id == cid).and_then(|c| c.models.first().map(|m| m.id.clone()))) {
                    cfg.llm.default_model = Some(DefaultModelSelection { connection: cid.clone(), model: mid });
                }
            }
            edit.commit(store, changes_key, Some("manual")).map_err(|(_, msg)| msg)?;
            output::print_value(&json!({ "ok": true, "configured": cid, "llm": redacted_llm_json(&load_active_config(store)) }));
            Ok(0)
        }
        Some("import") => {
            let (mut path_arg, mut source, mut dry_run, mut i) = (None, "open_code".to_string(), false, 1);
            while i < args.len() {
                match args[i].as_str() {
                    "--path" => { i += 1; path_arg = Some(args.get(i).ok_or("--path requires a file path")?.clone()); }
                    "--source" => { i += 1; source = args.get(i).ok_or("--source requires a value")?.clone(); }
                    "--dry-run" => dry_run = true,
                    other if !other.starts_with('-') && path_arg.is_none() => path_arg = Some(other.to_string()),
                    other => return Err(format!("unknown model import option '{other}'")),
                }
                i += 1;
            }
            let file_path = path_arg.ok_or("usage: nola model import <path> [--source <src>] [--dry-run]")?;
            let extracted = extract_import_candidates_from_path(&file_path, &source)?;
            if dry_run {
                let preview: Vec<Value> = extracted.iter().map(|c| json!({
                    "id": c.connection_id, "name": c.display_name, "endpoint": c.endpoint,
                    "protocol": c.protocol, "models": c.models, "has_api_key": c.secret.is_some()
                })).collect();
                output::print_value(&json!({ "ok": true, "dry_run": true, "source": source, "path": file_path, "candidates": preview }));
                return Ok(0);
            }
            let imported_ids = commit_import_candidates(store, &extracted, true)?;
            output::print_value(&json!({ "ok": true, "imported": imported_ids.len(), "connection_ids": imported_ids }));
            Ok(0)
        }
        Some("probe") => {
            let cfg = load_active_config(store);
            let conn = catalog_connection(&cfg, args.get(1).map(String::as_str))?;
            let (protocol, start) = (conn.model_protocol(), Instant::now());
            let (probe_url, req) = crate::model_control::discovery::connection_request(conn)?;
            match req.send() {
                Ok(resp) => {
                    let (status, ok) = (resp.status().as_u16(), resp.status().is_success());
                    output::print_value(&json!({
                        "ok": ok, "connection_id": conn.id, "protocol": protocol.as_str(), "endpoint": conn.endpoint,
                        "probe_url": probe_url, "status_code": status, "latency_ms": start.elapsed().as_millis() as u64
                    }));
                    Ok(if ok { 0 } else { 1 })
                }
                Err(e) => {
                    output::print_value(&json!({
                        "ok": false, "connection_id": conn.id, "protocol": protocol.as_str(), "endpoint": conn.endpoint,
                        "probe_url": probe_url, "latency_ms": start.elapsed().as_millis() as u64, "error": e.to_string()
                    }));
                    Ok(1)
                }
            }
        }
        Some("stop") => { output::print_value(&crate::model_control::local::stop_local_models_everywhere(store, args.get(1).map(String::as_str))?); Ok(0) }
        Some("local") => match args.get(1).map(String::as_str) {
            Some("stop") => { output::print_value(&crate::model_control::local::stop_local_models_everywhere(store, args.get(2).map(String::as_str))?); Ok(0) }
            other => Err(format!("unknown local model subcommand '{}' (expected stop [id|all])", other.unwrap_or(""))),
        },
        Some("acquire") => handle_model_acquire_cmd(store, &args[1..]),
        Some(other) => Err(format!("unknown model subcommand '{other}' (expected list|connections|discover|configure|import|probe|apply-config|stop|local|acquire)")),
    }
}

pub(super) fn emit_compact_json_line(value: &Value) {
    if let Ok(line) = serde_json::to_string(value) {
        println!("{line}");
        let _ = io::stdout().flush();
    }
}

pub(super) fn normalize_engine_status_event(requested_engine: &str, raw_status: &Value) -> Value {
    let mut out = json!({
        "engine": requested_engine,
        "ready": raw_status.bool_any(&["ready"]).unwrap_or(false),
        "canInstall": raw_status.bool_any(&["canInstall"]).unwrap_or(false),
        "guideUrl": raw_status.get("guideUrl").cloned().unwrap_or(Value::Null),
        "reason": raw_status.str_or(&["reason", "message"], "")
    });
    if let Some(obj) = out.as_object_mut() {
        for key in ["managed", "availableVariants", "recommendedVariant", "installedVariant", "releaseTag"] {
            if let Some(val) = raw_status.get(key) { obj.insert(key.to_string(), val.clone()); }
        }
    }
    out
}

pub(super) fn build_hub_download_url(source: &str, repo: &str, rev: &str, filename: &str) -> String {
    if let Ok(mirror) = std::env::var("NOLA_HF_MIRROR") {
        let trimmed = mirror.trim().trim_end_matches('/');
        if !trimmed.is_empty() { return format!("{trimmed}/{repo}/resolve/{rev}/{filename}"); }
    }
    if source.eq_ignore_ascii_case("modelscope") { format!("https://modelscope.cn/models/{repo}/resolve/{rev}/{filename}") }
    else if source.eq_ignore_ascii_case("hf-mirror") { format!("https://hf-mirror.com/{repo}/resolve/{rev}/{filename}") }
    else { format!("https://huggingface.co/{repo}/resolve/{rev}/{filename}") }
}

pub(super) fn normalize_acquisition_candidate(item: &Value, engine: &str, source: &str, device: &str) -> Option<Value> {
    let requires_hub_file = source.eq_ignore_ascii_case("huggingface")
        && matches!(engine.to_ascii_lowercase().as_str(), "llama.cpp" | "llama" | "lmstudio");
    let repo = item.str_non_empty(&["repository", "id"])?.to_string();
    let rev = item.str_any(&["revision"]).filter(|s| !s.trim().is_empty()).unwrap_or("main").to_string();
    let is_mlx = engine.eq_ignore_ascii_case("mlx");
    let variant = item.str_any(&["variant"]).map(str::to_owned);
    let (variant, dl_bytes) = if requires_hub_file {
        item.pointer("/plan/url")?.as_str()?;
        let bytes = item.pointer("/plan/expectedBytes")?.as_i64().filter(|v| *v > 0)?;
        (Some(variant?), bytes)
    } else {
        let variant = variant.or_else(|| (!is_mlx).then(|| format!("{}.gguf", repo.rsplit('/').next().unwrap_or(&repo))));
        (variant, item.i64_any(&["downloadBytes"]).unwrap_or(4_000_000_000))
    };
    let est_mem = item.i64_any(&["estimatedMemoryBytes"]).unwrap_or(((dl_bytes as f64) * 1.4) as i64);
    let native_known = item.bool_any(&["nativeContextKnown"]).unwrap_or_else(|| item.get("nativeContextTokens").is_some());
    let native_tokens = item.i64_any(&["nativeContextTokens"]);
    let ctx_tokens = item.i64_any(&["contextTokens"]).unwrap_or_else(|| {
        nola_modules::effective_default_local_context(native_tokens.and_then(|v| u32::try_from(v).ok())) as i64
    });
    let limit_reason = item.str_any(&["contextLimitReason"]).map(ToString::to_string).or_else(|| Some(if !native_known {
        "metadata_unknown".into()
    } else if ctx_tokens >= nola_modules::DEFAULT_LOCAL_CONTEXT_TOKENS as i64 {
        "target_met".into()
    } else { "native_limit".into() }));
    let file_name = variant.as_deref().unwrap_or(if is_mlx { "config.json" } else { "model.gguf" }).to_string();
    let download_url = item.pointer("/plan/url").and_then(Value::as_str).map(ToString::to_string)
        .unwrap_or_else(|| build_hub_download_url(source, &repo, &rev, &file_name));

    let mut plan = item.get("plan").and_then(Value::as_object).cloned().unwrap_or_default();
    plan.insert("engine".into(), json!(engine));
    plan.insert("source".into(), json!(source));
    plan.insert("repository".into(), json!(repo));
    plan.insert("revision".into(), json!(rev));
    if let Some(ref v) = variant { plan.insert("variant".into(), json!(v)); }
    plan.insert("device".into(), json!(device));
    plan.insert("url".into(), json!(download_url));
    if !is_mlx { plan.entry("files".to_string()).or_insert_with(|| json!([{ "path": file_name, "bytes": dl_bytes }])); }

    Some(json!({
        "repository": repo, "revision": rev, "downloadBytes": dl_bytes, "estimatedMemoryBytes": est_mem,
        "contextTokens": ctx_tokens, "nativeContextKnown": native_known, "nativeContextTokens": native_tokens,
        "contextLimitReason": limit_reason, "variant": variant,
        "device": item.str_any(&["device"]).unwrap_or(device), "plan": Value::Object(plan)
    }))
}

pub(super) fn default_local_acquire_engine() -> &'static str {
    if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" { "mlx" } else { "llama.cpp" }
}

pub(super) fn handle_model_acquire_cmd(store: &Store, args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("engine-status") => {
            if let Some(engine) = args.get(1).map(String::as_str).filter(|s| !s.trim().is_empty()) {
                emit_compact_json_line(&json!({ "engineStatus": normalize_engine_status_event(engine, &probe_engine_status(engine)) }));
                return Ok(0);
            }
            let default_engine = default_local_acquire_engine();
            let engines: &[&str] = if default_engine == "mlx" { &["mlx", "llama.cpp", "ollama"] } else { &["llama.cpp", "ollama", "vllm"] };
            let statuses: Vec<Value> = engines.iter().map(|e| normalize_engine_status_event(e, &probe_engine_status(e))).collect();
            let primary = statuses.first().cloned().unwrap_or_else(|| normalize_engine_status_event(default_engine, &probe_engine_status(default_engine)));
            emit_compact_json_line(&json!({ "engineStatus": primary, "engines": statuses }));
            Ok(0)
        }
        Some("setup-engine") => {
            let (mut engine, mut variant, mut install_flag, mut i) = (None, None, false, 1);
            while i < args.len() {
                match args[i].as_str() {
                    "--variant" => { i += 1; variant = Some(args.get(i).ok_or("--variant requires a runtime variant id")?.clone()); }
                    "--install" => install_flag = true,
                    other if other.starts_with("--variant=") => {
                        let val = other.trim_start_matches("--variant=");
                        if val.is_empty() { return Err("--variant requires a runtime variant id".into()); }
                        variant = Some(val.to_string());
                    }
                    other if !other.starts_with('-') && engine.is_none() => engine = Some(other),
                    other => return Err(format!("unknown setup-engine option '{other}' (usage: nola model acquire setup-engine <engine> [--variant <id>] [--install])")),
                }
                i += 1;
            }
            let engine = engine.ok_or("usage: nola model acquire setup-engine <engine> [--variant <id>] [--install]")?;
            let opt_in = install_flag || std::env::var("NOLA_ALLOW_ENGINE_AUTO_INSTALL").ok().is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let setup = run_engine_setup_with_opt_in_and_variant(engine, opt_in, variant.as_deref());
            let inner = setup.get("status").cloned().unwrap_or_else(|| probe_engine_status(engine));
            emit_compact_json_line(&json!({ "engineStatus": normalize_engine_status_event(engine, &inner), "setup": setup }));
            if let Some(err) = setup.str_non_empty(&["error"]) { return Err(err.to_string()); }
            if opt_in && !setup.bool_any(&["ready"]).unwrap_or(false) {
                return Err(setup.str_non_empty(&["message"]).unwrap_or("engine setup failed").to_string());
            }
            Ok(0)
        }
        Some("remove-engine") => {
            let engine = args.get(1).map(String::as_str).filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola model acquire remove-engine <engine>")?;
            let updated = remove_managed_engine_runtime(engine)?;
            emit_compact_json_line(&json!({
                "removed": true, "engine": updated.get("engine").cloned().unwrap_or_else(|| json!(engine)),
                "engineStatus": normalize_engine_status_event(engine, &updated)
            }));
            Ok(0)
        }
        Some("hardware") => { emit_compact_json_line(&json!({ "hardware": probe_hardware() })); Ok(0) }
        Some("recommend") => {
            let engine = args.get(1).map(String::as_str).filter(|s| !s.trim().is_empty()).unwrap_or(default_local_acquire_engine());
            let source = args.get(2).map(String::as_str).filter(|s| !s.trim().is_empty()).unwrap_or("huggingface");
            let query = if args.len() > 3 { args[3..].join(" ") } else { String::new() };
            let hw = probe_hardware();
            let device = if hw.bool_any(&["unifiedMemory"]) == Some(true) { "unified" }
                else if hw.u64_any(&["gpuMemoryBytes"]).is_some() { "gpu" } else { "cpu" };
            let (raw_candidates, rec_source) = if query.trim().is_empty() {
                let rec = recommend_local_models(&hw);
                (rec.arr_any(&["candidates"]).cloned().unwrap_or_default(), rec.str_or(&["recommendationSource"], "catalog").to_string())
            } else {
                let (found, has_live) = crate::model_control::local::search_hub_and_resolve_candidates(&query, engine, source, None)?;
                (found, if !has_live { "catalog".into() } else { source.to_string() })
            };
            let candidates: Vec<Value> = raw_candidates.iter().filter_map(|c| normalize_acquisition_candidate(c, engine, source, device)).collect();
            emit_compact_json_line(&json!({ "hardware": hw, "candidates": candidates, "recommendationSource": rec_source, "reason": Value::Null }));
            Ok(0)
        }
        Some("confirm") => {
            let usage = "usage: nola model acquire confirm <engine> <source> <planJSON>";
            let (engine, source, plan_raw) = (args.get(1).map(String::as_str).ok_or(usage)?, args.get(2).map(String::as_str).ok_or(usage)?, args.get(3).map(String::as_str).ok_or(usage)?);
            let plan_json: Value = serde_json::from_str(plan_raw).map_err(|e| format!("invalid confirm plan JSON: {e}"))?;
            let repo = plan_json.str_or(&["repository", "name"], "local-model").to_string();
            let rev = plan_json.str_any(&["revision"]).filter(|s| !s.trim().is_empty()).unwrap_or("main");
            let models_root = resolve_local_models_root();
            fs::create_dir_all(&models_root).map_err(|e| e.to_string())?;
            let safe_repo_dir: String = repo.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            let snapshot_dir = models_root.join(&safe_repo_dir);
            let native_ctx = plan_json.u64_any(&["nativeContextTokens"]).and_then(|v| u32::try_from(v).ok());
            let ctx_tokens = plan_json.i64_any(&["contextTokens", "contextWindowTokens"])
                .unwrap_or_else(|| nola_modules::effective_default_local_context(native_ctx) as i64);
            let device = plan_json.str_or(&["device"], "unified").to_string();
            let quant = plan_json.str_any(&["quantization", "variant"]).map(ToString::to_string);

            if engine.eq_ignore_ascii_case("mlx") {
                let model_id = new_id();
                let (artifacts, total_bytes) = download_mlx_repo_snapshot(source, &repo, rev, &plan_json, &snapshot_dir)?;
                write_local_snapshot_manifest(&snapshot_dir, &artifacts, total_bytes)?;
                let rec = LocalModelRecord {
                    id: model_id.clone(), name: repo.clone(), engine: "mlx".into(),
                    path: Some(snapshot_dir.display().to_string()), size_bytes: total_bytes,
                    quantization: quant.clone(), installed: true, updated_at_ms: now_ms(),
                };
                let _ = store.put_module_record(KIND_LOCAL_MODEL, &rec.id, &rec);
                upsert_mac_local_model_catalog_entry(&models_root, &MacLocalCatalogRecordInput {
                    id: &model_id, name: &repo, repository: &repo, runtime: "mlx", format: "mlx",
                    quantization: quant.as_deref(), context_window_tokens: ctx_tokens, recommended_device: &device,
                    snapshot_path: &snapshot_dir, artifact_path: None, artifact_bytes: total_bytes as i64,
                })?;
                emit_compact_json_line(&json!({ "model": { "id": model_id }, "downloadedBytes": total_bytes, "totalBytes": total_bytes, "status": "completed" }));
                return Ok(0);
            }

            let first_file = plan_json.arr_any(&["files"]).and_then(|a| a.first());
            let variant_file = first_file.and_then(|f| f.str_any(&["path"])).or_else(|| plan_json.str_any(&["variant"])).unwrap_or("model.gguf");
            let url = plan_json.str_any(&["url"]).filter(|s| !s.trim().is_empty()).map(ToString::to_string)
                .unwrap_or_else(|| build_hub_download_url(source, &repo, rev, variant_file));
            let sha256 = plan_json.str_any(&["sha256"]).or_else(|| first_file.and_then(|f| f.str_any(&["sha256"])))
                .filter(|s| !s.trim().is_empty()).map(ToString::to_string);
            let expected_bytes = (sha256.is_some() || plan_json.get("expected_bytes").is_some()).then(|| {
                plan_json.get("expected_bytes").or_else(|| plan_json.get("expectedBytes"))
                    .or_else(|| plan_json.get("downloadBytes")).or_else(|| first_file.and_then(|f| f.get("bytes")))
                    .and_then(Value::as_u64)
            }).flatten();
            let safe_file: String = Path::new(variant_file).file_name().and_then(|s| s.to_str()).unwrap_or("model.gguf")
                .chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
            let dest_path = plan_json.str_any(&["dest_path", "destPath"]).filter(|s| !s.trim().is_empty())
                .map(PathBuf::from).unwrap_or_else(|| snapshot_dir.join(&safe_file));

            let initial = ModelDownloadManager::global().start_download(store, ModelDownloadPlan {
                id: Some(new_id()), name: repo.clone(), engine: engine.to_string(), url,
                dest_path: dest_path.display().to_string(), sha256, quantization: quant.clone(), expected_bytes,
            })?;
            let download_id = initial.download_id.clone();
            emit_compact_json_line(&json!({ "downloadedBytes": initial.downloaded_bytes, "totalBytes": initial.total_bytes, "status": initial.status }));

            let (mut last_downloaded, mut last_status) = (initial.downloaded_bytes, initial.status);
            loop {
                std::thread::sleep(Duration::from_millis(80));
                let cur = store.get_kv(&format!("local_model_download:{download_id}")).map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("missing state for download {download_id}"))?;
                let status = cur.str_or(&["status"], "downloading").to_string();
                let dl_bytes = cur.u64_any(&["downloaded_bytes", "downloadedBytes"]).unwrap_or(last_downloaded);
                let total_bytes = cur.u64_any(&["total_bytes", "totalBytes"]).or(initial.total_bytes);
                let speed_bps = cur.u64_any(&["speed_bytes_per_sec", "speedBytesPerSec"]);
                let percent = cur.f64_any(&["percent"]);

                if matches!(status.as_str(), "installed" | "completed") {
                    let model_id = cur.str_any(&["model_id", "modelId"]).map(ToString::to_string).unwrap_or_else(|| download_id.clone());
                    let actual_bytes = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(dl_bytes).max(1);
                    let eff_snapshot_dir = dest_path.parent().map(Path::to_path_buf).unwrap_or_else(|| snapshot_dir.clone());
                    let rel_name = dest_path.file_name().and_then(|s| s.to_str()).unwrap_or(&safe_file).to_string();
                    write_local_snapshot_manifest(&eff_snapshot_dir, &[(rel_name, actual_bytes)], actual_bytes)?;
                    let is_mlx = engine.eq_ignore_ascii_case("mlx");
                    upsert_mac_local_model_catalog_entry(&models_root, &MacLocalCatalogRecordInput {
                        id: &model_id, name: &repo, repository: &repo,
                        runtime: if is_mlx { "mlx" } else { "llama.cpp" }, format: if is_mlx { "mlx" } else { "gguf" },
                        quantization: quant.as_deref(), context_window_tokens: ctx_tokens, recommended_device: &device,
                        snapshot_path: &eff_snapshot_dir, artifact_path: Some(&dest_path), artifact_bytes: actual_bytes as i64,
                    })?;
                    emit_compact_json_line(&json!({ "model": { "id": model_id }, "downloadedBytes": dl_bytes, "totalBytes": total_bytes.or(Some(dl_bytes)), "percent": 100.0, "status": "completed" }));
                    return Ok(0);
                }
                if status == "failed" || status == "cancelled" {
                    return Err(cur.str_or(&["error"], "model download failed").to_string());
                }
                if dl_bytes != last_downloaded || status != last_status {
                    emit_compact_json_line(&json!({
                        "downloadedBytes": dl_bytes,
                        "totalBytes": total_bytes,
                        "speedBytesPerSec": speed_bps,
                        "percent": percent,
                        "status": status
                    }));
                    last_downloaded = dl_bytes;
                    last_status = status;
                }
            }
        }
        Some("remove") => {
            let id = args.get(1).map(String::as_str).filter(|s| !s.trim().is_empty()).ok_or("usage: nola model acquire remove <id>")?;
            let models_root = resolve_local_models_root();
            let records: Vec<LocalModelRecord> = store.list_module_records(KIND_LOCAL_MODEL).unwrap_or_default();
            if let Some(rec) = records.into_iter().find(|r| r.id == id || r.name == id) {
                if let Some(ref p_str) = rec.path { remove_non_symlink_path(Path::new(p_str)); }
                let _ = store.delete_module_record(KIND_LOCAL_MODEL, &rec.id);
                let _ = remove_mac_local_model_catalog_entry(&models_root, &rec.id, Some(&rec.name));
            } else {
                let _ = remove_mac_local_model_catalog_entry(&models_root, id, None);
                if !id.contains("..") && !id.contains('/') && !id.contains('\\') { remove_non_symlink_path(&models_root.join(id)); }
            }
            emit_compact_json_line(&json!({ "removed": true, "id": id }));
            Ok(0)
        }
        _ => {
            let (mut requested_model, mut requested_engine, mut i) = (None, None, 0);
            while i < args.len() {
                match args[i].as_str() {
                    "--model" | "-m" => { i += 1; requested_model = args.get(i).cloned(); }
                    "--engine" => { i += 1; requested_engine = args.get(i).cloned(); }
                    other if !other.starts_with('-') && requested_model.is_none() => requested_model = Some(other.to_string()),
                    _ => {}
                }
                i += 1;
            }
            let hardware = probe_hardware();
            let engine_names: Vec<&str> = requested_engine.as_deref().map_or_else(|| vec!["ollama", "llama.cpp", "mlx"], |e| vec![e]);
            let engines: Vec<Value> = engine_names.iter().map(|e| probe_engine_status(e)).collect();
            let any_installed = engines.iter().any(|e| e.bool_any(&["ready"]) == Some(true));
            output::print_value(&json!({
                "ok": true, "status": if any_installed { "ready" } else { "catalog_only" },
                "requested_model": requested_model, "requested_engine": requested_engine,
                "hardware": hardware, "recommendations": recommend_local_models(&hardware), "engines": engines
            }));
            Ok(0)
        }
    }
}

pub(super) fn resolve_local_models_root() -> PathBuf {
    nola_modules::local_models_plugins::acquisition_models_root(&default_home_dir())
}

pub(super) struct MacLocalCatalogRecordInput<'a> {
    pub(super) id: &'a str,
    pub(super) name: &'a str,
    pub(super) repository: &'a str,
    pub(super) runtime: &'a str,
    pub(super) format: &'a str,
    pub(super) quantization: Option<&'a str>,
    pub(super) context_window_tokens: i64,
    pub(super) recommended_device: &'a str,
    pub(super) snapshot_path: &'a Path,
    pub(super) artifact_path: Option<&'a Path>,
    pub(super) artifact_bytes: i64,
}

pub(super) fn write_local_snapshot_manifest(snapshot_dir: &Path, artifacts: &[(String, u64)], total_bytes: u64) -> Result<(), String> {
    fs::create_dir_all(snapshot_dir).map_err(|e| e.to_string())?;
    let items: Vec<Value> = artifacts.iter().map(|(p, b)| json!({ "path": p, "bytes": *b as i64 })).collect();
    let raw = serde_json::to_string_pretty(&json!({ "schemaVersion": 1, "totalBytes": total_bytes as i64, "artifacts": items }))
        .map_err(|e| e.to_string())?;
    fs::write(snapshot_dir.join("snapshot.json"), raw).map_err(|e| format!("failed writing snapshot.json: {e}"))
}

pub(super) fn upsert_mac_local_model_catalog_entry(models_root: &Path, entry: &MacLocalCatalogRecordInput<'_>) -> Result<(), String> {
    fs::create_dir_all(models_root).map_err(|e| e.to_string())?;
    let catalog_path = models_root.join("catalog.json");
    let mut models: Vec<Value> = fs::read_to_string(&catalog_path).ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.arr_any(&["models"]).cloned()).unwrap_or_default();
    let peak_mem = (entry.artifact_bytes as f64 * 1.4) as i64;
    let rec_mem = (entry.artifact_bytes.saturating_mul(2)).max(peak_mem);
    let snap_str = entry.snapshot_path.display().to_string();
    models.retain(|m| m.str_any(&["id"]) != Some(entry.id) && m.str_any(&["snapshotPath"]) != Some(snap_str.as_str()));
    models.push(json!({
        "id": entry.id, "name": entry.name, "repository": entry.repository,
        "runtime": entry.runtime, "format": entry.format, "quantization": entry.quantization,
        "contextWindowTokens": entry.context_window_tokens, "recommendedContextTokens": entry.context_window_tokens,
        "recommendedDevice": entry.recommended_device, "snapshotPath": snap_str,
        "artifactPath": entry.artifact_path.map(|p| p.display().to_string()),
        "artifactBytes": entry.artifact_bytes, "estimatedPeakMemoryBytes": peak_mem,
        "recommendedMemoryBytes": rec_mem, "state": "configured", "enabled": true
    }));
    let raw = serde_json::to_string_pretty(&json!({ "schemaVersion": 2, "models": models })).map_err(|e| e.to_string())?;
    fs::write(&catalog_path, raw).map_err(|e| format!("failed writing catalog.json: {e}"))
}

pub(super) fn remove_mac_local_model_catalog_entry(models_root: &Path, id: &str, name: Option<&str>) -> Result<(), String> {
    let catalog_path = models_root.join("catalog.json");
    let Ok(raw) = fs::read_to_string(&catalog_path) else { return Ok(()) };
    let Ok(mut doc) = serde_json::from_str::<Value>(&raw) else { return Ok(()) };
    if let Some(arr) = doc.get_mut("models").and_then(Value::as_array_mut) {
        arr.retain(|m| {
            let (mid, mname, mrepo) = (m.str_or(&["id"], ""), m.str_or(&["name"], ""), m.str_or(&["repository"], ""));
            mid != id && mname != id && mrepo != id && name.is_none_or(|n| mname != n && mrepo != n)
        });
    }
    let updated = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    fs::write(&catalog_path, updated).map_err(|e| format!("failed updating catalog.json: {e}"))
}

pub(super) fn is_mlx_snapshot_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    matches!(lower.as_str(),
        "config.json" | "tokenizer.json" | "tokenizer_config.json" | "special_tokens_map.json"
        | "generation_config.json" | "chat_template.jinja" | "vocab.json" | "merges.txt" | "model.safetensors.index.json"
    ) || lower.ends_with(".safetensors") || lower.ends_with(".model")
}

pub(super) fn download_mlx_repo_snapshot(
    source: &str, repo: &str, rev: &str, plan_json: &Value, snapshot_dir: &Path,
) -> Result<(Vec<(String, u64)>, u64), String> {
    use std::collections::VecDeque;
    use std::io::{Seek, SeekFrom};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    const MLX_FILE_CONCURRENCY: usize = 4;
    const MLX_RANGE_CHUNKS: usize = 4;
    const MLX_RANGE_MIN_BYTES: u64 = 8 * 1024 * 1024;

    fs::create_dir_all(snapshot_dir).map_err(|e| e.to_string())?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| e.to_string())?;
    let mut files_to_fetch: Vec<(String, String, Option<u64>)> = Vec::new();
    if let Some(arr) = plan_json.arr_any(&["files"]) {
        for f in arr {
            if let Some(rel) = f.str_any(&["path"]).filter(|r| !r.to_ascii_lowercase().ends_with(".gguf")) {
                let url = f.str_any(&["url"]).map(ToString::to_string).unwrap_or_else(|| build_hub_download_url(source, repo, rev, rel));
                files_to_fetch.push((rel.to_string(), url, f.u64_any(&["bytes"])));
            }
        }
    }
    if files_to_fetch.is_empty() {
        let api_base = if source.eq_ignore_ascii_case("modelscope") { "https://hf-mirror.com" } else { "https://huggingface.co" };
        let tree_url = format!("{api_base}/api/models/{repo}/tree/{rev}");
        let resp = client.get(&tree_url).send().map_err(|e| format!("failed fetching MLX file tree from {tree_url}: {e}"))?;
        if !resp.status().is_success() { return Err(format!("failed fetching MLX file tree from {tree_url}: HTTP {}", resp.status())); }
        let entries: Value = resp.json().map_err(|e| format!("invalid MLX file tree JSON: {e}"))?;
        for entry in entries.as_array().into_iter().flatten() {
            if entry.str_or(&["type"], "") != "file" { continue; }
            let Some(rel) = entry.str_any(&["path"]) else { continue };
            if validate_mlx_relative_path(rel).is_err() || !is_mlx_snapshot_file(rel) { continue; }
            let sz = entry.get("size").or_else(|| entry.pointer("/lfs/size")).and_then(Value::as_u64);
            files_to_fetch.push((rel.to_string(), build_hub_download_url(source, repo, rev, rel), sz));
        }
    }
    if files_to_fetch.is_empty() { return Err(format!("no MLX snapshot files found for repository '{repo}' (revision '{rev}')")); }
    for (rel, _, sz) in &files_to_fetch {
        if let Some(expected_sz) = *sz {
            if expected_sz > MAX_MLX_SNAPSHOT_FILE_BYTES {
                return Err(format!("MLX file '{rel}' size ({expected_sz} bytes) exceeds maximum allowed ({MAX_MLX_SNAPSHOT_FILE_BYTES} bytes)"));
            }
        }
    }

    let expected_total = Arc::new(AtomicU64::new(files_to_fetch.iter().filter_map(|(_, _, sz)| *sz).sum()));
    let downloaded_total = Arc::new(AtomicU64::new(0));
    let started_at = Instant::now();
    let emit_gate = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));
    let emit_progress = |force: bool| {
        let mut last = match emit_gate.lock() { Ok(g) => g, Err(p) => p.into_inner() };
        if !force && last.elapsed() < Duration::from_millis(120) { return; }
        *last = Instant::now();
        let done = downloaded_total.load(Ordering::Relaxed);
        let exp = expected_total.load(Ordering::Relaxed);
        let total_opt = if exp > 0 { Some(exp.max(done)) } else if done > 0 { Some(done) } else { None };
        let elapsed = started_at.elapsed().as_secs_f64();
        let speed = (elapsed > 0.05 && done > 0).then(|| (done as f64 / elapsed) as u64);
        let pct = total_opt.filter(|&t| t > 0).map(|t| ((done as f64 / t as f64) * 100.0).min(100.0));
        emit_compact_json_line(&json!({
            "downloadedBytes": done,
            "totalBytes": total_opt,
            "speedBytesPerSec": speed,
            "percent": pct,
            "status": "downloading"
        }));
    };
    emit_progress(true);

    // Download larger files first so small config files don't block the tail while big safetensors run.
    files_to_fetch.sort_by(|a, b| b.2.unwrap_or(0).cmp(&a.2.unwrap_or(0)));
    let queue = Arc::new(Mutex::new(VecDeque::from(files_to_fetch)));
    let artifacts = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let first_err = Arc::new(Mutex::new(None::<String>));
    let aborted = Arc::new(AtomicBool::new(false));
    let worker_count = MLX_FILE_CONCURRENCY.min(queue.lock().map(|q| q.len()).unwrap_or(1)).max(1);

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let client = client.clone();
            let queue = Arc::clone(&queue);
            let artifacts = Arc::clone(&artifacts);
            let first_err = Arc::clone(&first_err);
            let aborted = Arc::clone(&aborted);
            let expected_total = Arc::clone(&expected_total);
            let downloaded_total = Arc::clone(&downloaded_total);
            let emit_progress = &emit_progress;
            scope.spawn(move || {
                while !aborted.load(Ordering::Relaxed) {
                    let next = match queue.lock() { Ok(mut q) => q.pop_front(), Err(_) => None };
                    let Some((rel, url, sz)) = next else { break };
                    let res: Result<u64, String> = (|| {
                        let clean_rel = validate_mlx_relative_path(&rel)?;
                        reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)?;
                        let target = snapshot_dir.join(&clean_rel);
                        if let Some(parent) = target.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
                        reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)?;

                        // For large single files (>= 8 MiB), probe HEAD for Range support and split across 4 parallel streams.
                        let range_total: Option<u64> = if sz.map(|s| s >= MLX_RANGE_MIN_BYTES).unwrap_or(true) {
                            client.head(&url).send().ok().and_then(|head| {
                                if !head.status().is_success() { return None; }
                                let accepts = head.headers().get(reqwest::header::ACCEPT_RANGES)
                                    .and_then(|v| v.to_str().ok())
                                    .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
                                let len = head.headers().get(reqwest::header::CONTENT_LENGTH)
                                    .and_then(|v| v.to_str().ok())
                                    .and_then(|s| s.trim().parse::<u64>().ok())
                                    .filter(|&n| n > 0)
                                    .or(sz)?;
                                (accepts && len >= MLX_RANGE_MIN_BYTES && len <= MAX_MLX_SNAPSHOT_FILE_BYTES).then_some(len)
                            })
                        } else {
                            None
                        };

                        if let Some(total_len) = range_total {
                            if sz.is_none() { expected_total.fetch_add(total_len, Ordering::Relaxed); }
                            let parent_dir = target.parent().unwrap_or(snapshot_dir);
                            let file_name = target.file_name().and_then(|n| n.to_str()).unwrap_or("artifact");
                            let part_path = parent_dir.join(format!(".{file_name}.{}.part", new_id()));
                            {
                                let f = fs::OpenOptions::new().write(true).create_new(true).open(&part_path)
                                    .map_err(|e| format!("failed creating {}: {e}", part_path.display()))?;
                                f.set_len(total_len).map_err(|e| format!("failed preallocating {}: {e}", part_path.display()))?;
                            }
                            let chunk_size = total_len.div_ceil(MLX_RANGE_CHUNKS as u64);
                            let chunk_err = Arc::new(Mutex::new(None::<String>));
                            let chunk_abort = Arc::new(AtomicBool::new(false));
                            std::thread::scope(|chunk_scope| {
                                for idx in 0..MLX_RANGE_CHUNKS {
                                    let start = idx as u64 * chunk_size;
                                    if start >= total_len { break; }
                                    let end = ((idx as u64 + 1) * chunk_size - 1).min(total_len - 1);
                                    let (client, url, rel, part_path) = (client.clone(), url.clone(), rel.clone(), part_path.clone());
                                    let (chunk_err, chunk_abort, aborted, downloaded_total) = (
                                        Arc::clone(&chunk_err), Arc::clone(&chunk_abort), Arc::clone(&aborted), Arc::clone(&downloaded_total),
                                    );
                                    chunk_scope.spawn(move || {
                                        let r: Result<(), String> = (|| {
                                            let mut resp = client.get(&url)
                                                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                                                .send()
                                                .map_err(|e| format!("failed downloading MLX chunk {rel}: {e}"))?;
                                            if resp.status().as_u16() != 206 {
                                                return Err(format!("MLX chunk {rel} returned HTTP {} (expected 206)", resp.status()));
                                            }
                                            let mut f = fs::OpenOptions::new().write(true).open(&part_path)
                                                .map_err(|e| format!("failed opening MLX part {}: {e}", part_path.display()))?;
                                            f.seek(SeekFrom::Start(start)).map_err(|e| format!("seek failed for {rel}: {e}"))?;
                                            let mut buf = [0u8; 64 * 1024];
                                            let mut written = 0u64;
                                            let expected = end - start + 1;
                                            loop {
                                                if chunk_abort.load(Ordering::Relaxed) || aborted.load(Ordering::Relaxed) {
                                                    return Err("download aborted".into());
                                                }
                                                let n = resp.read(&mut buf).map_err(|e| format!("failed reading MLX chunk {rel}: {e}"))?;
                                                if n == 0 { break; }
                                                f.write_all(&buf[..n]).map_err(|e| format!("failed writing MLX chunk {rel}: {e}"))?;
                                                written = written.saturating_add(n as u64);
                                                downloaded_total.fetch_add(n as u64, Ordering::Relaxed);
                                                emit_progress(false);
                                            }
                                            f.flush().map_err(|e| format!("failed flushing MLX chunk {rel}: {e}"))?;
                                            if written != expected {
                                                return Err(format!("MLX chunk {rel} truncated ({written}/{expected} bytes)"));
                                            }
                                            Ok(())
                                        })();
                                        if let Err(e) = r {
                                            chunk_abort.store(true, Ordering::Relaxed);
                                            if let Ok(mut g) = chunk_err.lock() { if g.is_none() { *g = Some(e); } }
                                        }
                                    });
                                }
                            });
                            if let Some(err) = chunk_err.lock().ok().and_then(|mut g| g.take()) {
                                let _ = fs::remove_file(&part_path);
                                return Err(err);
                            }
                            if let Err(err) = reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel) {
                                let _ = fs::remove_file(&part_path);
                                return Err(err);
                            }
                            if let Err(err) = fs::rename(&part_path, &target) {
                                let _ = fs::remove_file(&part_path);
                                return Err(format!("failed finalizing MLX file {}: {err}", target.display()));
                            }
                            return Ok(total_len);
                        }

                        let resp = client.get(&url).send().map_err(|e| format!("failed downloading MLX file {rel}: {e}"))?;
                        if !resp.status().is_success() { return Err(format!("failed downloading MLX file {rel}: HTTP {}", resp.status())); }
                        if sz.is_none() {
                            if let Some(cl) = resp.content_length() { expected_total.fetch_add(cl, Ordering::Relaxed); }
                        }
                        write_staged_mlx_file_with_progress(snapshot_dir, &rel, resp, MAX_MLX_SNAPSHOT_FILE_BYTES, |delta| {
                            downloaded_total.fetch_add(delta, Ordering::Relaxed);
                            emit_progress(false);
                        })
                    })();
                    match res {
                        Ok(file_bytes) => {
                            if let Ok(mut a) = artifacts.lock() { a.push((rel, file_bytes)); }
                            emit_progress(true);
                        }
                        Err(e) => {
                            aborted.store(true, Ordering::Relaxed);
                            if let Ok(mut g) = first_err.lock() { if g.is_none() { *g = Some(e); } }
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.lock().ok().and_then(|mut g| g.take()) { return Err(err); }
    let final_artifacts = artifacts.lock().map(|g| g.clone()).unwrap_or_default();
    let total_done = downloaded_total.load(Ordering::Relaxed);
    emit_progress(true);
    Ok((final_artifacts, total_done))
}

pub(super) fn validate_mlx_relative_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.contains(['\0', '\\', ':']) { return Err(format!("invalid MLX relative path '{rel}'")); }
    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            std::path::Component::Normal(seg) if !seg.is_empty() => clean.push(seg),
            _ => return Err(format!("invalid MLX relative path component in '{rel}'")),
        }
    }
    if clean.as_os_str().is_empty() { return Err("empty MLX relative path".into()); }
    Ok(clean)
}

fn reject_mlx_symlink_ancestors(root: &Path, clean_rel: &Path) -> Result<(), String> {
    let check = |p: &Path| {
        if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("refusing to write MLX file through symlink '{}'", p.display()));
        }
        Ok(())
    };
    check(root)?;
    let mut cur = root.to_path_buf();
    for comp in clean_rel.components() { cur.push(comp.as_os_str()); check(&cur)?; }
    Ok(())
}

fn write_staged_mlx_file_with_progress<R: Read, F: FnMut(u64)>(
    snapshot_dir: &Path, rel: &str, mut reader: R, max_bytes: u64, mut on_chunk: F,
) -> Result<u64, String> {
    let clean_rel = validate_mlx_relative_path(rel)?;
    reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)?;
    let target = snapshot_dir.join(&clean_rel);
    if let Some(parent) = target.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)?;

    let parent_dir = target.parent().unwrap_or(snapshot_dir);
    let file_name = target.file_name().and_then(|n| n.to_str()).unwrap_or("artifact");
    let part_path = parent_dir.join(format!(".{file_name}.{}.part", new_id()));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&part_path)
        .map_err(|e| format!("failed creating {}: {e}", part_path.display()))?;

    let (mut buf, mut file_bytes) = ([0u8; 64 * 1024], 0u64);
    let write_res: Result<(), String> = (|| {
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("failed reading MLX file {rel}: {e}"))?;
            if n == 0 { break; }
            let next_bytes = file_bytes.saturating_add(n as u64);
            if next_bytes > max_bytes { return Err(format!("MLX file '{rel}' exceeded maximum allowed size of {max_bytes} bytes")); }
            file.write_all(&buf[..n]).map_err(|e| format!("failed writing MLX file {rel}: {e}"))?;
            file_bytes = next_bytes;
            on_chunk(n as u64);
        }
        file.flush().map_err(|e| format!("failed flushing MLX file {rel}: {e}"))
    })();
    drop(file);
    if let Err(err) = write_res.and_then(|_| reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&part_path, &target) {
        let _ = fs::remove_file(&part_path);
        return Err(format!("failed finalizing MLX file {}: {err}", target.display()));
    }
    Ok(file_bytes)
}

fn catalog_connection<'a>(cfg: &'a AppliedConfig, target: Option<&str>) -> Result<&'a ConnectionConfig, String> {
    let find = |id: &str| cfg.llm.connections.iter().find(|c| c.id == id);
    if let Some(id) = target { return find(id).ok_or_else(|| format!("connection '{id}' not found")); }
    cfg.llm.default_model.as_ref().and_then(|d| find(&d.connection))
        .or_else(|| cfg.llm.connections.first()).ok_or_else(|| "no model connections configured".into())
}

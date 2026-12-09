// SPDX-License-Identifier: Apache-2.0
//! Model management, local model acquisition, catalog, and connection probe CLI handlers.

use crate::json_args::JsonValueExt;
use super::*;

pub(super) fn handle_model_cmd(store: &Store, workspace: &Path, args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("apply-config") => {
            let path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| resolve_default_config_path(workspace));
            let cfg = apply_config_file(store, &path)?;
            let route = resolve_model_route(&cfg)?;
            println!(
                "{}",
                json!({
                    "applied": true,
                    "path": path.display().to_string(),
                    "connection": route.connection_id,
                    "model": route.model,
                    "protocol": route.protocol.as_str(),
                    "endpoint": route.endpoint
                })
            );
            Ok(0)
        }
        Some("list") | None => {
            let cfg = load_active_config(store);
            println!(
                "{}",
                serde_json::to_string_pretty(&redacted_llm_json(&cfg))
                    .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        Some("connections") => {
            let cfg = load_active_config(store);
            let llm = redacted_llm_json(&cfg);
            let conns = llm.get("connections").cloned().unwrap_or_else(|| json!([]));
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"connections": conns}))
                    .unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
        Some("antigravity") => {
            let sub = args.get(1).map(String::as_str).unwrap_or("status");
            match sub {
                "status" | "models" => {
                    let probe = nola_llm::discover_agy_models(None);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&probe).unwrap_or_else(|_| "{}".into())
                    );
                    Ok(if probe.error.is_none() { 0 } else { 1 })
                }
                "connect" => {
                    let set_default = args.iter().any(|a| a == "--default");
                    let probe = nola_llm::discover_agy_models(None);
                    if let Some(err) = &probe.error {
                        return Err(err.clone());
                    }
                    let mut cfg = load_active_config(store);
                    let default_model = probe
                        .current_model
                        .clone()
                        .or_else(|| probe.models.first().map(|m| m.model_id.clone()))
                        .unwrap_or_else(|| nola_llm::DEFAULT_AGY_MODEL.to_string());
                    let model_entries: Vec<crate::config::ModelEntry> = probe
                        .models
                        .iter()
                        .map(|m| crate::config::ModelEntry {
                            id: m.model_id.clone(),
                            context_window: Some(1_048_576),
                            max_output_tokens: Some(65_536),
                            capabilities: Some(nola_types::ModelCapabilities {
                                tool_calls: true,
                                image_input: true,
                                native_pdf_input: false,
                                reasoning: true,
                                sampling_parameters: false,
                                stream_reasoning: true,
                                supported_reasoning_levels: vec![
                                    "low".into(),
                                    "medium".into(),
                                    "high".into(),
                                ],
                                ..Default::default()
                            }),
                            ..Default::default()
                        })
                        .collect();
                    let conn_id = "antigravity".to_string();
                    let new_conn = crate::config::ConnectionConfig {
                        id: conn_id.clone(),
                        endpoint: nola_llm::DEFAULT_AGY_ENDPOINT.to_string(),
                        protocol: Some("antigravity_acp".to_string()),
                        provider: Some("antigravity".to_string()),
                        api_key: None,
                        api_key_env: None,
                        models: model_entries,
                    };
                    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                        *existing = new_conn;
                    } else {
                        cfg.llm.connections.push(new_conn);
                    }
                    if set_default || cfg.llm.default_model.is_none() {
                        cfg.llm.default_model = Some(crate::config::DefaultModelSelection {
                            connection: conn_id.clone(),
                            model: default_model.clone(),
                        });
                    }
                    crate::config::save_applied_config(store, &cfg)?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "connected": true,
                            "connection_id": conn_id,
                            "protocol": "antigravity_acp",
                            "binary_path": probe.binary_path,
                            "server_version": probe.server_version,
                            "default_model": default_model,
                            "set_default": set_default,
                            "models_count": probe.models.len(),
                        }))
                        .unwrap_or_else(|_| "{}".into())
                    );
                    Ok(0)
                }
                other => Err(format!(
                    "unknown `nola model antigravity` subcommand '{other}' (expected: status | connect [--default])"
                )),
            }
        }
        Some("discover") => {
            let cfg = load_active_config(store);
            let mut target_id: Option<&str> = None;
            let mut save_discovered = false;
            for a in &args[1..] {
                if a == "--save" || a == "--apply" {
                    save_discovered = true;
                } else if !a.starts_with('-') && target_id.is_none() {
                    target_id = Some(a.as_str());
                }
            }
            let conn = match target_id {
                Some(cid) => cfg
                    .llm
                    .connections
                    .iter()
                    .find(|c| c.id == cid)
                    .ok_or_else(|| format!("connection '{cid}' not found"))?,
                None => {
                    let def_id = cfg
                        .llm
                        .default_model
                        .as_ref()
                        .map(|d| d.connection.as_str());
                    def_id
                        .and_then(|cid| cfg.llm.connections.iter().find(|c| c.id == cid))
                        .or_else(|| cfg.llm.connections.first())
                        .ok_or("no model connections configured")?
                }
            };
            let mut probe_cfg = cfg.clone();
            probe_cfg.llm.default_model = Some(DefaultModelSelection {
                connection: conn.id.clone(),
                model: conn
                    .models
                    .first()
                    .map(|m| m.id.clone())
                    .unwrap_or_else(|| "probe".into()),
            });
            let (protocol, api_key) = match resolve_model_route(&probe_cfg) {
                Ok(route) => (route.protocol, route.api_key),
                Err(_) => {
                    let proto_raw = conn
                        .protocol
                        .as_deref()
                        .or(conn.provider.as_deref())
                        .unwrap_or("chat_completions");
                    (
                        ModelProtocol::parse(proto_raw).unwrap_or(ModelProtocol::OpenAiChat),
                        String::new(),
                    )
                }
            };
            let base = conn.endpoint.trim_end_matches('/');
            let discover_url = if base.ends_with("/models") {
                base.to_string()
            } else {
                format!("{base}/models")
            };
            let is_loopback = url::Url::parse(&discover_url)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| h.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase())
                })
                .is_some_and(|h| {
                    h == "localhost"
                        || h.parse::<std::net::IpAddr>()
                            .is_ok_and(|ip| ip.is_loopback())
                });
            let mut client_builder = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none());
            if is_loopback {
                client_builder = client_builder.no_proxy();
            }
            let client = client_builder.build().map_err(|e| e.to_string())?;
            let mut req = client.get(&discover_url);
            if protocol == ModelProtocol::AnthropicMessages {
                req = req.header("anthropic-version", "2023-06-01");
                if !api_key.trim().is_empty() {
                    req = req.header("x-api-key", api_key);
                }
            } else if protocol == ModelProtocol::Gemini {
                if !api_key.trim().is_empty() {
                    req = req.header("x-goog-api-key", api_key);
                }
            } else if !api_key.trim().is_empty() {
                req = req.bearer_auth(api_key);
            }
            let resp = req
                .send()
                .map_err(|e| format!("failed to discover models from {discover_url}: {e}"))?;
            let status = resp.status().as_u16();
            if !resp.status().is_success() {
                return Err(format!(
                    "model discovery at {discover_url} returned HTTP {status}"
                ));
            }
            let raw_bytes = resp
                .bytes()
                .map_err(|e| format!("failed to read model discovery body: {e}"))?;
            crate::model_catalog::ingest_provider_models_json(
                &conn.endpoint,
                protocol.as_str(),
                &raw_bytes,
            );
            let body: Value = serde_json::from_slice(&raw_bytes)
                .map_err(|e| format!("invalid model discovery JSON: {e}"))?;
            let raw_items = body.arr_any(&["data", "models"])
                .cloned()
                .unwrap_or_default();
            let mut discovered: Vec<Value> = Vec::new();
            let mut discovered_ids: Vec<String> = Vec::new();
            for item in raw_items {
                let mid = item.str_non_empty(&["id", "name"]);
                if let Some(id_str) = mid {
                    let clean_id = id_str.strip_prefix("models/").unwrap_or(id_str).to_string();
                    if !discovered_ids.contains(&clean_id) {
                        discovered_ids.push(clean_id.clone());
                        discovered.push(json!({
                            "id": clean_id,
                            "name": item.str_any(&["display_name", "displayName", "name"]).unwrap_or(&clean_id),
                            "context_window": item.u64_any(&["context_length", "context_window", "inputTokenLimit"])
                        }));
                    }
                }
            }
            crate::model_catalog::enrich_catalog_with_known_metadata(
                &mut discovered,
                &conn.endpoint,
                cfg.network_policy.as_deref() != Some("deny"),
            );
            if save_discovered && !discovered_ids.is_empty() {
                let mut updated_cfg = cfg.clone();
                if let Some(c) = updated_cfg
                    .llm
                    .connections
                    .iter_mut()
                    .find(|c| c.id == conn.id)
                {
                    for item in &discovered {
                        let Some(mid) = item.str_any(&["id"]) else {
                            continue;
                        };
                        let discovered_ctx = item.u64_any(&["context_window"])
                            .map(|n| n as usize)
                            .filter(|&n| n >= 512);
                        let discovered_out = item.u64_any(&["output_limit"])
                            .map(|n| n as usize)
                            .filter(|&n| n > 0);
                        if let Some(existing) = c.models.iter_mut().find(|m| m.id == mid) {
                            if existing.context_window.is_none() {
                                existing.context_window = discovered_ctx;
                            }
                            if existing.max_output_tokens.is_none() {
                                existing.max_output_tokens = discovered_out;
                            }
                        } else {
                            c.models.push(ModelEntry {
                                id: mid.to_string(),
                                context_window: discovered_ctx,
                                compact_threshold_tokens: None,
                                max_output_tokens: discovered_out,
                                temperature: None,
                                top_p: None,
                                top_k: None,
                                reasoning_effort: None,
                                capabilities: None,
                            });
                        }
                    }
                }
                save_applied_config(store, &updated_cfg)?;
                let _ = upsert_model_connection_module_record(
                    store,
                    &updated_cfg,
                    &conn.id,
                    "discover",
                );
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "connection_id": conn.id,
                    "endpoint": conn.endpoint,
                    "discover_url": discover_url,
                    "saved": save_discovered,
                    "count": discovered.len(),
                    "models": discovered
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("configure") => {
            let mut conn_id: Option<String> = None;
            let mut conn_name: Option<String> = None;
            let mut endpoint: Option<String> = None;
            let mut protocol: Option<String> = None;
            let mut provider: Option<String> = None;
            let mut model_id: Option<String> = None;
            let mut model_name: Option<String> = None;
            let mut api_key: Option<String> = None;
            let mut api_key_env: Option<String> = None;
            let mut credential_ref: Option<String> = None;
            let mut set_default = false;

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--id" => {
                        i += 1;
                        conn_id = Some(args.get(i).ok_or("--id requires a connection id")?.clone());
                    }
                    "--name" => {
                        i += 1;
                        conn_name = Some(args.get(i).ok_or("--name requires a value")?.clone());
                    }
                    "--endpoint" | "--url" => {
                        i += 1;
                        endpoint = Some(args.get(i).ok_or("--endpoint requires a URL")?.clone());
                    }
                    "--protocol" => {
                        i += 1;
                        protocol = Some(args.get(i).ok_or("--protocol requires a value")?.clone());
                    }
                    "--provider" => {
                        i += 1;
                        provider = Some(args.get(i).ok_or("--provider requires a value")?.clone());
                    }
                    "--model" | "-m" => {
                        i += 1;
                        model_id = Some(args.get(i).ok_or("--model requires a model id")?.clone());
                    }
                    "--model-name" => {
                        i += 1;
                        model_name =
                            Some(args.get(i).ok_or("--model-name requires a value")?.clone());
                    }
                    "--api-key" => {
                        i += 1;
                        api_key = Some(args.get(i).ok_or("--api-key requires a value")?.clone());
                    }
                    "--api-key-env" => {
                        i += 1;
                        api_key_env =
                            Some(args.get(i).ok_or("--api-key-env requires an env var")?.clone());
                    }
                    "--credential-ref" => {
                        i += 1;
                        credential_ref = Some(
                            args.get(i)
                                .ok_or("--credential-ref requires a vault key")?
                                .clone(),
                        );
                    }
                    "--default" => set_default = true,
                    other => return Err(format!("unknown model configure option '{other}'")),
                }
                i += 1;
            }

            if conn_id.is_none() && endpoint.is_none() && !io::stdin().is_terminal() {
                let mut raw = String::new();
                io::stdin()
                    .read_to_string(&mut raw)
                    .map_err(|e| format!("failed to read stdin: {e}"))?;
                if !raw.trim().is_empty() {
                    let v: Value = serde_json::from_str(&strip_jsonc(&raw))
                        .map_err(|e| format!("invalid configure JSON: {e}"))?;
                    conn_id = v.str_any(&["id"]).map(ToString::to_string);
                    conn_name = v.str_any(&["name"])
                        .map(ToString::to_string);
                    endpoint = v.str_any(&["endpoint", "base_url"])
                        .map(ToString::to_string);
                    protocol = v.str_any(&["protocol"])
                        .map(ToString::to_string);
                    provider = v.str_any(&["provider"])
                        .map(ToString::to_string);
                    model_id = v.str_any(&["model", "model_id"])
                        .map(ToString::to_string);
                    model_name = v.str_any(&["model_name"])
                        .map(ToString::to_string);
                    api_key = v.str_any(&["api_key", "apiKey"])
                        .map(ToString::to_string);
                    api_key_env = v.str_any(&["api_key_env"])
                        .map(ToString::to_string);
                    credential_ref = v.str_any(&["credential_ref", "credentialRef"])
                        .map(ToString::to_string);
                    if v.bool_any(&["default"]) == Some(true) {
                        set_default = true;
                    }
                }
            }

            let cid = conn_id.ok_or(
                "usage: nola model configure --id <conn_id> [--endpoint <url>] [--model <id>] [--protocol <proto>] [--name <name>] [--api-key-env <VAR>] [--credential-ref <key>] [--default]",
            )?;
            let mut cfg = load_active_config(store);
            if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == cid) {
                if let Some(ep) = endpoint {
                    existing.endpoint = ep;
                }
                if protocol.is_some() {
                    existing.protocol = protocol;
                }
                if provider.is_some() {
                    existing.provider = provider;
                }
                if api_key.is_some() {
                    existing.api_key = api_key;
                }
                if api_key_env.is_some() {
                    existing.api_key_env = api_key_env;
                }
                if let Some(ref mid) = model_id {
                    if !existing.models.iter().any(|m| m.id == *mid) {
                        existing.models.push(ModelEntry {
                            id: mid.clone(),
                            context_window: None,
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        });
                    }
                }
            } else {
                let ep = endpoint.ok_or("--endpoint is required when creating a new connection")?;
                let models = model_id
                    .as_ref()
                    .map(|mid| {
                        vec![ModelEntry {
                            id: mid.clone(),
                            context_window: None,
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        }]
                    })
                    .unwrap_or_default();
                cfg.llm.connections.push(ConnectionConfig {
                    id: cid.clone(),
                    endpoint: ep,
                    protocol,
                    provider,
                    api_key,
                    api_key_env,
                    models,
                });
            }
            if conn_name.is_some() || credential_ref.is_some() || model_name.is_some() {
                let ex = cfg.connection_extras.entry(cid.clone()).or_default();
                if let Some(name) = conn_name {
                    ex.name = Some(name);
                }
                if let Some(cref) = credential_ref {
                    ex.credential_ref = Some(cref);
                }
                if let (Some(ref mid), Some(mname)) = (&model_id, model_name) {
                    ex.model_names.insert(mid.clone(), mname);
                }
            }
            if set_default || cfg.llm.default_model.is_none() {
                if let Some(mid) = model_id.or_else(|| {
                    cfg.llm
                        .connections
                        .iter()
                        .find(|c| c.id == cid)
                        .and_then(|c| c.models.first().map(|m| m.id.clone()))
                }) {
                    cfg.llm.default_model = Some(DefaultModelSelection {
                        connection: cid.clone(),
                        model: mid,
                    });
                }
            }
            save_applied_config(store, &cfg)?;
            let _ = upsert_model_connection_module_record(store, &cfg, &cid, "manual");
            let reloaded = load_active_config(store);
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "configured": cid,
                    "llm": redacted_llm_json(&reloaded)
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("import") => {
            let mut path_arg: Option<String> = None;
            let mut source = "open_code".to_string();
            let mut dry_run = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--path" => {
                        i += 1;
                        path_arg = Some(args.get(i).ok_or("--path requires a file path")?.clone());
                    }
                    "--source" => {
                        i += 1;
                        source = args.get(i).ok_or("--source requires a value")?.clone();
                    }
                    "--dry-run" => dry_run = true,
                    other if !other.starts_with('-') && path_arg.is_none() => {
                        path_arg = Some(other.to_string());
                    }
                    other => return Err(format!("unknown model import option '{other}'")),
                }
                i += 1;
            }
            let file_path = path_arg.ok_or("usage: nola model import <path> [--source <src>] [--dry-run]")?;
            let extracted = extract_import_candidates_from_path(&file_path, &source)?;
            if dry_run {
                let preview: Vec<Value> = extracted
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.connection_id,
                            "name": c.display_name,
                            "endpoint": c.endpoint,
                            "protocol": c.protocol,
                            "models": c.models,
                            "has_api_key": c.secret.is_some()
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "dry_run": true,
                        "source": source,
                        "path": file_path,
                        "candidates": preview
                    }))
                    .unwrap()
                );
                return Ok(0);
            }
            let imported_ids = commit_import_candidates(store, &extracted, true)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "imported": imported_ids.len(),
                    "connection_ids": imported_ids
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("probe") => {
            let cfg = load_active_config(store);
            let target_id = args.get(1).map(String::as_str);
            let conn = match target_id {
                Some(cid) => cfg
                    .llm
                    .connections
                    .iter()
                    .find(|c| c.id == cid)
                    .ok_or_else(|| format!("connection '{cid}' not found"))?,
                None => {
                    let def_id = cfg
                        .llm
                        .default_model
                        .as_ref()
                        .map(|d| d.connection.as_str());
                    def_id
                        .and_then(|cid| cfg.llm.connections.iter().find(|c| c.id == cid))
                        .or_else(|| cfg.llm.connections.first())
                        .ok_or("no model connections configured")?
                }
            };
            let mut probe_cfg = cfg.clone();
            probe_cfg.llm.default_model = Some(DefaultModelSelection {
                connection: conn.id.clone(),
                model: conn
                    .models
                    .first()
                    .map(|m| m.id.clone())
                    .unwrap_or_else(|| "probe".into()),
            });
            let resolved = resolve_model_route(&probe_cfg);
            let (protocol, api_key) = match resolved {
                Ok(route) => (route.protocol, route.api_key),
                Err(_) => {
                    let proto_raw = conn
                        .protocol
                        .as_deref()
                        .or(conn.provider.as_deref())
                        .unwrap_or("chat_completions");
                    (
                        ModelProtocol::parse(proto_raw).unwrap_or(ModelProtocol::OpenAiChat),
                        String::new(),
                    )
                }
            };

            let base = conn.endpoint.trim_end_matches('/');
            let probe_url = if base.ends_with("/models") {
                base.to_string()
            } else {
                format!("{base}/models")
            };
            let is_loopback = url::Url::parse(&probe_url)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| h.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase())
                })
                .is_some_and(|h| {
                    h == "localhost"
                        || h.parse::<std::net::IpAddr>()
                            .is_ok_and(|ip| ip.is_loopback())
                });
            let start = Instant::now();
            let mut client_builder = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none());
            if is_loopback {
                client_builder = client_builder.no_proxy();
            }
            let client = client_builder.build().map_err(|e| e.to_string())?;
            let mut req = client.get(&probe_url);
            if protocol == ModelProtocol::AnthropicMessages {
                req = req.header("anthropic-version", "2023-06-01");
                if !api_key.trim().is_empty() {
                    req = req.header("x-api-key", api_key);
                }
            } else if protocol == ModelProtocol::Gemini {
                if !api_key.trim().is_empty() {
                    req = req.header("x-goog-api-key", api_key);
                }
            } else if !api_key.trim().is_empty() {
                req = req.bearer_auth(api_key);
            }
            match req.send() {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let ok = resp.status().is_success();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": ok,
                            "connection_id": conn.id,
                            "protocol": protocol.as_str(),
                            "endpoint": conn.endpoint,
                            "probe_url": probe_url,
                            "status_code": status,
                            "latency_ms": start.elapsed().as_millis() as u64
                        }))
                        .unwrap()
                    );
                    Ok(if ok { 0 } else { 1 })
                }
                Err(e) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": false,
                            "connection_id": conn.id,
                            "protocol": protocol.as_str(),
                            "endpoint": conn.endpoint,
                            "probe_url": probe_url,
                            "latency_ms": start.elapsed().as_millis() as u64,
                            "error": e.to_string()
                        }))
                        .unwrap()
                    );
                    Ok(1)
                }
            }
        }
        Some("acquire") => handle_model_acquire_cmd(store, &args[1..]),
        Some(other) => Err(format!(
            "unknown model subcommand '{other}' (expected list|connections|discover|configure|import|probe|apply-config|acquire)"
        )),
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
        for key in [
            "managed",
            "availableVariants",
            "recommendedVariant",
            "installedVariant",
            "releaseTag",
        ] {
            if let Some(val) = raw_status.get(key) {
                obj.insert(key.to_string(), val.clone());
            }
        }
    }
    out
}

pub(super) fn build_hub_download_url(source: &str, repo: &str, rev: &str, filename: &str) -> String {
    if let Ok(mirror) = std::env::var("NOLA_HF_MIRROR") {
        let trimmed = mirror.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return format!("{trimmed}/{repo}/resolve/{rev}/{filename}");
        }
    }
    if source.eq_ignore_ascii_case("modelscope") {
        format!("https://modelscope.cn/models/{repo}/resolve/{rev}/{filename}")
    } else {
        format!("https://huggingface.co/{repo}/resolve/{rev}/{filename}")
    }
}

pub(super) fn normalize_acquisition_candidate(
    item: &Value,
    engine: &str,
    source: &str,
    device: &str,
) -> Option<Value> {
    let requires_hub_file = source.eq_ignore_ascii_case("huggingface")
        && matches!(engine.to_ascii_lowercase().as_str(), "llama.cpp" | "llama" | "lmstudio");
    let repo = item.str_non_empty(&["repository", "id"])?
        .to_string();
    let rev = item.str_any(&["revision"])
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("main")
        .to_string();
    let is_mlx = engine.eq_ignore_ascii_case("mlx");
    let variant = item.str_any(&["variant"]).map(str::to_owned);
    let (variant, dl_bytes) = if requires_hub_file {
        item.pointer("/plan/url")?.as_str()?;
        let bytes = item.pointer("/plan/expectedBytes")?.as_i64().filter(|v| *v > 0)?;
        (Some(variant?), bytes)
    } else {
        let variant = variant.or_else(|| {
            (!is_mlx).then(|| format!("{}.gguf", repo.rsplit('/').next().unwrap_or(&repo)))
        });
        let bytes = item.i64_any(&["downloadBytes"]).unwrap_or(4_000_000_000);
        (variant, bytes)
    };
    let est_mem = item.i64_any(&["estimatedMemoryBytes"])
        .unwrap_or(((dl_bytes as f64) * 1.4) as i64);
    let ctx_tokens = item.i64_any(&["contextTokens"])
        .unwrap_or(32_768);
    let native_known = item.bool_any(&["nativeContextKnown"])
        .unwrap_or_else(|| item.get("nativeContextTokens").is_some());
    let native_tokens = item.i64_any(&["nativeContextTokens"]);
    let limit_reason = item.str_any(&["contextLimitReason"])
        .map(ToString::to_string)
        .or_else(|| {
            if !native_known {
                Some("metadata_unknown".to_string())
            } else if ctx_tokens >= 131_072 {
                Some("target_met".to_string())
            } else {
                Some("native_limit".to_string())
            }
        });
    let file_name = variant
        .as_deref()
        .unwrap_or(if is_mlx { "config.json" } else { "model.gguf" })
        .to_string();
    let download_url = item
        .pointer("/plan/url")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| build_hub_download_url(source, &repo, &rev, &file_name));

    let mut plan = item
        .get("plan")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    plan.insert("engine".into(), json!(engine));
    plan.insert("source".into(), json!(source));
    plan.insert("repository".into(), json!(repo));
    plan.insert("revision".into(), json!(rev));
    if let Some(ref v) = variant {
        plan.insert("variant".into(), json!(v));
    }
    plan.insert("device".into(), json!(device));
    plan.insert("url".into(), json!(download_url));
    if !is_mlx {
        plan.entry("files".to_string())
            .or_insert_with(|| json!([{ "path": file_name, "bytes": dl_bytes }]));
    }

    Some(json!({
        "repository": repo,
        "revision": rev,
        "downloadBytes": dl_bytes,
        "estimatedMemoryBytes": est_mem,
        "contextTokens": ctx_tokens,
        "nativeContextKnown": native_known,
        "nativeContextTokens": native_tokens,
        "contextLimitReason": limit_reason,
        "variant": variant,
        "device": item.str_any(&["device"]).unwrap_or(device),
        "plan": Value::Object(plan)
    }))
}

pub(super) fn default_local_acquire_engine() -> &'static str {
    if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" {
        "mlx"
    } else {
        "llama.cpp"
    }
}

pub(super) fn handle_model_acquire_cmd(store: &Store, args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("engine-status") => {
            if let Some(engine) = args
                .get(1)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                let raw = probe_engine_status(engine);
                let status = normalize_engine_status_event(engine, &raw);
                emit_compact_json_line(&json!({ "engineStatus": status }));
                return Ok(0);
            }
            let default_engine = default_local_acquire_engine();
            let engines: &[&str] = if default_engine == "mlx" {
                &["mlx", "llama.cpp", "ollama"]
            } else {
                &["llama.cpp", "ollama", "vllm"]
            };
            let statuses: Vec<Value> = engines
                .iter()
                .map(|eng| {
                    let raw = probe_engine_status(eng);
                    normalize_engine_status_event(eng, &raw)
                })
                .collect();
            let primary = statuses.first().cloned().unwrap_or_else(|| {
                let raw = probe_engine_status(default_engine);
                normalize_engine_status_event(default_engine, &raw)
            });
            emit_compact_json_line(&json!({
                "engineStatus": primary,
                "engines": statuses
            }));
            Ok(0)
        }
        Some("setup-engine") => {
            let mut engine: Option<&str> = None;
            let mut variant: Option<String> = None;
            let mut install_flag = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--variant" => {
                        i += 1;
                        variant = Some(
                            args.get(i)
                                .ok_or("--variant requires a runtime variant id")?
                                .clone(),
                        );
                    }
                    "--install" => {
                        install_flag = true;
                    }
                    other if other.starts_with("--variant=") => {
                        let val = other.trim_start_matches("--variant=");
                        if val.is_empty() {
                            return Err("--variant requires a runtime variant id".to_string());
                        }
                        variant = Some(val.to_string());
                    }
                    other if !other.starts_with('-') && engine.is_none() => {
                        engine = Some(other);
                    }
                    other => {
                        return Err(format!(
                            "unknown setup-engine option '{other}' (usage: nola model acquire setup-engine <engine> [--variant <id>] [--install])"
                        ));
                    }
                }
                i += 1;
            }
            let engine = engine.ok_or(
                "usage: nola model acquire setup-engine <engine> [--variant <id>] [--install]",
            )?;
            let env_opt_in = std::env::var("NOLA_ALLOW_ENGINE_AUTO_INSTALL")
                .ok()
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let setup = run_engine_setup_with_opt_in_and_variant(
                engine,
                install_flag || env_opt_in,
                variant.as_deref(),
            );
            let inner_status = setup
                .get("status")
                .cloned()
                .unwrap_or_else(|| probe_engine_status(engine));
            let status = normalize_engine_status_event(engine, &inner_status);
            emit_compact_json_line(&json!({
                "engineStatus": status,
                "setup": setup
            }));
            Ok(0)
        }
        Some("remove-engine") => {
            let engine = args
                .get(1)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola model acquire remove-engine <engine>")?;
            let updated = remove_managed_engine_runtime(engine)?;
            let status = normalize_engine_status_event(engine, &updated);
            emit_compact_json_line(&json!({
                "removed": true,
                "engine": updated.get("engine").cloned().unwrap_or_else(|| json!(engine)),
                "engineStatus": status
            }));
            Ok(0)
        }
        Some("hardware") => {
            let hw = probe_hardware();
            emit_compact_json_line(&json!({ "hardware": hw }));
            Ok(0)
        }
        Some("recommend") => {
            let engine = args
                .get(1)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(default_local_acquire_engine());
            let source = args
                .get(2)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("huggingface");
            let query = if args.len() > 3 {
                args[3..].join(" ")
            } else {
                String::new()
            };
            let hw = probe_hardware();
            let device = if hw.bool_any(&["unifiedMemory"]) == Some(true) {
                "unified"
            } else if hw.u64_any(&["gpuMemoryBytes"]).is_some() {
                "gpu"
            } else {
                "cpu"
            };

            let (raw_candidates, rec_source): (Vec<Value>, String) = if query.trim().is_empty() {
                let rec = recommend_local_models(&hw);
                let cands = rec.arr_any(&["candidates"])
                    .cloned()
                    .unwrap_or_default();
                let rsrc = rec.str_or(&["recommendationSource"], "catalog")
                    .to_string();
                (cands, rsrc)
            } else {
                let (found, has_live) =
                    crate::model_control::local::search_hub_and_resolve_candidates(
                        &query, engine, source, None,
                    )?;
                (
                    found,
                    if !has_live {
                        "catalog".to_string()
                    } else {
                        source.to_string()
                    },
                )
            };
            let candidates: Vec<Value> = raw_candidates
                .iter()
                .filter_map(|c| normalize_acquisition_candidate(c, engine, source, device))
                .collect();
            emit_compact_json_line(&json!({
                "hardware": hw,
                "candidates": candidates,
                "recommendationSource": rec_source,
                "reason": Value::Null
            }));
            Ok(0)
        }
        Some("confirm") => {
            let engine = args
                .get(1)
                .map(String::as_str)
                .ok_or("usage: nola model acquire confirm <engine> <source> <planJSON>")?;
            let source = args
                .get(2)
                .map(String::as_str)
                .ok_or("usage: nola model acquire confirm <engine> <source> <planJSON>")?;
            let plan_raw = args
                .get(3)
                .map(String::as_str)
                .ok_or("usage: nola model acquire confirm <engine> <source> <planJSON>")?;
            let plan_json: Value = serde_json::from_str(plan_raw)
                .map_err(|e| format!("invalid confirm plan JSON: {e}"))?;

            let repo = plan_json.str_or(&["repository", "name"], "local-model")
                .to_string();
            let rev = plan_json.str_any(&["revision"])
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("main");
            let models_root = resolve_local_models_root();
            fs::create_dir_all(&models_root).map_err(|error| error.to_string())?;
            let safe_repo_dir: String = repo
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let snapshot_dir = models_root.join(&safe_repo_dir);
            let ctx_tokens = plan_json.i64_any(&["contextTokens", "contextWindowTokens"])
                .unwrap_or(32_768);
            let device = plan_json.str_or(&["device"], "unified")
                .to_string();
            let quant = plan_json.str_any(&["quantization", "variant"])
                .map(ToString::to_string);

            if engine.eq_ignore_ascii_case("mlx") {
                let model_id = new_id();
                let (artifacts, total_bytes) =
                    download_mlx_repo_snapshot(source, &repo, rev, &plan_json, &snapshot_dir)?;
                write_local_snapshot_manifest(&snapshot_dir, &artifacts, total_bytes)?;
                let rec = LocalModelRecord {
                    id: model_id.clone(),
                    name: repo.clone(),
                    engine: "mlx".to_string(),
                    path: Some(snapshot_dir.display().to_string()),
                    size_bytes: total_bytes,
                    quantization: quant.clone(),
                    installed: true,
                    updated_at_ms: now_ms(),
                };
                let _ = store.put_module_record(KIND_LOCAL_MODEL, &rec.id, &rec);
                upsert_mac_local_model_catalog_entry(
                    &models_root,
                    &MacLocalCatalogRecordInput {
                        id: &model_id,
                        name: &repo,
                        repository: &repo,
                        runtime: "mlx",
                        format: "mlx",
                        quantization: quant.as_deref(),
                        context_window_tokens: ctx_tokens,
                        recommended_device: &device,
                        snapshot_path: &snapshot_dir,
                        artifact_path: None,
                        artifact_bytes: total_bytes as i64,
                    },
                )?;
                emit_compact_json_line(&json!({
                    "model": { "id": model_id },
                    "downloadedBytes": total_bytes,
                    "totalBytes": total_bytes,
                    "status": "completed"
                }));
                return Ok(0);
            }

            let first_file = plan_json.arr_any(&["files"])
                .and_then(|a| a.first());
            let variant_file = first_file
                .and_then(|f| f.str_any(&["path"]))
                .or_else(|| plan_json.str_any(&["variant"]))
                .unwrap_or("model.gguf");
            let url = plan_json.str_any(&["url"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| build_hub_download_url(source, &repo, rev, variant_file));
            let sha256 = plan_json
                .str_any(&["sha256"])
                .or_else(|| first_file.and_then(|f| f.str_any(&["sha256"])))
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string);
            let expected_bytes = if sha256.is_some() || plan_json.get("expected_bytes").is_some() {
                plan_json
                    .get("expected_bytes")
                    .or_else(|| plan_json.get("expectedBytes"))
                    .or_else(|| plan_json.get("downloadBytes"))
                    .or_else(|| first_file.and_then(|f| f.get("bytes")))
                    .and_then(|v| v.as_u64())
            } else {
                None
            };

            let safe_file: String = Path::new(variant_file)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("model.gguf")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                .collect();
            let dest_path = plan_json.str_any(&["dest_path", "destPath"])
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| snapshot_dir.join(&safe_file));

            let dl_plan = ModelDownloadPlan {
                id: Some(new_id()),
                name: repo.clone(),
                engine: engine.to_string(),
                url,
                dest_path: dest_path.display().to_string(),
                sha256,
                quantization: quant.clone(),
                expected_bytes,
            };

            let mgr = ModelDownloadManager::global();
            let initial = mgr.start_download(store, dl_plan)?;
            let download_id = initial.download_id.clone();
            emit_compact_json_line(&json!({
                "downloadedBytes": initial.downloaded_bytes,
                "totalBytes": initial.total_bytes,
                "status": initial.status
            }));

            let mut last_downloaded = initial.downloaded_bytes;
            let mut last_status = initial.status;
            loop {
                std::thread::sleep(Duration::from_millis(80));
                let cur = store
                    .get_kv(&format!("local_model_download:{download_id}"))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("missing state for download {download_id}"))?;
                let status = cur.str_or(&["status"], "downloading")
                    .to_string();
                let dl_bytes = cur.u64_any(&["downloadedBytes"])
                    .unwrap_or(last_downloaded);
                let total_bytes = cur.u64_any(&["totalBytes"]);

                if matches!(status.as_str(), "installed" | "completed") {
                    let model_id = cur.str_any(&["modelId"])
                        .map(ToString::to_string)
                        .unwrap_or_else(|| download_id.clone());
                    let actual_bytes = fs::metadata(&dest_path)
                        .map(|m| m.len())
                        .unwrap_or(dl_bytes)
                        .max(1);
                    let eff_snapshot_dir = dest_path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| snapshot_dir.clone());
                    let rel_name = dest_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&safe_file)
                        .to_string();
                    write_local_snapshot_manifest(
                        &eff_snapshot_dir,
                        &[(rel_name, actual_bytes)],
                        actual_bytes,
                    )?;
                    upsert_mac_local_model_catalog_entry(
                        &models_root,
                        &MacLocalCatalogRecordInput {
                            id: &model_id,
                            name: &repo,
                            repository: &repo,
                            runtime: if engine.eq_ignore_ascii_case("mlx") {
                                "mlx"
                            } else {
                                "llama.cpp"
                            },
                            format: if engine.eq_ignore_ascii_case("mlx") {
                                "mlx"
                            } else {
                                "gguf"
                            },
                            quantization: quant.as_deref(),
                            context_window_tokens: ctx_tokens,
                            recommended_device: &device,
                            snapshot_path: &eff_snapshot_dir,
                            artifact_path: Some(&dest_path),
                            artifact_bytes: actual_bytes as i64,
                        },
                    )?;
                    emit_compact_json_line(&json!({
                        "model": { "id": model_id },
                        "downloadedBytes": dl_bytes,
                        "totalBytes": total_bytes.or(Some(dl_bytes)),
                        "status": "completed"
                    }));
                    return Ok(0);
                }
                if status == "failed" || status == "cancelled" {
                    let err_msg = cur.str_or(&["error"], "model download failed")
                        .to_string();
                    return Err(err_msg);
                }
                if dl_bytes != last_downloaded || status != last_status {
                    emit_compact_json_line(&json!({
                        "downloadedBytes": dl_bytes,
                        "totalBytes": total_bytes,
                        "status": status
                    }));
                    last_downloaded = dl_bytes;
                    last_status = status;
                }
            }
        }
        Some("remove") => {
            let id = args
                .get(1)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("usage: nola model acquire remove <id>")?;
            let models_root = resolve_local_models_root();
            let records: Vec<LocalModelRecord> = store
                .list_module_records(KIND_LOCAL_MODEL)
                .unwrap_or_default();
            let matched = records.into_iter().find(|r| r.id == id || r.name == id);
            if let Some(rec) = matched {
                if let Some(ref p_str) = rec.path {
                    let p = Path::new(p_str);
                    if let Ok(meta) = fs::symlink_metadata(p) {
                        if !meta.file_type().is_symlink() {
                            if meta.is_file() {
                                let _ = fs::remove_file(p);
                            } else if meta.is_dir() {
                                let _ = fs::remove_dir_all(p);
                            }
                        }
                    }
                }
                let _ = store.delete_module_record(KIND_LOCAL_MODEL, &rec.id);
                let _ =
                    remove_mac_local_model_catalog_entry(&models_root, &rec.id, Some(&rec.name));
            } else {
                let _ = remove_mac_local_model_catalog_entry(&models_root, id, None);
                if !id.contains("..") && !id.contains('/') && !id.contains('\\') {
                    let cand = models_root.join(id);
                    if let Ok(meta) = fs::symlink_metadata(&cand) {
                        if !meta.file_type().is_symlink() {
                            if meta.is_dir() {
                                let _ = fs::remove_dir_all(&cand);
                            } else if meta.is_file() {
                                let _ = fs::remove_file(&cand);
                            }
                        }
                    }
                }
            }
            emit_compact_json_line(&json!({
                "removed": true,
                "id": id
            }));
            Ok(0)
        }
        _ => {
            let mut requested_model: Option<String> = None;
            let mut requested_engine: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--model" | "-m" => {
                        i += 1;
                        if let Some(v) = args.get(i) {
                            requested_model = Some(v.clone());
                        }
                    }
                    "--engine" => {
                        i += 1;
                        if let Some(v) = args.get(i) {
                            requested_engine = Some(v.clone());
                        }
                    }
                    other if !other.starts_with('-') && requested_model.is_none() => {
                        requested_model = Some(other.to_string());
                    }
                    _ => {}
                }
                i += 1;
            }
            let hardware = probe_hardware();
            let recommendations = recommend_local_models(&hardware);
            let engine_names: Vec<&str> = match requested_engine.as_deref() {
                Some(e) => vec![e],
                None => vec!["ollama", "llama.cpp", "mlx"],
            };
            let engines: Vec<Value> = engine_names
                .iter()
                .map(|e| probe_engine_status(e))
                .collect();
            let any_installed = engines
                .iter()
                .any(|e| e.bool_any(&["ready"]) == Some(true));
            let payload = json!({
                "ok": true,
                "status": if any_installed { "ready" } else { "catalog_only" },
                "requested_model": requested_model,
                "requested_engine": requested_engine,
                "hardware": hardware,
                "recommendations": recommendations,
                "engines": engines
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
            );
            Ok(0)
        }
    }
}

pub(super) struct ProbeConnectionMetadata {
    pub(super) base_url: String,
    pub(super) display_name: String,
    pub(super) account_id: Option<String>,
    pub(super) account_revision: Option<i64>,
    pub(super) credential_secret: String,
}

pub(super) fn resolve_probe_connection_metadata(
    store: &Store,
    cfg: &AppliedConfig,
    conn_id: &str,
    req: &Value,
) -> ProbeConnectionMetadata {
    let cfg_conn = cfg.llm.connections.iter().find(|c| c.id == conn_id);
    let store_conn = store
        .get_module_record::<Value>("model_connection", conn_id)
        .ok()
        .flatten()
        .or_else(|| {
            store
                .get_kv("model_connections")
                .ok()
                .flatten()
                .and_then(|val| match val {
                    Value::Array(arr) => arr.into_iter().find(|item| {
                        item.get("id")
                            .or_else(|| item.get("connection_id"))
                            .or_else(|| item.pointer("/document/connection/id"))
                            .and_then(|v| v.as_str())
                            == Some(conn_id)
                    }),
                    Value::Object(mut map) => map.remove(conn_id),
                    _ => None,
                })
        });

    let base_url = cfg_conn
        .map(|c| c.endpoint.trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            store_conn.as_ref().and_then(|rec| {
                rec.get("base_url")
                    .or_else(|| rec.get("endpoint"))
                    .or_else(|| rec.get("baseURL"))
                    .or_else(|| rec.pointer("/document/connection/base_url"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
        })
        .unwrap_or_default();

    let display_name = cfg
        .connection_extras
        .get(conn_id)
        .and_then(|e| e.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            store_conn.as_ref().and_then(|rec| {
                rec.get("display_name")
                    .or_else(|| rec.get("name"))
                    .or_else(|| rec.pointer("/document/connection/display_name"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
        })
        .unwrap_or_else(|| conn_id.to_string());

    let account_id = req.str_non_empty(&["account_id"])
        .map(ToString::to_string)
        .or_else(|| {
            store_conn.as_ref().and_then(|rec| {
                rec.get("account_id")
                    .or_else(|| rec.pointer("/document/connection/account_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
        })
        .or_else(|| {
            conn_id
                .strip_prefix("siwc-")
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
        });

    let account_record = account_id.as_deref().and_then(|aid| {
        store
            .get_module_record::<Value>("model_account", aid)
            .ok()
            .flatten()
            .or_else(|| {
                store
                    .get_kv(&format!("siwc_account:{aid}"))
                    .ok()
                    .flatten()
                    .filter(|v| v.is_object())
            })
            .or_else(|| {
                store.get_kv("siwc_account").ok().flatten().filter(|v| {
                    v.str_any(&["account_id", "id"])
                        == Some(aid)
                })
            })
    });

    let account_revision = req.i64_any(&["account_revision"])
        .or_else(|| {
            account_record.as_ref().and_then(|acc| {
                acc.i64_any(&["revision", "account_revision"])
            })
        })
        .or_else(|| {
            store_conn
                .as_ref()
                .and_then(|rec| rec.i64_any(&["account_revision"]))
        })
        .or_else(|| account_record.as_ref().map(|_| 1));

    let credential_secret = cfg_conn
        .and_then(|c| c.api_key.as_deref())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            cfg.connection_extras
                .get(conn_id)
                .and_then(|e| e.credential_ref.as_deref())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
        })
        .or_else(|| {
            account_record.as_ref().and_then(|acc| {
                acc.get("credential_ref")
                    .or_else(|| acc.pointer("/account/credential_ref"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
            })
        })
        .or_else(|| {
            store_conn.as_ref().and_then(|rec| {
                rec.str_any(&["credential_ref"])
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
            })
        })
        .unwrap_or_default();

    ProbeConnectionMetadata {
        base_url,
        display_name,
        account_id,
        account_revision,
        credential_secret,
    }
}

pub(super) fn upsert_model_connection_module_record(
    store: &Store,
    cfg: &AppliedConfig,
    conn_id: &str,
    source: &str,
) -> Result<(), String> {
    let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == conn_id) else {
        return Ok(());
    };
    let existing = store
        .get_module_record::<Value>("model_connection", conn_id)
        .ok()
        .flatten();
    let prev_rev = existing
        .as_ref()
        .and_then(|r| r.i64_any(&["revision"]))
        .unwrap_or(0);
    let display_name = cfg
        .connection_extras
        .get(conn_id)
        .and_then(|e| e.name.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            existing
                .as_ref()
                .and_then(|r| r.str_any(&["display_name"]))
        })
        .unwrap_or(conn_id)
        .to_string();
    let raw_proto = conn
        .protocol
        .as_deref()
        .or(conn.provider.as_deref())
        .unwrap_or("chat_completions");
    let canonical_proto = crate::daemon::normalize_wire_protocol(raw_proto);
    let ts = now_ms();
    let catalog_models: Vec<Value> = conn
        .models
        .iter()
        .map(|m| {
            let mname = cfg
                .connection_extras
                .get(conn_id)
                .and_then(|ex| ex.model_names.get(&m.id))
                .cloned()
                .unwrap_or_else(|| m.id.clone());
            json!({
                "model_id": m.id,
                "display_name": mname,
                "protocol": canonical_proto,
                "context_window": m.context_window,
                "output_limit": m.max_output_tokens,
                "modalities": ["text"],
                "reasoning_levels": [],
                "summary_supported": Value::Null,
                "execution_capabilities": Value::Null
            })
        })
        .collect();
    let account_id = existing
        .as_ref()
        .and_then(|r| r.get("account_id").cloned())
        .unwrap_or(Value::Null);
    let assessments = existing
        .as_ref()
        .and_then(|r| r.get("capability_assessments").cloned())
        .unwrap_or_else(|| json!([]));
    let rec = json!({
        "id": conn_id,
        "display_name": display_name,
        "base_url": conn.endpoint,
        "protocols": [canonical_proto],
        "account_id": account_id,
        "source": source,
        "source_id": conn_id,
        "enabled": true,
        "revision": prev_rev + 1,
        "updated_at_ms": ts,
        "catalog": {
            "observed_at_ms": ts,
            "source": source,
            "models": catalog_models
        },
        "capability_assessments": assessments
    });
    store
        .put_module_record("model_connection", conn_id, &rec)
        .map_err(|e| e.to_string())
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

pub(super) fn write_local_snapshot_manifest(
    snapshot_dir: &Path,
    artifacts: &[(String, u64)],
    total_bytes: u64,
) -> Result<(), String> {
    fs::create_dir_all(snapshot_dir).map_err(|e| e.to_string())?;
    let items: Vec<Value> = artifacts
        .iter()
        .map(|(p, b)| json!({ "path": p, "bytes": *b as i64 }))
        .collect();
    let manifest = json!({
        "schemaVersion": 1,
        "totalBytes": total_bytes as i64,
        "artifacts": items
    });
    let manifest_path = snapshot_dir.join("snapshot.json");
    let raw = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&manifest_path, raw).map_err(|e| format!("failed writing snapshot.json: {e}"))
}

pub(super) fn upsert_mac_local_model_catalog_entry(
    models_root: &Path,
    entry: &MacLocalCatalogRecordInput<'_>,
) -> Result<(), String> {
    fs::create_dir_all(models_root).map_err(|e| e.to_string())?;
    let catalog_path = models_root.join("catalog.json");
    let mut models: Vec<Value> = fs::read_to_string(&catalog_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.arr_any(&["models"]).cloned())
        .unwrap_or_default();
    let peak_mem = (entry.artifact_bytes as f64 * 1.4) as i64;
    let rec_mem = (entry.artifact_bytes.saturating_mul(2)).max(peak_mem);
    let record = json!({
        "id": entry.id,
        "name": entry.name,
        "repository": entry.repository,
        "runtime": entry.runtime,
        "format": entry.format,
        "quantization": entry.quantization,
        "contextWindowTokens": entry.context_window_tokens,
        "recommendedContextTokens": entry.context_window_tokens,
        "recommendedDevice": entry.recommended_device,
        "snapshotPath": entry.snapshot_path.display().to_string(),
        "artifactPath": entry.artifact_path.map(|p| p.display().to_string()),
        "artifactBytes": entry.artifact_bytes,
        "estimatedPeakMemoryBytes": peak_mem,
        "recommendedMemoryBytes": rec_mem,
        "state": "configured",
        "enabled": true
    });
    models.retain(|m| {
        m.str_any(&["id"]) != Some(entry.id)
            && m.str_any(&["snapshotPath"])
                != Some(&entry.snapshot_path.display().to_string())
    });
    models.push(record);
    let doc = json!({
        "schemaVersion": 2,
        "models": models
    });
    let raw = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    fs::write(&catalog_path, raw).map_err(|e| format!("failed writing catalog.json: {e}"))
}

pub(super) fn remove_mac_local_model_catalog_entry(
    models_root: &Path,
    id: &str,
    name: Option<&str>,
) -> Result<(), String> {
    let catalog_path = models_root.join("catalog.json");
    if !catalog_path.exists() {
        return Ok(());
    }
    let Ok(raw) = fs::read_to_string(&catalog_path) else {
        return Ok(());
    };
    let Ok(mut doc) = serde_json::from_str::<Value>(&raw) else {
        return Ok(());
    };
    if let Some(arr) = doc.get_mut("models").and_then(|v| v.as_array_mut()) {
        arr.retain(|m| {
            let mid = m.str_or(&["id"], "");
            let mname = m.str_or(&["name"], "");
            let mrepo = m.str_or(&["repository"], "");
            mid != id && mname != id && mrepo != id && name.is_none_or(|n| mname != n && mrepo != n)
        });
    }
    let updated = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    fs::write(&catalog_path, updated).map_err(|e| format!("failed updating catalog.json: {e}"))
}

pub(super) fn is_mlx_snapshot_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower == "config.json"
        || lower == "tokenizer.json"
        || lower == "tokenizer_config.json"
        || lower == "special_tokens_map.json"
        || lower == "generation_config.json"
        || lower == "chat_template.jinja"
        || lower == "vocab.json"
        || lower == "merges.txt"
        || lower == "model.safetensors.index.json"
        || lower.ends_with(".safetensors")
        || lower.ends_with(".model")
}

pub(super) fn download_mlx_repo_snapshot(
    source: &str,
    repo: &str,
    rev: &str,
    plan_json: &Value,
    snapshot_dir: &Path,
) -> Result<(Vec<(String, u64)>, u64), String> {
    fs::create_dir_all(snapshot_dir).map_err(|e| e.to_string())?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| e.to_string())?;

    // Build file list: either explicit plan.files (excluding fabricated .gguf) or HF/mirror tree API
    let mut files_to_fetch: Vec<(String, String, Option<u64>)> = Vec::new();
    if let Some(arr) = plan_json.arr_any(&["files"]) {
        for f in arr {
            if let Some(rel) = f.str_any(&["path"]) {
                if rel.to_ascii_lowercase().ends_with(".gguf") {
                    continue;
                }
                let url = f.str_any(&["url"])
                    .map(ToString::to_string)
                    .unwrap_or_else(|| build_hub_download_url(source, repo, rev, rel));
                let sz = f.u64_any(&["bytes"]);
                files_to_fetch.push((rel.to_string(), url, sz));
            }
        }
    }

    if files_to_fetch.is_empty() {
        let api_base = if source.eq_ignore_ascii_case("modelscope") {
            "https://hf-mirror.com"
        } else {
            "https://huggingface.co"
        };
        let tree_url = format!("{api_base}/api/models/{repo}/tree/{rev}");
        let resp = client
            .get(&tree_url)
            .send()
            .map_err(|e| format!("failed fetching MLX file tree from {tree_url}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "failed fetching MLX file tree from {tree_url}: HTTP {}",
                resp.status()
            ));
        }
        let entries: Value = resp
            .json()
            .map_err(|e| format!("invalid MLX file tree JSON: {e}"))?;
        if let Some(arr) = entries.as_array() {
            for entry in arr {
                let kind = entry.str_or(&["type"], "");
                if kind != "file" {
                    continue;
                }
                let Some(rel) = entry.str_any(&["path"]) else {
                    continue;
                };
                if validate_mlx_relative_path(rel).is_err() || !is_mlx_snapshot_file(rel) {
                    continue;
                }
                let sz = entry
                    .get("size")
                    .or_else(|| entry.pointer("/lfs/size"))
                    .and_then(|v| v.as_u64());
                let url = build_hub_download_url(source, repo, rev, rel);
                files_to_fetch.push((rel.to_string(), url, sz));
            }
        }
    }

    if files_to_fetch.is_empty() {
        return Err(format!(
            "no MLX snapshot files found for repository '{repo}' (revision '{rev}')"
        ));
    }

    let expected_total: u64 = files_to_fetch.iter().filter_map(|(_, _, sz)| *sz).sum();
    let mut downloaded_total = 0u64;
    let mut artifacts: Vec<(String, u64)> = Vec::new();
    emit_compact_json_line(&json!({
        "downloadedBytes": 0,
        "totalBytes": if expected_total > 0 { json!(expected_total) } else { Value::Null },
        "status": "downloading"
    }));

    for (rel, url, sz) in files_to_fetch {
        if let Some(expected_sz) = sz {
            if expected_sz > MAX_MLX_SNAPSHOT_FILE_BYTES {
                return Err(format!(
                    "MLX file '{rel}' size ({expected_sz} bytes) exceeds maximum allowed ({MAX_MLX_SNAPSHOT_FILE_BYTES} bytes)"
                ));
            }
        }
        let resp = client
            .get(&url)
            .send()
            .map_err(|e| format!("failed downloading MLX file {rel}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "failed downloading MLX file {rel}: HTTP {}",
                resp.status()
            ));
        }
        let file_bytes = write_staged_mlx_file(
            snapshot_dir,
            &rel,
            resp,
            MAX_MLX_SNAPSHOT_FILE_BYTES,
        )?;
        downloaded_total = downloaded_total.saturating_add(file_bytes);
        artifacts.push((rel, file_bytes));
        emit_compact_json_line(&json!({
            "downloadedBytes": downloaded_total,
            "totalBytes": if expected_total > 0 { json!(expected_total.max(downloaded_total)) } else { json!(downloaded_total) },
            "status": "downloading"
        }));
    }

    Ok((artifacts, downloaded_total))
}

const MAX_MLX_SNAPSHOT_FILE_BYTES: u64 = 128 * 1024 * 1024 * 1024;

pub(super) fn validate_mlx_relative_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') || rel.contains(':') {
        return Err(format!("invalid MLX relative path '{rel}'"));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            std::path::Component::Normal(seg) if !seg.is_empty() => clean.push(seg),
            _ => return Err(format!("invalid MLX relative path component in '{rel}'")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("empty MLX relative path".into());
    }
    Ok(clean)
}

fn reject_mlx_symlink_ancestors(root: &Path, clean_rel: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(root) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write MLX file through symlink '{}'",
                root.display()
            ));
        }
    }
    let mut cur = root.to_path_buf();
    for comp in clean_rel.components() {
        cur.push(comp.as_os_str());
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing to write MLX file through symlink '{}'",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn write_staged_mlx_file<R: Read>(
    snapshot_dir: &Path,
    rel: &str,
    mut reader: R,
    max_bytes: u64,
) -> Result<u64, String> {
    let clean_rel = validate_mlx_relative_path(rel)?;
    reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)?;
    let target = snapshot_dir.join(&clean_rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel)?;

    let parent_dir = target.parent().unwrap_or(snapshot_dir);
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact");
    let part_path = parent_dir.join(format!(".{file_name}.{}.part", nola_types::new_id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part_path)
        .map_err(|e| format!("failed creating {}: {e}", part_path.display()))?;

    let mut buf = [0u8; 64 * 1024];
    let mut file_bytes = 0u64;
    let write_res: Result<(), String> = (|| {
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("failed reading MLX file {rel}: {e}"))?;
            if n == 0 {
                break;
            }
            let next_bytes = file_bytes.saturating_add(n as u64);
            if next_bytes > max_bytes {
                return Err(format!(
                    "MLX file '{rel}' exceeded maximum allowed size of {max_bytes} bytes"
                ));
            }
            file.write_all(&buf[..n])
                .map_err(|e| format!("failed writing MLX file {rel}: {e}"))?;
            file_bytes = next_bytes;
        }
        file.flush()
            .map_err(|e| format!("failed flushing MLX file {rel}: {e}"))
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if let Err(err) = reject_mlx_symlink_ancestors(snapshot_dir, &clean_rel) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&part_path, &target) {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "failed finalizing MLX file {}: {err}",
            target.display()
        ));
    }
    Ok(file_bytes)
}

pub(super) fn perform_text_generation_probe(
    conn_id: &str,
    base_url: &str,
    proto_str: &str,
    model_id: &str,
    api_key: &str,
) -> Result<(), nola_llm::LlmError> {
    const PROBE_OUTPUT_TOKENS: usize = 64;
    let protocol = ModelProtocol::parse(proto_str).unwrap_or(ModelProtocol::OpenAiChat);
    let route = ModelRouteConfig {
        connection_id: conn_id.to_string(),
        endpoint: base_url.to_string(),
        protocol,
        api_key: api_key.to_string(),
        model: model_id.to_string(),
        context_window: 32_768,
        compact_threshold_tokens: None,
        max_output_tokens: Some(PROBE_OUTPUT_TOKENS),
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        prompt_cache_key: None,
        capabilities: nola_types::ModelCapabilities::default(),
    };
    let client = nola_llm::LlmClient::new(15)?.with_max_retries(0);
    let req = nola_types::StructuredModelRequest {
        frozen_system_prefix: vec![nola_types::FrozenSystemBlock {
            id: "probe".to_string(),
            text: "Reply with OK.".to_string(),
        }],
        prefix_stable_tools: Vec::new(),
        history: vec![nola_types::HistoryMessage::User {
            content: "ping".to_string(),
            media: Vec::new(),
        }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: PROBE_OUTPUT_TOKENS,
        json_schema: None,
    };
    let mut noop = |_delta: nola_types::ModelStreamDelta| {};
    let response = client.complete(&route, &req, false, &mut noop)?;
    if response.content.trim().is_empty() {
        return Err(nola_llm::LlmError::Wire("no visible text in probe response".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p1_55_mlx_path_validation_symlink_guard_and_staged_cap() {
        assert!(validate_mlx_relative_path("model.safetensors").is_ok());
        assert!(validate_mlx_relative_path("subdir/config.json").is_ok());
        assert!(validate_mlx_relative_path("../escape.safetensors").is_err());
        assert!(validate_mlx_relative_path("/etc/passwd").is_err());
        assert!(validate_mlx_relative_path(r"..\escape.safetensors").is_err());
        assert!(validate_mlx_relative_path(r"C:\Windows\win.ini").is_err());
        assert!(validate_mlx_relative_path("C:evil.json").is_err());

        let dir = tempfile::tempdir().unwrap();
        let snap = dir.path().join("snap");
        fs::create_dir_all(&snap).unwrap();

        // Exceeding byte ceiling fails, cleans up `.part`, and does not create target.
        let err = write_staged_mlx_file(
            &snap,
            "weights/model.safetensors",
            std::io::Cursor::new(vec![0u8; 32]),
            16,
        )
        .unwrap_err();
        assert!(err.contains("exceeded maximum allowed size"), "got: {err}");
        assert!(!snap.join("weights/model.safetensors").exists());
        let leftover_parts: Vec<_> = fs::read_dir(snap.join("weights"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftover_parts.is_empty(), "leftover .part files found");

        // Valid write succeeds atomically.
        let written = write_staged_mlx_file(
            &snap,
            "config.json",
            std::io::Cursor::new(b"{}".to_vec()),
            1024,
        )
        .unwrap();
        assert_eq!(written, 2);
        assert_eq!(fs::read_to_string(snap.join("config.json")).unwrap(), "{}");

        // Symlinked ancestor or target must be rejected.
        #[cfg(unix)]
        {
            let outside = dir.path().join("outside");
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, snap.join("linked_dir")).unwrap();
            let sym_err = write_staged_mlx_file(
                &snap,
                "linked_dir/config.json",
                std::io::Cursor::new(b"{}".to_vec()),
                1024,
            )
            .unwrap_err();
            assert!(sym_err.contains("symlink"), "got: {sym_err}");
            assert!(!outside.join("config.json").exists());
        }
    }
}

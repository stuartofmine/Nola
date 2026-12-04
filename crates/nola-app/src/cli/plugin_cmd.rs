// SPDX-License-Identifier: Apache-2.0
//! Harness & desktop plugin scanning, merging, and CLI subcommand handlers.

use super::*;

pub(super) const MAX_HARNESS_PLUGIN_HTML_BYTES: usize = 2 * 1024 * 1024;

pub(super) struct ScannedHarnessProfile {
    pub(super) runtime: String,
    pub(super) profile: String,
    pub(super) packages: Vec<Value>,
}

pub(super) fn scan_harness_desktop_plugins(
    db_path: &Path,
    records: &[PluginRecord],
) -> (Vec<Value>, Vec<ScannedHarnessProfile>) {
    let mut pages = Vec::new();
    let mut profiles = Vec::new();
    let harness_root = db_path.with_extension("plugins").join("harness");
    let Ok(runtime_entries) = fs::read_dir(&harness_root) else {
        return (pages, profiles);
    };

    for rt_entry in runtime_entries.flatten() {
        let rt_dir = rt_entry.path();
        if !rt_dir.is_dir() {
            continue;
        }
        let runtime = rt_entry.file_name().to_string_lossy().to_string();
        let profiles_dir = rt_dir.join("profile").join("profiles");
        let Ok(prof_entries) = fs::read_dir(&profiles_dir) else {
            continue;
        };
        for prof_entry in prof_entries.flatten() {
            let prof_dir = prof_entry.path();
            if !prof_dir.is_dir() {
                continue;
            }
            let profile = prof_entry.file_name().to_string_lossy().to_string();
            let inventory_path = prof_dir.join("package.json");
            let Ok(inv_raw) = fs::read_to_string(&inventory_path) else {
                continue;
            };
            let Ok(inv_json) = serde_json::from_str::<Value>(&inv_raw) else {
                continue;
            };
            let mut dep_names: Vec<String> = Vec::new();
            for field in ["dependencies", "optionalDependencies"] {
                if let Some(map) = inv_json.get(field).and_then(|v| v.as_object()) {
                    for name in map.keys() {
                        if !dep_names.iter().any(|existing| existing == name) {
                            dep_names.push(name.clone());
                        }
                    }
                }
            }
            dep_names.sort();

            let mut prof_packages = Vec::new();
            for dep in dep_names {
                if dep.is_empty()
                    || dep.contains("..")
                    || dep.starts_with('/')
                    || dep.starts_with('\\')
                {
                    continue;
                }
                let pkg_dir = prof_dir.join("node_modules").join(&dep);
                let pkg_manifest_path = pkg_dir.join("package.json");
                let Ok(pkg_raw) = fs::read_to_string(&pkg_manifest_path) else {
                    continue;
                };
                let Ok(pkg_json) = serde_json::from_str::<Value>(&pkg_raw) else {
                    continue;
                };
                let pkg_name = pkg_json
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&dep)
                    .to_string();
                let enabled = !records.iter().any(|r| {
                    let matches = |prefix: &str, selected: &str| {
                        r.capabilities
                            .iter()
                            .find_map(|c| c.strip_prefix(prefix))
                            .is_none_or(|value| value == selected)
                    };
                    !r.enabled
                        && (r.name == pkg_name || r.id == pkg_name)
                        && matches("runtime:", &runtime)
                        && matches("profile:", &profile)
                });
                let raw_pages = pkg_json
                    .pointer("/nola/pages")
                    .or_else(|| pkg_json.get("pages"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut pkg_page_refs = Vec::new();
                for item in raw_pages.into_iter().filter(|_| enabled) {
                    let Some(raw_id) = item
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let title = item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(raw_id);
                    let html = if let Some(inline) = item.get("html").and_then(|v| v.as_str()) {
                        inline.to_string()
                    } else if let Some(rel_file) = item
                        .get("entry")
                        .or_else(|| item.get("html_path"))
                        .or_else(|| item.get("file"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let candidate = pkg_dir.join(rel_file);
                        if nola_tools::file_pipeline::path_within_workspace(&pkg_dir, &candidate) {
                            fs::read_to_string(&candidate)
                                .ok()
                                .filter(|s| s.len() <= MAX_HARNESS_PLUGIN_HTML_BYTES)
                                .unwrap_or_default()
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    };
                    let page_id = format!("{runtime}:{profile}:{pkg_name}:{raw_id}");
                    pages.push(json!({
                        "id": page_id,
                        "title": title,
                        "package": pkg_name,
                        "html": html
                    }));
                    pkg_page_refs.push(json!({
                        "id": page_id,
                        "title": title
                    }));
                }
                let links = pkg_json
                    .pointer("/nola/links")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                prof_packages.push(json!({
                    "source": pkg_name,
                    "pages": pkg_page_refs,
                    "links": links
                }));
            }
            profiles.push(ScannedHarnessProfile {
                runtime: runtime.clone(),
                profile,
                packages: prof_packages,
            });
        }
    }

    pages.sort_by(|a, b| {
        a.get("id")
            .and_then(|v| v.as_str())
            .cmp(&b.get("id").and_then(|v| v.as_str()))
    });
    (pages, profiles)
}

pub(super) fn collect_desktop_plugin_pages(
    store: &Store,
    workspace_root: &Path,
    db_path: &Path,
) -> Result<(Vec<Value>, Vec<ScannedHarnessProfile>), String> {
    let records = store
        .list_module_records::<PluginRecord>(KIND_PLUGIN)
        .map_err(|err| err.to_string())?;
    let mut pages = active_desktop_plugin_pages(workspace_root, &records);
    let (harness_pages, harness_profiles) = scan_harness_desktop_plugins(db_path, &records);
    for page in harness_pages {
        let id = page.get("id").and_then(|v| v.as_str());
        if !pages
            .iter()
            .any(|p| p.get("id").and_then(|v| v.as_str()) == id)
        {
            pages.push(page);
        }
    }
    pages.sort_by(|a, b| {
        a.get("id")
            .and_then(|v| v.as_str())
            .cmp(&b.get("id").and_then(|v| v.as_str()))
    });
    Ok((pages, harness_profiles))
}

pub(super) fn merge_harness_profiles(catalog_profiles: Value, scanned: Vec<ScannedHarnessProfile>) -> Value {
    let mut profiles = catalog_profiles.as_array().cloned().unwrap_or_default();
    for sp in scanned {
        if let Some(existing) = profiles.iter_mut().find(|p| {
            p.get("runtime").and_then(|v| v.as_str()) == Some(sp.runtime.as_str())
                && p.get("profile").and_then(|v| v.as_str()) == Some(sp.profile.as_str())
        }) {
            if let Some(pkgs) = existing.get_mut("packages").and_then(|v| v.as_array_mut()) {
                for pkg in sp.packages {
                    let src = pkg.get("source").and_then(|v| v.as_str());
                    if !pkgs
                        .iter()
                        .any(|e| e.get("source").and_then(|v| v.as_str()) == src)
                    {
                        pkgs.push(pkg);
                    }
                }
            }
        } else {
            profiles.push(json!({
                "runtime": sp.runtime,
                "profile": sp.profile,
                "available": true,
                "packages": sp.packages
            }));
        }
    }
    Value::Array(profiles)
}

pub(super) fn handle_plugin_cmd(
    store: &Store,
    suite: &ModulesSuite,
    db_path: &Path,
    args: &[String],
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let catalog = list_harness_plugins(Some(store), &suite.workspace_root);
            println!("{}", serde_json::to_string_pretty(&catalog).unwrap());
            Ok(0)
        }
        Some("desktop-pages") => {
            let (pages, _) = collect_desktop_plugin_pages(store, &suite.workspace_root, db_path)?;
            if let Some(page_id) = args.get(1) {
                let page = pages
                    .into_iter()
                    .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(page_id.as_str()))
                    .ok_or_else(|| format!("desktop plugin page '{page_id}' not found"))?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "id": page.get("id").cloned().unwrap_or(Value::Null),
                        "title": page.get("title").cloned().unwrap_or(Value::Null),
                        "html": page.get("html").cloned().unwrap_or_else(|| json!(""))
                    }))
                    .unwrap()
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&pages).unwrap());
            }
            Ok(0)
        }
        Some("desktop-library") => {
            let catalog = list_harness_plugins(Some(store), &suite.workspace_root);
            let (pages, scanned_profiles) =
                collect_desktop_plugin_pages(store, &suite.workspace_root, db_path)?;
            let profiles = merge_harness_profiles(
                catalog.get("profiles").cloned().unwrap_or_else(|| json!([])),
                scanned_profiles,
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "plugins": catalog.get("plugins").cloned().unwrap_or_else(|| json!([])),
                    "profiles": profiles,
                    "pages": pages
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("desktop-manage") => {
            let sub_args = &args[1..];
            let is_action = |s: &str| {
                matches!(
                    s,
                    "list" | "install" | "add" | "enable" | "disable" | "remove" | "uninstall"
                        | "reconcile" | "update"
                )
            };
            let is_runtime_form = sub_args
                .first()
                .map(|s| !is_action(s.as_str()))
                .unwrap_or(false)
                && sub_args.len() >= 3;

            let (runtime, profile, action, source): (String, String, String, Option<String>) =
                if is_runtime_form {
                    (
                        sub_args[0].clone(),
                        sub_args[1].clone(),
                        sub_args[2].to_ascii_lowercase(),
                        sub_args.get(3).cloned(),
                    )
                } else {
                    let act = sub_args
                        .first()
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_else(|| "list".to_string());
                    (
                        "dsh".to_string(),
                        "web".to_string(),
                        act,
                        sub_args.get(1).cloned(),
                    )
                };

            let find_matching_plugin = |target: &str| -> Option<PluginRecord> {
                let target_trimmed = target.trim();
                let local_source = Path::new(target_trimmed).canonicalize().ok();
                suite
                    .list_records::<PluginRecord>(KIND_PLUGIN)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| r.capabilities.contains(&format!("runtime:{runtime}")) && r.capabilities.contains(&format!("profile:{profile}")))
                    .find(|r| {
                        r.id == target_trimmed
                            || r.name == target_trimmed
                            || r.capabilities.iter().any(|cap| cap.strip_prefix("harness_remove:") == Some(target_trimmed))
                            || local_source.as_deref() == Some(Path::new(&r.name))
                            || format!("{}@{}", r.name, r.version) == target_trimmed
                    })
            };

            match action.as_str() {
                "install" | "add" => {
                    let src = source.as_deref().ok_or(
                        "usage: nola plugin desktop-manage [<runtime> <profile>] install <source>",
                    )?;
                    if !is_runtime_form && sub_args.len() > 2 {
                        return handle_plugin_cmd(store, suite, db_path, sub_args);
                    }
                    let _rec = install_plugin_package(
                        store,
                        &suite.workspace_root,
                        &runtime,
                        &profile,
                        src,
                    )?;
                }
                "enable" | "disable" => {
                    let target = source.as_deref().ok_or(
                        "usage: nola plugin desktop-manage [<runtime> <profile>] enable|disable <id>",
                    )?;
                    let mut rec = find_matching_plugin(target)
                        .ok_or_else(|| format!("plugin '{target}' not found"))?;
                    rec.enabled = action == "enable";
                    suite
                        .upsert_record(KIND_PLUGIN, &rec.id, &rec)
                        .map_err(|e| e.to_string())?;
                }
                "remove" | "uninstall" => {
                    let target = source.as_deref().ok_or(
                        "usage: nola plugin desktop-manage [<runtime> <profile>] remove <id>",
                    )?;
                    if let Some(rec) = find_matching_plugin(target) {
                        nola_modules::local_models_plugins::remove_plugin_package(suite, &rec.id)
                            .map_err(|e| e.to_string())?;
                    } else {
                        return Err(format!("plugin '{target}' not found in {runtime}/{profile}"));
                    }
                }
                "list" | "reconcile" | "update" => {}
                other => {
                    return Err(format!(
                        "unknown desktop-manage action '{other}' (expected list|install|enable|disable|remove|reconcile|update)"
                    ));
                }
            }

            let reconciled = reconcile_enabled_plugins(store, &suite.workspace_root);
            let catalog = list_harness_plugins(Some(store), &suite.workspace_root);
            let (pages, _) = collect_desktop_plugin_pages(store, &suite.workspace_root, db_path)?;
            let installed: Vec<PluginRecord> = suite.list_records(KIND_PLUGIN).unwrap_or_default();

            let matched_profile = catalog
                .get("profiles")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter().find(|p| {
                        p.get("runtime").and_then(|r| r.as_str()) == Some(runtime.as_str())
                            && p.get("profile").and_then(|pr| pr.as_str()) == Some(profile.as_str())
                    })
                });
            let packages: Vec<String> = matched_profile
                .and_then(|p| p.get("packages").and_then(|v| v.as_array()))
                .map(|arr| {
                    arr.iter()
                        .filter_map(|pkg| {
                            pkg.get("source")
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let available = matched_profile
                .and_then(|p| p.get("available").and_then(|v| v.as_bool()))
                .unwrap_or(false)
                || !packages.is_empty();

            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "runtime": runtime,
                    "profile": profile,
                    "action": action,
                    "available": available,
                    "packages": packages,
                    "installed": installed,
                    "plugins": catalog.get("plugins").cloned().unwrap_or_else(|| json!([])),
                    "pages": pages,
                    "reconciled": reconciled
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some(runtime @ ("pi" | "dsh")) if args.len() > 1 => {
            let (profile, action_args) = match &args[1..] {
                [flag, profile, rest @ ..] if flag == "--profile" => (profile.as_str(), rest),
                rest => (if runtime == "pi" { "pi" } else { "terminal" }, rest),
            };
            let profile = if runtime == "dsh" && profile == "tui" { "terminal" } else { profile };
            if !matches!((runtime, profile), ("pi", "pi") | ("dsh", "terminal" | "web")) {
                return Err(format!("unsupported harness profile '{profile}'"));
            }
            match action_args {
                [action] if action == "list" => {}
                [action, _] if matches!(action.as_str(), "install" | "add" | "enable" | "disable" | "remove" | "uninstall") => {}
                _ => return Err(format!("usage: nola plugin {runtime} [--profile {profile}] list|install <source>|enable|disable|remove <id>")),
            }
            let mut command = vec!["desktop-manage".into(), runtime.into(), profile.into()];
            command.extend_from_slice(action_args);
            handle_plugin_cmd(store, suite, db_path, &command)
        }
        Some("pi") | Some("dsh") => {
            let runtime = args[0].as_str();
            let catalog = list_harness_plugins(Some(store), &suite.workspace_root);
            let profiles: Vec<Value> = catalog
                .get("profiles")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|p| p.get("runtime").and_then(|r| r.as_str()) == Some(runtime))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"runtime": runtime, "profiles": profiles}))
                    .unwrap()
            );
            Ok(0)
        }
        Some("install") => {
            let name_or_path = args
                .get(1)
                .ok_or("usage: nola plugin install <name_or_entry_path> [--id <id>] [--version <ver>] [--entry <path>]")?;
            let source = Path::new(name_or_path);
            if args.len() == 2 && (source.is_dir() || source.file_name() == Some(std::ffi::OsStr::new("nola-plugin.json"))) {
                let rec = install_plugin_package(store, &suite.workspace_root, "dsh", "web", name_or_path)?;
                println!("{}", json!({"ok": true, "plugin": rec}));
                return Ok(0);
            }
            let mut id = name_or_path
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
                .collect::<String>();
            if id.trim_matches('-').is_empty() {
                id = new_id();
            }
            let mut version = "0.1.0".to_string();
            let mut entry_path = name_or_path.clone();
            let mut capabilities: Vec<String> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--id" => {
                        i += 1;
                        id = args.get(i).ok_or("--id requires a value")?.clone();
                    }
                    "--version" => {
                        i += 1;
                        version = args.get(i).ok_or("--version requires a value")?.clone();
                    }
                    "--entry" => {
                        i += 1;
                        entry_path = args.get(i).ok_or("--entry requires a path")?.clone();
                    }
                    "--capability" => {
                        i += 1;
                        capabilities.push(args.get(i).ok_or("--capability requires a value")?.clone());
                    }
                    other => return Err(format!("unknown plugin install option '{other}'")),
                }
                i += 1;
            }
            let rec = PluginRecord {
                id: id.clone(),
                name: name_or_path.clone(),
                version,
                entry_path,
                enabled: true,
                capabilities,
            };
            suite
                .upsert_record(KIND_PLUGIN, &rec.id, &rec)
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"ok": true, "plugin": rec})).unwrap()
            );
            Ok(0)
        }
        Some("enable") | Some("disable") => {
            let enable = args[0] == "enable";
            let id = args.get(1).ok_or("usage: nola plugin enable|disable <id>")?;
            let mut rec = suite
                .get_record::<PluginRecord>(KIND_PLUGIN, id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("plugin '{id}' not found"))?;
            rec.enabled = enable;
            suite
                .upsert_record(KIND_PLUGIN, &rec.id, &rec)
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"ok": true, "plugin": rec})).unwrap()
            );
            Ok(0)
        }
        Some("remove") => {
            let id = args.get(1).ok_or("usage: nola plugin remove <id>")?;
            let deleted = nola_modules::local_models_plugins::remove_plugin_package(suite, id)
                .map_err(|e| e.to_string())?;
            println!("{}", json!({"ok": true, "deleted": deleted, "id": id}));
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown plugin subcommand '{other}' (expected list|install|enable|disable|remove|desktop-pages|desktop-library|desktop-manage|pi|dsh)"
        )),
    }
}

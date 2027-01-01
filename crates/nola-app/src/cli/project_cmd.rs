// SPDX-License-Identifier: AGPL-3.0-only
//! `nola review`, `nola mcp`, `nola doctor` and `nola completion`.

use super::*;
use crate::json_args::JsonValueExt;
use crate::slash_commands::{review_prompt, ReviewScope};

/// Checks the scope first, so a mistyped branch costs no model call.
/// `None` means that there is nothing to review.
pub(super) fn review_request(workspace: &Path, args: &[String], locale: TuiLocale) -> Result<Option<String>, String> {
    let git = |args: &[&str]| crate::verify_runtime::run_git(workspace, args);
    let (mut scope, mut words) = (None, Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let (flag, inline) = arg.split_once('=').map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value.to_owned())));
        match flag {
            "--uncommitted" => {}
            "--base" | "--commit" => {
                let name = inline.or_else(|| rest.next().cloned()).filter(|name| !name.trim().is_empty())
                    .ok_or_else(|| format!("{flag} requires a name"))?;
                if scope.replace((flag.to_owned(), name)).is_some() { return Err("use only one of --base and --commit".into()); }
            }
            _ if flag.starts_with('-') => return Err(format!("unknown option '{flag}'. Run 'nola help review' for usage.")),
            _ => words.push(arg.as_str()),
        }
    }
    git(&["rev-parse", "--is-inside-work-tree"]).map_err(|_| format!("'{}' is not in a Git repository", workspace.display()))?;
    let scope = match &scope {
        None => {
            if git(&["status", "--porcelain"])?.trim().is_empty() { return Ok(None); }
            ReviewScope::Uncommitted
        }
        Some((flag, name)) => {
            let known = !name.starts_with('-') && git(&["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).is_ok();
            if !known { return Err(format!("Git does not know '{name}'")); }
            if flag == "--commit" { ReviewScope::Commit(name) } else { ReviewScope::Base(name) }
        }
    };
    Ok(Some(review_prompt(locale, scope, words.join(" ").trim())))
}

fn mcp_target(server: &nola_types::McpServerConfig) -> String {
    server.url.clone().unwrap_or_else(|| {
        std::iter::once(server.command.as_deref().unwrap_or("-")).chain(server.args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ")
    })
}

/// What the last contact with a server showed, in one word of the terminal.
fn mcp_state(server: &Value) -> &'static str {
    match server["availability"].as_str() {
        Some("available") => "connected",
        Some("authorization_required") => "needs sign-in",
        Some(_) => "unavailable",
        None => "not checked yet",
    }
}

fn print_mcp_state(server: &Value) {
    let id = server["id"].as_str().unwrap_or_default();
    match mcp_state(server) {
        "connected" => println!("{}", output::say_with("Connected. Tools: {count}.", &[("{count}", &server["tools"].as_object().map_or(0, |tools| tools.len()).to_string())])),
        "needs sign-in" => println!("{}", output::say_with("This server needs a sign-in: nola mcp login {id}", &[("{id}", id)])),
        state => println!("{}: {}", output::say(state), server["error"].as_str().unwrap_or_default()),
    }
}

pub(super) fn handle_mcp_cmd(
    store: &Store, suite: &ModulesSuite, workspace: &Path, args: &[String], command: Option<&[String]>,
) -> Result<u8, String> {
    let servers = || nola_modules::effective_mcp_servers(store, workspace).map_err(|e| e.to_string());
    let find = |id: Option<&String>| -> Result<nola_types::McpServerConfig, String> {
        let id = id.ok_or("missing server id. Run 'nola help mcp' for usage.")?;
        servers()?.into_iter().find(|s| s.id == *id || s.name == *id).ok_or_else(|| format!("MCP server '{id}' not found"))
    };
    let change = |op: &str, id: &str, server: Value| {
        crate::mcp_control::mutate(store, suite, op, &server, Some(id), None).map_err(|(_, detail)| detail)
    };
    match args.first().map(String::as_str) {
        None | Some("list") => {
            let servers = servers()?;
            if output::for_programs() {
                // A value may be a secret. Programs need only the names.
                output::print_value(&servers.iter().map(|s| json!({
                    "id": s.id, "name": s.name, "transport": s.transport, "enabled": s.enabled, "target": mcp_target(s),
                    "state": mcp_state(&crate::mcp_control::add_state(store, json!({"id": s.id}))),
                    "env": s.env.keys().collect::<Vec<_>>(), "headers": s.headers.keys().collect::<Vec<_>>(),
                })).collect::<Vec<_>>());
            } else if servers.is_empty() {
                println!("{}", output::say("No MCP servers yet. Add one with: nola mcp add"));
            } else {
                output::table(&["ID", "STATE", "ADDRESS"], &servers.iter().map(|s| vec![s.id.clone(), output::say(if s.enabled {
                    mcp_state(&crate::mcp_control::add_state(store, json!({"id": s.id})))
                } else { "off" }).to_owned(), mcp_target(s)]).collect::<Vec<_>>());
            }
        }
        Some("add") => {
            let (mut name, mut url, mut env, mut headers) = (None, None, serde_json::Map::new(), serde_json::Map::new());
            let mut rest = args[1..].iter();
            while let Some(arg) = rest.next() {
                let mut value = || rest.next().cloned().ok_or_else(|| format!("{arg} requires a value"));
                match arg.as_str() {
                    "--url" => url = Some(value()?),
                    "--env" => {
                        let pair = value()?;
                        let (key, text) = pair.split_once('=').ok_or("--env requires NAME=VALUE")?;
                        env.insert(key.trim().to_owned(), json!(text));
                    }
                    "--header" => {
                        let pair = value()?;
                        let (key, text) = pair.split_once(':').ok_or("--header requires 'Name: value'")?;
                        headers.insert(key.trim().to_owned(), json!(text.trim()));
                    }
                    other if other.starts_with('-') => return Err(format!("unknown option '{other}'. Run 'nola help mcp' for usage.")),
                    other if name.is_none() => name = Some(other.to_owned()),
                    other => return Err(format!("unexpected argument '{other}'. Put the command of the server after --.")),
                }
            }
            let name = name.ok_or("missing server name. Run 'nola help mcp' for usage.")?;
            // The id becomes part of every tool name.
            if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
                return Err("a server name may contain only letters, digits, - and _".into());
            }
            let command = command.filter(|words| !words.is_empty());
            let mut server = match (url, command) {
                (Some(url), None) if url.starts_with("http://") || url.starts_with("https://") => json!({"url": url, "headers": headers}),
                (Some(_), None) => return Err("--url requires an http:// or https:// address".into()),
                (None, Some(words)) => json!({"command": words[0], "args": words[1..], "env": env}),
                _ => return Err("give either --url <address> or -- <command>".into()),
            };
            if servers()?.iter().any(|s| s.id == name) { return Err(format!("MCP server '{name}' already exists")); }
            // The id of a removed server stays reserved.
            let mut free = (1..).map(|n| if n == 1 { name.clone() } else { format!("{name}-{n}") });
            let id = free.by_ref().take(100).find(|id| {
                servers().is_ok_and(|all| all.iter().all(|s| s.id != *id)) && store.with_write_tx(|tx| tx.mcp_deleted(id)).is_ok_and(|gone| !gone)
            }).ok_or("no free id for this name")?;
            server["name"] = json!(name);
            change("create", &id, server)?;
            if output::for_programs() { output::print_value(&json!({"ok": true, "id": id})); }
            else {
                println!("{}", output::say_with("Added {id}. New messages can use its tools.", &[("{id}", &id)]));
                // A wrong address or a missing sign-in shows here, not in the middle of a chat.
                if crate::mcp_control::check(store, suite, &id).is_ok() { print_mcp_state(&crate::mcp_control::add_state(store, json!({"id": id}))); }
            }
        }
        Some("remove") => {
            let server = find(args.get(1))?;
            change("delete_checked", &server.id, Value::Null)?;
            if output::for_programs() { output::print_value(&json!({"ok": true, "id": server.id, "removed": true})); }
            else { println!("{}", output::say_with("Removed {id}.", &[("{id}", &server.id)])); }
        }
        Some("login") => {
            let server = find(args.get(1))?;
            let stop = std::sync::atomic::AtomicBool::new(false);
            crate::mcp_control::sign_in(store, suite, &server.id, &stop, |address| eprintln!("{}\n  {address}", output::say("Open this address to sign in:")))
                .map_err(|(_, why)| why)?;
            if output::for_programs() { output::print_value(&json!({"ok": true, "id": server.id})); }
            else { println!("{}", output::say_with("Signed in to {id}.", &[("{id}", &server.id)])); }
        }
        Some("logout") => {
            let server = find(args.get(1))?;
            crate::mcp_control::sign_out(store, suite, &server.id).map_err(|(_, why)| why)?;
            if output::for_programs() { output::print_value(&json!({"ok": true, "id": server.id})); }
            else { println!("{}", output::say_with("Signed out of {id}.", &[("{id}", &server.id)])); }
        }
        Some("check") => {
            let server = find(args.get(1))?;
            crate::mcp_control::check(store, suite, &server.id).map_err(|(_, why)| why)?;
            let shown = crate::mcp_control::add_state(store, json!({"id": server.id}));
            let ready = shown["availability"] == "available";
            if output::for_programs() {
                output::print_value(&json!({"ok": ready, "id": shown["id"], "state": mcp_state(&shown), "error": shown["error"],
                    "tools": shown["tools"].as_object().map(|tools| tools.keys().collect::<Vec<_>>())}));
            } else { print_mcp_state(&shown); }
            return Ok(u8::from(!ready));
        }
        Some(other) => return Err(format!("unknown mcp subcommand '{other}' (expected list|add|remove|check|login|logout)")),
    }
    Ok(0)
}

/// What Nola needs from this computer, and what is missing.
pub(super) fn handle_doctor_cmd(store: &Store, db_path: &Path, workspace: &Path) -> Result<u8, String> {
    let mut rows: Vec<(&'static str, &'static str, String)> = Vec::new();
    rows.push(("Version", "ok", format!("{} · {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)));
    let size = fs::metadata(db_path).map_or(0, |m| m.len());
    rows.push(("Database", "ok", format!("{} · {:.1} MB", db_path.display(), size as f64 / 1e6)));

    let cfg = load_active_config(store);
    match resolve_model_route(&cfg) {
        Ok(route) => {
            rows.push(("Model", "ok", format!("{}:{}", route.connection_id, route.model)));
            if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == route.connection_id) {
                let start = Instant::now();
                let sent = crate::model_control::discovery::connection_request(conn)
                    .and_then(|(_, request)| request.timeout(std::time::Duration::from_secs(15)).send().map_err(|e| e.without_url().to_string()));
                rows.push(match sent {
                    Ok(reply) if matches!(reply.status().as_u16(), 401 | 403) =>
                        ("Connection", "fail", format!("{} · HTTP {}", conn.endpoint, reply.status().as_u16())),
                    // Some providers have no model list, but they did answer.
                    Ok(reply) => ("Connection", if reply.status().is_success() { "ok" } else { "warn" },
                        format!("{} · HTTP {} · {} ms", conn.endpoint, reply.status().as_u16(), start.elapsed().as_millis())),
                    Err(error) => ("Connection", "fail", format!("{} · {error}", conn.endpoint)),
                });
            }
        }
        Err(error) => rows.push(("Model", "fail", error)),
    }

    let git = crate::verify_runtime::run_git(workspace, &["rev-parse", "--show-toplevel"]);
    rows.push(match (find_binary_on_path("git"), git) {
        (None, _) => ("Git", "warn", output::say("not installed").to_owned()),
        (Some(_), Ok(root)) => ("Git", "ok", root.trim().to_owned()),
        (Some(_), Err(_)) => ("Git", "ok", output::say("not a repository").to_owned()),
    });
    let rules = nola_engine::project_instructions::find(workspace);
    rows.push(("Instructions", "ok", if rules.is_empty() { output::say("none").to_owned() }
        else { rules.iter().map(|file| file.path.display().to_string()).collect::<Vec<_>>().join("\n") }));
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        let (name, ready) = if cfg!(target_os = "macos") { ("Seatbelt", nola_tools::probe_seatbelt_available()) }
            else { ("bubblewrap", nola_tools::probe_bwrap_available()) };
        rows.push(("Sandbox", if ready { "ok" } else { "warn" },
            if ready { name.to_owned() } else { output::say_with("{name} does not work here. Commands run without a sandbox.", &[("{name}", name)]) }));
    }
    crate::mcp_control::check_all(store, workspace);
    for server in nola_modules::effective_mcp_servers(store, workspace).map_err(|e| e.to_string())?.into_iter().filter(|s| s.enabled) {
        let missing = server.command.as_deref().is_some_and(|command| find_binary_on_path(command).is_none());
        let seen = crate::mcp_control::add_state(store, json!({"id": server.id}));
        rows.push(match mcp_state(&seen) {
            _ if missing => ("MCP", "fail", format!("{} · {}: {}", server.id, output::say("command not found"), server.command.unwrap_or_default())),
            "connected" => ("MCP", "ok", format!("{} · {}", server.id, mcp_target(&server))),
            "needs sign-in" => ("MCP", "warn", output::say_with("This server needs a sign-in: nola mcp login {id}", &[("{id}", &server.id)])),
            state => ("MCP", "fail", format!("{} · {}: {}", server.id, output::say(state), seen["error"].as_str().unwrap_or_default())),
        });
    }

    let failed = rows.iter().any(|(_, state, _)| *state == "fail");
    if output::for_programs() {
        output::print_value(&json!({
            "ok": !failed, "checks": rows.iter().map(|(name, state, detail)| json!({"name": name.to_lowercase(), "state": state, "detail": detail})).collect::<Vec<_>>()
        }));
    } else { output::checks(&rows); }
    Ok(u8::from(failed))
}

/// Archives, renames or copies a chat the way the apps do.
pub(super) fn change_session(store: &Store, suite: &ModulesSuite, action: &str, id: &str, title: &str) -> Result<u8, String> {
    let run = |command: &str, args: Value| crate::daemon::dispatch_command(store, suite, command, &args).map_err(|(_, detail)| detail);
    crate::continuity::authorize(store, id).map_err(|(_, detail)| detail)?;
    let result = match action {
        "archive" | "unarchive" => {
            run("patch_conversation_configuration", json!({"conversation_id": id, "isArchived": action == "archive"}))?;
            json!({"ok": true, "id": id, "archived": action == "archive"})
        }
        "rename" => {
            if title.trim().is_empty() { return Err("usage: nola sessions rename <id> <title>".into()); }
            let saved = run("rename_conversation", json!({"conversation_id": id, "title": title}))?;
            json!({"ok": true, "id": id, "title": saved.str_or(&["title"], title)})
        }
        _ => {
            let copy = crate::daemon::fork_conversation(store, id, None, title).map_err(|(_, detail)| detail)?;
            json!({"ok": true, "id": copy.id, "title": copy.title, "copied_from": id})
        }
    };
    output::print_value(&result);
    Ok(0)
}

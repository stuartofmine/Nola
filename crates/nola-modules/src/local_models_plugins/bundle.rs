// SPDX-License-Identifier: AGPL-3.0-only
//! Installed declarations and grants. Never resolve credentials from a live manifest.
use super::*;
use crate::tool_policy::KV_APPLIED_CONFIG;
use nola_store::{db::StoreTx, StoreError, Vault};

const KIND: &str = "plugin_bundle";
const PAUSED: &str = "plugin_paused";
#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Bundle {
    pub settings: Vec<Value>,
    pub sources: Vec<Value>,
    pub providers: Vec<PluginModelProviderSpec>,
    pub bindings: BTreeMap<String, String>,
    pub dependencies: Vec<String>,
    pub values: BTreeMap<String, Value>,
    pub refs: BTreeMap<String, String>,
    pub revision: String,
    pub configured: bool,
}

fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}
fn valid(f: &Value, v: &Value) -> bool {
    match f["type"].as_str() {
        Some("boolean") => v.is_boolean(),
        Some("select") => v.is_string() && f["options"].as_array().is_some_and(|a| a.contains(v)),
        Some("text" | "secret") => v
            .as_str()
            .is_some_and(|s| s.len() <= 8192 && !s.contains(['\r', '\n', '\0'])),
        _ => false,
    }
}
impl Bundle {
    pub(super) fn parse(m: &Value, id: &str, root: &Path, dest: &Path) -> Result<Self, String> {
        let mut b = Self {
            revision: new_id(),
            ..Default::default()
        };
        let array = |k: &str| -> Result<Vec<Value>, String> {
            match m.get(k) {
                None => Ok(vec![]),
                Some(v) => v
                    .as_array()
                    .filter(|a| a.len() <= 128)
                    .cloned()
                    .ok_or_else(|| format!("invalid {k}")),
            }
        };
        for f in array("settings")? {
            let k = f["key"].as_str().unwrap_or_default();
            if !key(k)
                || matches!(k, "__proto__" | "constructor" | "prototype")
                || f.get("required").is_some_and(|v| !v.is_boolean())
                || f.get("label").is_some_and(|v| !v.is_string())
                || b.settings.iter().any(|x| x["key"] == k)
                || !matches!(
                    f["type"].as_str(),
                    Some("text" | "secret" | "boolean" | "select")
                )
                || (f["type"] == "select"
                    && !f["options"]
                        .as_array()
                        .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string)))
                || (f.get("default").is_some()
                    && (f["type"] == "secret" || !valid(&f, &f["default"])))
            {
                return Err("invalid plugin setting".into());
            }
            if let Some(v) = f.get("default") {
                b.values.insert(k.into(), v.clone());
            }
            if f["type"] == "boolean" {
                b.values.entry(k.into()).or_insert(json!(false));
            }
            b.settings.push(f);
        }
        for d in array("requires")? {
            let dep = d
                .as_str()
                .filter(|s| key(s) && *s != id)
                .ok_or("invalid plugin dependency")?;
            b.dependencies.push(dep.into());
        }
        let mut errors = vec![];
        b.providers = parse_plugin_model_providers(m, id, &mut errors);
        if !errors.is_empty() {
            return Err(errors.join(", "));
        }
        for (p, raw) in b.providers.iter().zip(array("providers")?) {
            if raw.get("api_key").is_some() || raw.get("apiKey").is_some() {
                return Err("use api_key_setting".into());
            }
            if let Some(k) = raw.get("api_key_setting") {
                let k = k
                    .as_str()
                    .filter(|k| {
                        b.settings
                            .iter()
                            .any(|f| f["key"] == *k && f["type"] == "secret")
                    })
                    .ok_or("invalid api_key_setting")?;
                if p.api_key_env.is_some() {
                    return Err("ambiguous plugin credentials".into());
                }
                if let Some(field) = b.settings.iter_mut().find(|f| f["key"] == k) {
                    field["required"] = json!(true);
                }
                b.bindings.insert(p.id.clone(), k.into());
            }
        }
        for s in array("data_sources")? {
            let sid = s["id"]
                .as_str()
                .filter(|s| key(s))
                .ok_or("invalid data source id")?;
            let full = format!("plugin:{id}:{sid}");
            if b.sources.iter().any(|v| v["id"] == full) {
                return Err("duplicate data source".into());
            }
            let loc = s["location"].as_str().ok_or("missing source location")?;
            let location = match s["kind"].as_str() {
                Some("localFile" | "local_file") => {
                    let rel =
                        validate_plugin_entry_rel(root, loc.trim_start_matches("${PLUGIN_ROOT}/"))?;
                    if !root.join(&rel).is_file() {
                        return Err("invalid packaged file".into());
                    }
                    dest.join(rel).display().to_string()
                }
                Some("http" | "rss")
                    if Url::parse(loc).is_ok_and(|u| {
                        u.scheme() == "https" && u.username().is_empty() && u.password().is_none()
                    }) =>
                {
                    loc.into()
                }
                _ => return Err("unsupported plugin source".into()),
            };
            let local = matches!(s["kind"].as_str(), Some("localFile" | "local_file"));
            let kind = if local {
                "local_file"
            } else {
                s["kind"].as_str().unwrap()
            };
            b.sources.push(json!({
                "id":full,"plugin_id":id,"name":s["name"].as_str().unwrap_or(sid),
                "kind":kind,"location":location,
                "configuration":{"connector_id":kind,"location_kind":if local{"local_path"}else{"http_url"},
                    "location":location,"parameters":{},"secret_references":[]},
                "access_policy":"conversationOptIn","revision":1,"lifecycle":"draft",
                "validation":{"status":"not_validated"},"created_at_ms":now_ms(),"updated_at_ms":now_ms()
            }));
        }
        Ok(b)
    }
    pub(super) fn validate_servers(&self, servers: &[McpServerConfig]) -> Result<(), String> {
        for s in servers {
            for v in s.env.values().chain(s.headers.values()) {
                if let Some((_, r)) = v.split_once("${settings.") {
                    let k = r.strip_suffix('}').ok_or("invalid setting reference")?;
                    if !self.settings.iter().any(|f| f["key"] == k) {
                        return Err("unknown MCP setting".into());
                    }
                }
            }
        }
        Ok(())
    }
    pub fn load(store: &Store, id: &str) -> Result<Self, String> {
        store
            .get_module_record(KIND, id)
            .map_err(|e| e.to_string())?
            .ok_or("plugin_not_registered".into())
    }
    pub fn view(&self, store: &Store, id: &str) -> Value {
        let servers = store
            .get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, id)
            .ok()
            .flatten()
            .into_iter()
            .flat_map(|tools| tools.servers)
            .map(|s| json!({"name":s.name,"target":s.url.or(s.command).unwrap_or_default()}))
            .collect::<Vec<_>>();
        json!({"revision":self.revision,"settings":self.settings,"values":self.values,"configured":self.configured,
            "mcp_servers":servers,"stored":self.refs.keys().collect::<Vec<_>>(),"providers":self.providers,"data_sources":self.sources,"requires":self.dependencies})
    }
    pub fn apply(&mut self, input: &Value) -> Result<(), String> {
        if input["revision"] != self.revision {
            return Err("revision_conflict".into());
        }
        let fields = input["values"].as_object().ok_or("invalid settings")?;
        if fields
            .keys()
            .any(|k| !self.settings.iter().any(|f| f["key"] == *k))
        {
            return Err("unknown setting".into());
        }
        for f in &self.settings {
            let k = f["key"].as_str().unwrap();
            if let Some(v) = fields.get(k) {
                if !valid(f, v) {
                    return Err(format!("invalid setting {k}"));
                }
                if f["type"] == "secret" {
                    if !v.as_str().unwrap().is_empty() {
                        self.refs
                            .insert(k.into(), format!("plugin_setting:{}", new_id()));
                    }
                } else {
                    self.values.insert(k.into(), v.clone());
                }
            }
            if (f["required"] == true || self.bindings.values().any(|x| x == k))
                && !self.refs.contains_key(k)
                && !self
                    .values
                    .get(k)
                    .is_some_and(|v| !v.as_str().is_some_and(|s| s.trim().is_empty()))
            {
                return Err(format!("missing setting {k}"));
            }
        }
        for s in &mut self.sources {
            let result = crate::data_sources::test_data_source_connection(s);
            if result["ok"] != true {
                return Err(result["error"]
                    .as_str()
                    .unwrap_or("source_validation_failed")
                    .into());
            }
            s["lifecycle"] = json!("ready");
            s["validation"] = json!({"status":"verified"});
        }
        self.configured = true;
        self.revision = new_id();
        Ok(())
    }
    pub fn commit(
        &self,
        store: &Store,
        id: &str,
        previous: &Self,
        models: &[(Value, Value, Value)],
        initial_config: Option<Value>,
        vault: &Vault,
        input: &Value,
    ) -> Result<(), String> {
        let fresh: Vec<_> = self
            .refs
            .iter()
            .filter(|(k, v)| previous.refs.get(*k) != Some(*v))
            .collect();
        let result = (|| {
            for (key, reference) in &self.refs {
                if previous.refs.get(key) == Some(reference)
                    && vault.get_secret(reference)?.is_none()
                {
                    return Err(StoreError::Conflict("plugin_configuration_required".into()));
                }
            }
            for (k, r) in &fresh {
                vault.set_secret(r, input["values"][*k].as_str().unwrap())?;
            }
            store.with_write_tx(|tx| {
                if !tx
                    .get_module_record::<PluginRecord>(KIND_PLUGIN, id)?
                    .is_some_and(|r| r.enabled)
                    || !tx
                        .get_module_record::<Self>(KIND, id)?
                        .is_some_and(|b| b.revision == previous.revision)
                {
                    return Err(StoreError::Conflict("revision_conflict".into()));
                }
                for s in &self.sources {
                    let sid = s["id"].as_str().unwrap();
                    let mut source = s.clone();
                    if let Some(old) = tx.get_module_record::<Value>("data_source", sid)? {
                        if old["plugin_id"] != id {
                            return Err(StoreError::Conflict(sid.into()));
                        }
                        if old["location"] == s["location"] && old["lifecycle"] == "ready" {
                            continue;
                        }
                        let revision = old["revision"].as_u64().unwrap_or(1);
                        if revision >= i64::MAX as u64 {
                            return Err(StoreError::Conflict("revision_conflict".into()));
                        }
                        source["revision"] = json!(revision + 1);
                    }
                    tx.put_module_record("data_source", sid, &source)?;
                }
                if !models.is_empty() {
                    let mut cfg = tx
                        .get_kv(KV_APPLIED_CONFIG)?
                        .or(initial_config)
                        .ok_or_else(|| StoreError::Conflict("revision_conflict".into()))?;
                    if !cfg.is_object()
                        || !cfg["llm"].is_null() && !cfg["llm"].is_object()
                        || !cfg["connection_extras"].is_null()
                            && !cfg["connection_extras"].is_object()
                    {
                        return Err(StoreError::Conflict("invalid_config".into()));
                    }
                    for (conn, extra, record) in models {
                        let cid = conn["id"].as_str().unwrap();
                        if cfg["llm"]["connections"].is_null() {
                            cfg["llm"]["connections"] = json!([]);
                        }
                        let list = cfg["llm"]["connections"]
                            .as_array_mut()
                            .ok_or(StoreError::Conflict("invalid_config".into()))?;
                        list.retain(|c| c["id"] != cid);
                        list.push(conn.clone());
                        cfg["connection_extras"][cid] = extra.clone();
                        tx.put_module_record("model_connection", cid, record)?;
                    }
                    tx.set_kv(KV_APPLIED_CONFIG, &cfg)?;
                }
                tx.put_module_record(KIND, id, self)
            })
        })();
        let retired = if result.is_err() {
            fresh.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>()
        } else {
            previous
                .refs
                .values()
                .filter(|v| !self.refs.values().any(|x| x == *v))
                .map(String::as_str)
                .collect()
        };
        if !retired.is_empty() {
            vault.delete_secrets(retired).map_err(|e| e.to_string())?;
        }
        result.map_err(|e| e.to_string())
    }
}
fn check(tx: &StoreTx<'_>, id: &str, b: &Bundle, enable: bool) -> Result<(), StoreError> {
    if enable {
        let mut pending = b.dependencies.clone();
        let mut visited = std::collections::HashSet::new();
        while let Some(dep) = pending.pop() {
            if !visited.insert(dep.clone()) {
                continue;
            }
            if dep == id
                || !tx
                    .get_module_record::<PluginRecord>(KIND_PLUGIN, &dep)?
                    .is_some_and(|r| r.enabled)
            {
                return Err(StoreError::Conflict(format!("plugin_dependency:{dep}")));
            }
            if let Some(next) = tx.get_module_record::<Bundle>(KIND, &dep)? {
                pending.extend(next.dependencies);
            }
        }
    } else {
        for other in tx.list_module_record_ids(KIND)? {
            if tx
                .get_module_record::<Bundle>(KIND, &other)?
                .is_some_and(|d| d.dependencies.iter().any(|x| x == id))
                && tx
                    .get_module_record::<PluginRecord>(KIND_PLUGIN, &other)?
                    .is_some_and(|r| r.enabled)
            {
                return Err(StoreError::Conflict(format!("plugin_required_by:{other}")));
            }
        }
    }
    Ok(())
}
pub(super) fn preflight(store: &Store, id: &str, b: &Bundle) -> Result<(), String> {
    store
        .with_write_tx(|tx| check(tx, id, b, true))
        .map_err(|e| e.to_string())
}
fn transition(tx: &StoreTx<'_>, id: &str, enabled: bool, discard: bool) -> Result<(), StoreError> {
    let prefix = format!("plugin:{id}:");
    let mut cfg = tx.get_kv(KV_APPLIED_CONFIG)?.unwrap_or(json!({}));
    let mut paused = tx
        .get_module_record::<Vec<Value>>(PAUSED, id)?
        .unwrap_or_default();
    let mut changed = false;
    if enabled {
        if !paused.is_empty()
            && (!cfg.is_object()
                || !cfg["llm"].is_null() && !cfg["llm"].is_object()
                || !cfg["connection_extras"].is_null() && !cfg["connection_extras"].is_object())
        {
            return Err(StoreError::Conflict("invalid_config".into()));
        }
        for row in paused.drain(..) {
            let cid = row["conn"]["id"].as_str().unwrap();
            if cfg["llm"]["connections"].is_null() {
                cfg["llm"]["connections"] = json!([])
            }
            let list = cfg["llm"]["connections"]
                .as_array_mut()
                .ok_or(StoreError::Conflict("invalid_config".into()))?;
            if list.iter().any(|v| v["id"] == cid) {
                return Err(StoreError::Conflict(cid.into()));
            }
            list.push(row["conn"].clone());
            if !row["extra"].is_null() {
                cfg["connection_extras"][cid] = row["extra"].clone();
            }
            if !row["record"].is_null() {
                tx.put_module_record("model_connection", cid, &row["record"])?;
            }
            changed = true;
        }
    } else if let Some(list) = cfg["llm"]["connections"].as_array_mut() {
        let mut removed = vec![];
        list.retain(|c| {
            if c["id"].as_str().is_some_and(|k| k.starts_with(&prefix)) {
                removed.push(c.clone());
                false
            } else {
                true
            }
        });
        for conn in removed {
            let cid = conn["id"].as_str().unwrap();
            let extra = cfg["connection_extras"]
                .as_object_mut()
                .and_then(|o| o.remove(cid));
            let record = tx.get_module_record::<Value>("model_connection", cid)?;
            paused.push(json!({"conn":conn,"extra":extra,"record":record}));
            tx.delete_module_record("model_connection", cid)?;
            changed = true;
        }
    }
    if changed {
        tx.set_kv(KV_APPLIED_CONFIG, &cfg)?;
    }
    if paused.is_empty() || discard {
        tx.delete_module_record(PAUSED, id)?;
    } else {
        tx.put_module_record(PAUSED, id, &paused)?;
    }
    if let Some(bundle) = tx.get_module_record::<Bundle>(KIND, id)? {
        for source in &bundle.sources {
            let sid = source["id"].as_str().unwrap();
            if let Some(mut s) = tx.get_module_record::<Value>("data_source", sid)? {
                if s["plugin_id"] != id {
                    continue;
                }
                if discard {
                    crate::data_sources::delete_source_record(tx, sid, &s)?;
                } else if enabled && s["plugin_paused"] == true
                    || !enabled && s["deleted_at_ms"].is_null()
                {
                    s["plugin_paused"] = json!(!enabled);
                    s["deleted_at_ms"] = if enabled {
                        Value::Null
                    } else {
                        json!(now_ms())
                    };
                    s["revision"] = json!(s["revision"].as_u64().unwrap_or(1) + 1);
                    tx.put_module_record("data_source", sid, &s)?;
                }
            }
        }
    }
    Ok(())
}
pub fn set_enabled(tx: &StoreTx<'_>, rec: &PluginRecord) -> Result<(), StoreError> {
    let bundle = tx
        .get_module_record::<Bundle>(KIND, &rec.id)?
        .unwrap_or_default();
    check(tx, &rec.id, &bundle, rec.enabled)?;
    transition(tx, &rec.id, rec.enabled, false)?;
    tx.put_module_record(KIND_PLUGIN, &rec.id, rec)
}
pub(super) fn install(
    tx: &StoreTx<'_>,
    rec: &PluginRecord,
    tools: &InstalledPluginTools,
    b: &Bundle,
) -> Result<Vec<String>, StoreError> {
    let id = &rec.id;
    check(tx, id, b, rec.enabled)?;
    if tx
        .get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, id)?
        .is_some_and(|x| x.bundle == tools.bundle)
        && tx.get_module_record::<Bundle>(KIND, id)?.is_some()
    {
        return Ok(vec![]);
    }
    let retired = if tx
        .get_module_record::<PluginRecord>(KIND_PLUGIN, id)?
        .is_some()
    {
        discard(tx, id)?
    } else {
        let prefix = format!("plugin:{id}:");
        if tx
            .list_module_record_ids("model_connection")?
            .iter()
            .any(|k| k.starts_with(&prefix))
            || tx.get_kv(KV_APPLIED_CONFIG)?.is_some_and(|cfg| {
                cfg["llm"]["connections"].as_array().is_some_and(|list| {
                    list.iter()
                        .any(|c| c["id"].as_str().is_some_and(|s| s.starts_with(&prefix)))
                })
            })
        {
            return Err(StoreError::Conflict(prefix));
        }
        vec![]
    };
    tx.put_module_record(KIND, id, b)?;
    Ok(retired)
}
pub(super) fn discard(tx: &StoreTx<'_>, id: &str) -> Result<Vec<String>, StoreError> {
    if tx
        .get_module_record::<PluginRecord>(KIND_PLUGIN, id)?
        .is_none()
    {
        return Ok(vec![]);
    }
    transition(tx, id, false, true)?;
    let b = tx
        .get_module_record::<Bundle>(KIND, id)?
        .unwrap_or_default();
    tx.delete_module_record(KIND, id)?;
    Ok(b.refs.into_values().collect())
}
pub(super) fn revoke(store: &Store, refs: Vec<String>) -> Result<(), StoreError> {
    if !refs.is_empty() {
        if let Some(path) = store
            .get_kv("nola_vault_path")?
            .and_then(|x| x.as_str().map(PathBuf::from))
        {
            Vault::open_shared(&path)?.delete_secrets(refs.iter().map(String::as_str))?;
        }
    }
    Ok(())
}
pub(super) fn check_remove(tx: &StoreTx<'_>, id: &str) -> Result<(), StoreError> {
    check(tx, id, &Bundle::default(), false)
}

// Resolve only the installed server snapshot at the execution boundary.
// A caller-supplied endpoint or environment must never receive another plugin's grant.
pub fn resolve_server(
    store: &Store,
    server: &mut McpServerConfig,
    vault: impl FnOnce() -> Result<Arc<Vault>, String>,
) -> Result<(), String> {
    let Some((id, _)) = server
        .id
        .strip_prefix("plugin:")
        .and_then(|s| s.split_once(':'))
    else {
        return Ok(());
    };
    if !server
        .env
        .values()
        .chain(server.headers.values())
        .any(|v| v.contains("${settings."))
    {
        return Ok(());
    }
    let tools = store
        .get_module_record::<InstalledPluginTools>(KIND_PLUGIN_TOOLS, id)
        .map_err(|e| e.to_string())?
        .ok_or("plugin_not_registered")?;
    if !tools.servers.contains(server)
        || !store
            .get_module_record::<PluginRecord>(KIND_PLUGIN, id)
            .map_err(|e| e.to_string())?
            .is_some_and(|r| r.enabled)
    {
        return Err("plugin_scope_mismatch".into());
    }
    let b = Bundle::load(store, id)?;
    if !b.configured {
        return Err("plugin_configuration_required".into());
    }
    let vault = vault()?;
    for v in server.env.values_mut().chain(server.headers.values_mut()) {
        let Some((prefix, k)) = v.split_once("${settings.") else {
            continue;
        };
        let k = k.strip_suffix('}').ok_or("invalid setting reference")?;
        let value = if let Some(r) = b.refs.get(k) {
            vault
                .get_secret(r)
                .map_err(|e| e.to_string())?
                .ok_or("missing credential")?
        } else {
            let x = b.values.get(k).ok_or("missing setting")?;
            x.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| x.to_string())
        };
        *v = format!("{prefix}{value}");
    }
    Ok(())
}

pub(super) struct Staging {
    dest: PathBuf,
    backup: PathBuf,
    pub digest: String,
    committed: bool,
}
impl Staging {
    pub fn new(src: &Path, dest: &Path) -> Result<Self, String> {
        let temp = dest.with_file_name(format!(".install-{}", new_id()));
        let backup = dest.with_file_name(format!(".previous-{}", new_id()));
        if dest.is_symlink() || dest.exists() && !dest.is_dir() {
            return Err("unsafe plugin directory".into());
        }
        let result = (|| {
            let (_, digest) = stage_plugin_directory(src, &temp)?;
            if dest.exists() {
                fs::rename(dest, &backup).map_err(|e| e.to_string())?;
            }
            if let Err(e) = fs::rename(&temp, dest) {
                let _ = fs::rename(&backup, dest);
                return Err(e.to_string());
            }
            Ok(Self {
                dest: dest.into(),
                backup,
                digest,
                committed: false,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(temp);
        }
        result
    }
    pub fn commit(&mut self) {
        self.committed = true;
        let _ = fs::remove_dir_all(&self.backup);
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.dest);
            let _ = fs::rename(&self.backup, &self.dest);
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! One explicitly confirmed generation against an existing catalog entry.
use super::endpoint::{resolve, Scope};
use crate::json_args::JsonValueExt;
use nola_store::Store;
use serde_json::{json, Value};

// Shared public evidence identifies the route and credential revision, never key material.
pub(crate) fn binding(store: &Store, id: &str, endpoint: &str, protocol: &str, authenticated: bool) -> String {
    let revision = super::remote::credential_revision(store, id);
    nola_types::sha256_hex(json!([id, endpoint, crate::model_catalog::wire_protocol(protocol),
        revision, authenticated]).to_string().as_bytes())
}

pub(crate) struct Target<'a> {
    pub id: &'a str,
    pub model: &'a str,
    pub protocol: &'a str,
    pub endpoint: &'a str,
    pub revision: i64,
    pub account: Option<&'a str>,
}

impl<'a> Target<'a> {
    pub fn from_snapshot(body: &'a Value, snapshot: &'a Value) -> Result<Self, &'static str> {
        let doc = &snapshot["document"];
        let conn = &doc["connection"];
        let (Some(id), Some(model), Some(protocol), Some(endpoint), Some(revision)) = (
            conn.str_non_empty(&["id"]), body.str_non_empty(&["model_id"]),
            body.str_non_empty(&["protocol"]), conn.str_non_empty(&["base_url"]),
            snapshot["revision"].as_i64(),
        ) else { return Err("missing_probe_target") };
        if conn["enabled"] != true || body["connection_id"] != id || body["expected_revision"] != revision
            || body.get("endpoint").is_some() || body.get("base_url").is_some()
        {
            return Err("invalid_probe_confirmation");
        }
        if !doc["catalog"].arr_any(&["models"]).is_some_and(|items| items.iter().any(|m|
            m["model_id"] == model && m["protocol"] == protocol))
        {
            return Err("model_not_found");
        }
        Ok(Self { id, model, protocol, endpoint, revision, account: conn["account_id"].as_str() })
    }

    pub fn run(&self, store: &Store, body: &Value, secret: &str)
        -> Result<Option<Value>, (&'static str, Option<u16>)>
    {
        let binding = binding(store, self.id, self.endpoint, self.protocol, !secret.is_empty());
        if secret.is_empty() && !crate::model_control::endpoint::is_local_or_lan_url(self.endpoint) {
            return Err(("missing_credential", None));
        }
        let request = body.str_non_empty(&["request_id"]).ok_or(("missing_probe_target", None))?;
        if request.len() > 128 || body["acknowledge_possible_charges"] != true
            || body["max_requests"] != 1 || body["account_id"] != json!(self.account)
            || (self.account.is_none() && !body["account_revision"].is_null())
            || body["credential_binding"] != binding
        {
            return Err(("invalid_probe_confirmation", None));
        }
        let (url, addrs) = resolve(self.endpoint, Scope::ConfiguredModel)
            .map_err(|_| ("blocked_endpoint", None))?;
        let claim = format!("model_probe_request:{request}");
        match store.set_kv_cas_json_revision(&claim, &json!({"revision":1}), None) {
            Ok(true) => (),
            Ok(false) => return Err(("rejected_duplicate_probe", None)),
            Err(_) => return Err(("storage_error", None)),
        }
        let client = nola_llm::LlmClient::new_pinned(15, url.host_str().unwrap_or_default(), &addrs);
        client.and_then(|client| crate::model_catalog::perform_text_generation_probe(
            client, self.id, self.endpoint, self.protocol, self.model, secret,
        )).map_err(|err| ("text_generation_probe_failed", match err {
            nola_llm::LlmError::Status {status, ..} => Some(status),
            _ => None,
        }))?;
        let ts = nola_types::now_ms();
        let evidence = json!({"text_generation":true, "credential_binding":binding,
            "account_revision":body["account_revision"],"observed_at_ms":ts,"requests_sent":1});
        crate::model_catalog::save_assessment(
            store, self.id, self.model, self.protocol, "evidence", evidence, ts, Some(self.revision),
        ).map_err(|(code, _)| (code, None))
    }
}

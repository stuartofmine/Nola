// SPDX-License-Identifier: Apache-2.0
//! Shared unit-test fixtures and helpers for `nola-app`.

use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::{ModelCapabilities, ModelProtocol, ModelRouteConfig};
use tempfile::TempDir;

use crate::config::ModelEntry;

pub(crate) struct TestAppEnv {
    pub(crate) dir: TempDir,
    pub(crate) store: Store,
    pub(crate) suite: ModulesSuite,
}

impl TestAppEnv {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
        Self { dir, store, suite }
    }
}

pub(crate) fn test_model_entry(id: &str, context_window: Option<usize>) -> ModelEntry {
    ModelEntry {
        id: id.into(),
        context_window,
        compact_threshold_tokens: None,
        max_output_tokens: None,
        temperature: None,
        top_p: None,
        top_k: None,
        reasoning_effort: None,
        capabilities: None,
    }
}

pub(crate) fn test_route(conn: &str, model: &str) -> ModelRouteConfig {
    ModelRouteConfig {
        connection_id: conn.into(),
        model: model.into(),
        protocol: ModelProtocol::OpenAiChat,
        endpoint: "http://127.0.0.1:1/v1".into(),
        api_key: String::new(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
    }
}

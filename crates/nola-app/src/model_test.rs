// SPDX-License-Identifier: AGPL-3.0-only
//! "Test this model" for the phones: one question to one model, outside any chat.
//!
//! The app names the model and sends the question. Address, limits, sampling, thinking and the words that
//! the person wrote for this model are the same as in a chat, or a test that passes would prove nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use nola_llm::{CallParams, LlmClient, LlmError};
use nola_types::{
    FrozenSystemBlock, GenerationParams, HistoryMessage, ModelRouteConfig, ModelStreamDelta, StructuredModelRequest, ToolChoice, ToolSchema,
};
use serde_json::{json, Value};

use crate::json_args::JsonValueExt;
use crate::tui::i18n::TuiLocale;

/// The answer while it grows. Dropping it ends the request.
pub struct ModelTest {
    events: mpsc::Receiver<Value>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ModelTest {
    /// Takes `{profile_id, profile_revision, api_key, question, locale}`.
    pub fn start(asked: &Value, store: &nola_store::Store) -> Result<Self, String> {
        let locale = TuiLocale::from_env_or_override(asked.str_any(&["locale"]), None);
        let (route, request) = request(asked, store).map_err(|reason| crate::reasons::explain(&reason, locale))?;
        let client = crate::config::shared_llm_client(180).map_err(|e| e.to_string())?.with_chat_limit_scope(store.instance_id());
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let (send, events) = mpsc::channel();
        let worker = std::thread::Builder::new().name("nola-model-test".into())
            .spawn(move || run(&client, &route, &request, locale, stop, &send)).map_err(|e| e.to_string())?;
        Ok(Self { events, cancel, worker: Some(worker) })
    }

    /// The next event: `text_delta`, `stream_reset`, `completed`, `error`, or `idle` if nothing came in time.
    pub fn poll(&self, wait_ms: u32) -> Value {
        match self.events.recv_timeout(Duration::from_millis(u64::from(wait_ms).min(30_000))) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => json!({"kind": "idle"}),
            Err(mpsc::RecvTimeoutError::Disconnected) => json!({"kind": "eof"}),
        }
    }

    pub fn cancel(&self) { self.cancel.store(true, Ordering::SeqCst); }
}

impl Drop for ModelTest {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn request(asked: &Value, store: &nola_store::Store) -> Result<(ModelRouteConfig, StructuredModelRequest), String> {
    let asked = asked.as_object().ok_or("invalid request")?;
    let question = asked.str_non_empty(&["question"]).ok_or("missing question")?;
    let route = crate::conversation_model::client_route(store, &crate::config::load_active_config(store), None, asked)?;
    let only_chat = route.receives_only_chat_text();
    let words = asked.str_any(&["profile_id"]).and_then(|id| crate::conversation_model::model_words(store, id)).filter(|_| !only_chat);
    // Some models accept a plain question and refuse the same one once tools are offered, as every chat does.
    let tools = if route.capabilities.tool_calls && !only_chat {
        vec![ToolSchema {
            name: "nola_connection_check".into(), description: "Connection check. Never call this function.".into(),
            parameters: json!({"type": "object", "properties": {}, "additionalProperties": false}),
        }]
    } else { Vec::new() };
    let request = StructuredModelRequest {
        frozen_system_prefix: words.map(|text| FrozenSystemBlock { id: "custom_instructions".into(), text }).into_iter().collect(),
        prefix_stable_tools: tools,
        history: vec![HistoryMessage::User { content: question.to_owned(), media: Vec::new() }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: route.max_output_tokens.unwrap_or(16_384),
        json_schema: None,
    };
    Ok((route, request))
}

fn run(
    client: &LlmClient, route: &ModelRouteConfig, request: &StructuredModelRequest, locale: TuiLocale, cancel: Arc<AtomicBool>, send: &mpsc::Sender<Value>,
) {
    let again = send.clone();
    let params = CallParams {
        generation: GenerationParams {
            tool_choice: (!request.prefix_stable_tools.is_empty()).then_some(ToolChoice::Disabled), ..Default::default()
        },
        cancel: Some(cancel),
        on_stream_reset: Some(Arc::new(move || { let _ = again.send(json!({"kind": "stream_reset"})); })),
        ..Default::default()
    };
    let answer = client.complete_with_call_params(route, request, &params, true, &mut |delta| {
        if let ModelStreamDelta::Text(text) = delta {
            if !text.is_empty() { let _ = send.send(json!({"kind": "text_delta", "text": text})); }
        }
    });
    let _ = send.send(match answer {
        Ok(answer) => json!({"kind": "completed", "content": answer.content}),
        Err(LlmError::Cancelled) => return,
        Err(error) => json!({"kind": "error", "message": crate::reasons::told(&error, locale).user_message}),
    });
}

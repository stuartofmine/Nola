//! Splits what a model writes into the words and the interfaces of its reply.
//! Every way to run a turn uses it, so they all save and show the same.
use nola_engine::{runtime::ConversationRuntime, AgentEvent};
use nola_modules::{
    a2ui::{delete_ui_surface, render_ui_surface_for_owner, UiSnapshot, UiSurfaceOwner},
    intelligent_ui::{StreamingUiCompiler, StreamingUiOutput},
};
use nola_store::Store;
use serde_json::Value;

pub(crate) enum Written<'a> {
    Words(&'a AgentEvent),
    /// The interface, and the same as it is saved with the reply.
    Interface(&'a UiSnapshot, &'a Value),
}

pub(crate) struct ReplyWriter<'a> {
    store: &'a Store,
    runtime: &'a ConversationRuntime,
    owner: UiSurfaceOwner,
    prefix: String,
    /// None when the client cannot show interfaces.
    compiler: Option<StreamingUiCompiler>,
    words: String,
    /// How much of the words a retry keeps.
    kept: usize,
}

impl<'a> ReplyWriter<'a> {
    pub(crate) fn new(
        store: &'a Store, runtime: &'a ConversationRuntime,
        conversation: &str, run: &str, message: &str, interfaces: bool,
    ) -> Self {
        let owner = UiSurfaceOwner {
            authority_id: crate::web_api::ensure_source_store_epoch(store), conversation_id: conversation.into(),
            participant_id: "assistant".into(), context_id: "conversation".into(),
            originating_run_id: run.into(), message_id: message.into(), part_id: String::new(),
        };
        let short: String = run.trim_start_matches("run-").chars().filter(char::is_ascii_alphanumeric).take(12).collect();
        let prefix = format!("ui_{short}");
        let compiler = interfaces.then(|| StreamingUiCompiler::with_surface_prefix(prefix.clone()));
        Self { store, runtime, owner, prefix, compiler, words: String::new(), kept: 0 }
    }

    /// Takes in what the model wrote. The event that comes back has not been shown yet.
    pub(crate) fn take(&mut self, mut event: AgentEvent, show: &mut dyn FnMut(Written)) -> Option<AgentEvent> {
        match &mut event {
            AgentEvent::StreamReset => {
                if self.compiler.is_some() { self.compiler = Some(StreamingUiCompiler::with_surface_prefix(self.prefix.clone())); }
                self.words.truncate(self.kept.min(self.words.len()));
            }
            AgentEvent::TextDelta { delta } => {
                let Some(compiler) = self.compiler.as_mut() else { self.words.push_str(delta); return Some(event) };
                let out = compiler.push_delta(delta);
                self.show(out, show);
                return None;
            }
            AgentEvent::ToolStarted { .. } => {
                self.finish(show);
                self.kept = self.words.len();
            }
            AgentEvent::TurnCompleted { final_text, .. } => {
                // Some providers only send the whole text at the end.
                if let Some(compiler) = self.compiler.as_mut().filter(|c| {
                    self.words.is_empty() && c.surface_count() == 0 && c.active_surface_id().is_none() && !final_text.is_empty()
                }) {
                    let out = compiler.push_delta(final_text);
                    self.show(out, show);
                }
                self.finish(show);
                *final_text = self.text(final_text).to_owned();
            }
            _ => {}
        }
        Some(event)
    }

    /// Shows what was still held back.
    pub(crate) fn finish(&mut self, show: &mut dyn FnMut(Written)) {
        if let Some(out) = self.compiler.as_mut().map(StreamingUiCompiler::finish) { self.show(out, show); }
    }

    /// The reply without the source of its interfaces.
    pub(crate) fn text<'t>(&'t self, whole: &'t str) -> &'t str {
        let own = self.compiler.as_ref().is_some_and(|c| c.surface_count() > 0 || !self.words.is_empty());
        if own { &self.words } else { whole }
    }

    fn show(&mut self, out: StreamingUiOutput, show: &mut dyn FnMut(Written)) {
        let conversation = &self.owner.conversation_id;
        if !out.visible_text_delta.is_empty() {
            self.words.push_str(&out.visible_text_delta);
            let words = AgentEvent::TextDelta { delta: out.visible_text_delta };
            self.runtime.apply_event(conversation, &words);
            show(Written::Words(&words));
        }
        for update in out.updates {
            let drawn = if update.is_delete { delete_ui_surface(self.store, conversation, &update.surface_id) }
                else { render_ui_surface_for_owner(self.store, self.owner.clone(), &update.spec) };
            let Ok(Some(snapshot)) = drawn else { continue };
            let Ok(saved) = serde_json::to_value(&snapshot) else { continue };
            if let Some(placed) = self.runtime.record_ui_surface(conversation, saved) { show(Written::Interface(&snapshot, &placed)); }
        }
    }
}

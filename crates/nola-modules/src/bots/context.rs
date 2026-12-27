// SPDX-License-Identifier: AGPL-3.0-only
//! Bot document loading and budgeted rendering, shared by all execution backends.
use super::{
    initial_soul_md, memory, read_bot_doc, BotDocKind, BotRecord, BotWorkspaceDocs, BOT_DOC_AGENTS,
    BOT_DOC_MEMORY, BOT_DOC_SOUL,
};
use nola_engine::bot_context::BotPrompt;
use serde::Serialize;
use std::path::Path;

fn load_docs(
    mut read: impl FnMut(BotDocKind) -> Result<String, String>,
) -> Result<BotWorkspaceDocs, String> {
    Ok(BotWorkspaceDocs {
        soul_md: read(BotDocKind::Soul)?,
        agents_md: read(BotDocKind::Agents)?,
        memory_md: read(BotDocKind::Memory)?,
    })
}

pub fn read_bot_workspace_docs(workspace: &Path) -> BotWorkspaceDocs {
    load_docs(|kind| Ok(read_bot_doc(workspace, kind).unwrap_or_default())).unwrap_or_default()
}

pub fn try_read_bot_workspace_docs(workspace: &Path) -> Result<BotWorkspaceDocs, String> {
    load_docs(|kind| read_bot_doc(workspace, kind))
}

/// The inspector gets the same stable blocks and selected notes as the model.
#[derive(Serialize)]
pub struct BotContext {
    pub text: String,
    pub estimated_tokens: usize,
    pub memory_tokens: usize,
    pub memory_budget: usize,
    pub truncated: Vec<&'static str>,
    pub unreadable: Vec<&'static str>,
    #[serde(skip)]
    pub prompt: BotPrompt,
}

pub fn prepare_visible_context<'a>(
    bot: &BotRecord,
    prompt: &str,
    visible: impl Iterator<Item = &'a str>,
    allow_memory: bool,
) -> BotContext {
    let workspace = Path::new(&bot.workspace_path);
    let mut unreadable = Vec::new();
    let docs = load_docs(|kind| {
        if kind == BotDocKind::Memory && !allow_memory {
            return Ok(String::new());
        }
        match read_bot_doc(workspace, kind) {
            Ok(s) if !s.is_empty() || workspace.join(kind.filename()).is_file() => Ok(s),
            _ => {
                unreadable.push(kind.filename());
                Ok(String::new())
            }
        }
    })
    .unwrap_or_default();
    render_context(bot, &docs, prompt, visible, unreadable)
}

pub fn render_bot_context_block(bot: &BotRecord, docs: &BotWorkspaceDocs) -> String {
    render_context(bot, docs, "", std::iter::empty(), Vec::new()).text
}

fn render_context<'a>(
    bot: &BotRecord,
    docs: &BotWorkspaceDocs,
    prompt: &str,
    visible: impl Iterator<Item = &'a str>,
    unreadable: Vec<&'static str>,
) -> BotContext {
    static SOUL: memory::Cache<String> = memory::Cache::new();
    static AGENTS: memory::Cache<String> = memory::Cache::new();
    static ROLE: memory::Cache<String> = memory::Cache::new();
    let mut truncated = Vec::new();
    let mut sections = vec![format!(
        "Bot **{}**. Current responsibilities override older roles. Read full soul.md, agents.md or memory.md via bot_memory_write(action=read, doc=...) when needed. Check full rules before acting on incomplete guidance. Save durable decisions via append.",
        memory::digest(&bot.name, 32)
    )];
    let role = ROLE.get(bot.description.trim(), |s| memory::digest(s, 180));
    if role.as_str() != bot.description.trim() {
        truncated.push("description");
    }
    if !role.is_empty() {
        sections.push(format!(
            "<bot_responsibilities>\n{role}\n</bot_responsibilities>"
        ));
    }
    let soul = SOUL.get(docs.soul_md.trim(), |source| {
        // Only the exact generated scaffold duplicates the live name and role.
        let generated = source
            .strip_prefix("# Soul · ")
            .and_then(|rest| rest.split_once("\n\n## Identity\n"))
            .and_then(|(name, rest)| rest.split_once("- Role: ").map(|(_, role)| (name, role)))
            .and_then(|(name, rest)| {
                rest.split_once("\n\n## Personality & Voice")
                    .map(|(role, _)| (name, role))
            })
            .is_some_and(|(name, role)| initial_soul_md(name, role).trim() == source);
        let body = if generated {
            source.split_once("## Personality & Voice\n").unwrap().1
        } else {
            source
        };
        memory::digest(body, 250)
    });
    let agents = AGENTS.get(docs.agents_md.trim(), |s| memory::digest(s, 430));
    for (tag, file, source, summary) in [
        ("bot_soul", BOT_DOC_SOUL, &docs.soul_md, soul),
        ("bot_agents", BOT_DOC_AGENTS, &docs.agents_md, agents),
    ] {
        if summary.as_str() != source.trim() && !source.trim().ends_with(summary.as_str()) {
            truncated.push(file);
        }
        if !summary.is_empty() {
            sections.push(format!("<{tag} file=\"{file}\">\n{summary}\n</{tag}>"));
        }
    }
    let prefix = format!("<bot_context>\n{}\n</bot_context>", sections.join("\n\n"));
    let (pinned, recall, condensed) = memory::select(&docs.memory_md, prompt, visible);
    if condensed {
        truncated.push(BOT_DOC_MEMORY);
    }
    let memory_tokens =
        nola_types::estimate_text_tokens(&pinned) + nola_types::estimate_text_tokens(&recall);
    let core = if pinned.is_empty() {
        String::new()
    } else {
        format!("<bot_memory file=\"memory.md\">\n{pinned}\n</bot_memory>")
    };
    let prompt = BotPrompt {
        bot_id: bot.id.clone(),
        prefix,
        core,
        recall,
    };
    let text = prompt.text();
    BotContext {
        estimated_tokens: nola_types::estimate_text_tokens(&text),
        memory_tokens,
        memory_budget: memory::BUDGET,
        truncated,
        unreadable,
        text,
        prompt,
    }
}

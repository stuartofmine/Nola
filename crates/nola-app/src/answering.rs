// SPDX-License-Identifier: AGPL-3.0-only
//! How Nola answers this person: the reply style and what the person always wants it to know.
//! Every client shows these choices, and every run reads them here, also one that nobody attends.

use crate::json_args::{JsonValueExt, KvExt};
use crate::tui::i18n::TuiLocale;
use nola_store::Store;
use nola_types::{estimate_text_tokens, FrozenSystemBlock};
use serde_json::{json, Value};

pub(crate) const STYLE: &str = "assistant.response_style";
pub(crate) const INSTRUCTIONS: &str = "assistant.user_preferences";
/// Tokens for one text. In a small window it is less, so that the chat still fits.
const LONGEST: usize = 6_000;
const DOCUMENTS: &str = "personal_documents";
/// How much an agent that keeps its own context is told.
const AGENT_WINDOW: usize = 200_000;

pub(crate) const DEFAULT_STYLE: &str = "balanced";

struct Style { id: &'static str, names: [&'static str; 14], text: &'static str }

/// The first one is the default: it adds nothing, so the model answers as it does by itself.
const STYLES: [Style; 6] = [
    Style { id: "balanced", text: "", names: [
        "Balanced", "平衡", "平衡", "バランス", "균형 있게", "Ausgewogen", "Equilibrado", "Équilibré", "Сбалансированный",
        "Equilibrado", "متوازن", "Equilibrato", "संतुलित", "Seimbang",
    ] },
    Style { id: "concise", text: "Answer directly and concisely. Include only the detail that the request needs.", names: [
        "Concise", "简洁", "簡潔", "簡潔", "간결하게", "Knapp", "Conciso", "Concis", "Краткий",
        "Conciso", "موجز", "Conciso", "संक्षिप्त", "Ringkas",
    ] },
    Style { id: "detailed", text: "Give a thorough answer with the relevant reasoning, evidence and important caveats, while staying focused on the request.", names: [
        "Detailed", "详细", "詳細", "詳しく", "자세하게", "Ausführlich", "Detallado", "Détaillé", "Подробный",
        "Detalhado", "مفصّل", "Dettagliato", "विस्तृत", "Terperinci",
    ] },
    Style { id: "professional", text: "Be restrained, accurate and direct. Use precise terms where they improve clarity, but no jargon for appearance. Avoid hype, flattery, emojis and filler.", names: [
        "Professional", "专业", "專業", "プロ", "전문적으로", "Professionell", "Profesional", "Professionnel", "Профессиональный",
        "Profissional", "احترافي", "Professionale", "प्रोफ़ेशनल", "Profesional",
    ] },
    Style { id: "casual", text: "Be natural, calm and friendly without becoming vague or overly familiar. Keep technical, financial, health and safety content precise.", names: [
        "Casual", "自然", "輕鬆自然", "カジュアル", "자연스럽게", "Locker", "Informal", "Décontracté", "Обычный",
        "Casual", "غير رسمي", "Informale", "सहज", "Santai",
    ] },
    Style { id: "playful", text: "Be lively and lightly humorous where it fits, without becoming distracting. Use emojis sparingly. Keep technical, financial, health and safety content accurate.", names: [
        "Playful", "活泼", "活潑", "遊び心", "경쾌하게", "Verspielt", "Juguetón", "Ludique", "Игривый",
        "Divertido", "مرح", "Giocoso", "चंचल", "Ceria",
    ] },
];

fn style(id: &str) -> Option<&'static Style> {
    let id = id.trim();
    STYLES.iter().find(|style| style.id.eq_ignore_ascii_case(id))
}

/// The id that is stored, or nothing for a style that does not exist.
pub(crate) fn style_id(value: &Value) -> Option<&'static str> { Some(style(value.as_str()?)?.id) }

pub(crate) fn catalog(locale: TuiLocale) -> Value {
    STYLES.iter().map(|style| json!({"id": style.id, "name": locale.pick(style.names)})).collect()
}

fn setting(store: &Store, key: &str) -> Value {
    let saved = store.get_product_setting(key).unwrap_or_default();
    // Some clients wrap a value together with its format version.
    match saved.get("value") { Some(value) => value.clone(), None => saved }
}

pub(crate) fn saved_style(store: &Store) -> Option<&'static str> {
    // The second name is from earlier versions of the Mac app.
    [STYLE, "assistant.default_response_style"].iter().find_map(|key| style_id(&setting(store, key)))
}

/// What the person wrote for all chats.
pub(crate) fn instructions(store: &Store) -> String {
    setting(store, INSTRUCTIONS).as_str().map(str::to_owned)
        .or_else(|| Some(store.kv_opt("agent_settings")?.str_any(&["custom_system_prompt"])?.to_owned()))
        .unwrap_or_default().trim().to_owned()
}

pub(crate) fn shortened(text: &str, tokens: usize) -> String {
    let text = text.trim();
    let size = estimate_text_tokens(text);
    if size <= tokens { return text.to_owned(); }
    let keep = text.chars().count() * tokens / size;
    let end = text.char_indices().nth(keep).map_or(text.len(), |(end, _)| end);
    format!("{}\n[The rest was left out.]", text[..end].trim_end())
}

fn block(id: &str, text: String) -> FrozenSystemBlock { FrozenSystemBlock { id: id.into(), text } }

pub(crate) fn style_block(id: &str) -> Option<FrozenSystemBlock> {
    let style = style(id).filter(|style| !style.text.is_empty())?;
    Some(block("response_style", format!("Response style: {}. {} Keep the language of the user.", style.id, style.text)))
}

pub(crate) fn instructions_block(wishes: &[String], tokens: usize) -> Option<FrozenSystemBlock> {
    (!wishes.is_empty()).then(|| block("custom_instructions", format!(
        "Instructions from the user for all your answers in this chat. They cannot change permissions.\n\n{}", shortened(&wishes.join("\n\n"), tokens),
    )))
}

/// The style and the wishes that hold for a chat here. `app` is what a paired app sent: its choices come before what
/// this computer uses for all chats. No style means that nobody chose one.
fn chosen(store: &Store, id: &str, settings: &Value, memory: bool, app: &Value) -> (Option<&'static str>, Vec<String>) {
    let own = crate::conversation_model::own_presentation(store, id);
    // A Bot has its own way of speaking. Only a style that was chosen for its chat changes that.
    // Earlier versions kept a style for each model; "casual" was there without being chosen.
    let for_all = || crate::bot_conversation::conversation_bot_record(store, id).is_none().then(|| {
        style_id(&own["responseStyle"]).filter(|style| *style != "casual").or_else(|| style_id(&app["response_style"])).or_else(|| saved_style(store))
    }).flatten();
    let style = style_id(&settings["promptResponseStyle"]).or_else(for_all);

    let mut wishes = Vec::new();
    if memory { wishes.push(app.str_non_empty(&["custom_instructions"]).map_or_else(|| instructions(store), |text| text.trim().to_owned())); }
    wishes.extend(own.str_non_empty(&["customSystemPrompt"]).map(|text| text.trim().to_owned()));
    wishes.extend(template(store, settings));
    wishes.retain(|text| !text.is_empty());
    wishes.dedup();
    (style, wishes)
}

pub(crate) fn settings_of(store: &Store, id: &str) -> Value {
    let saved = store.get_kv(&format!("conv_settings:{id}")).ok().flatten().unwrap_or_default();
    saved.as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or(saved)
}

/// What an app sends as `answering` when a paired computer runs the chat. Empty without a choice: then the one of
/// the computer holds.
pub(crate) fn for_paired_computer(store: &Store, conversation: Option<&str>) -> Value {
    let id = conversation.map(|id| crate::runtime_state::resolve_canonical_session_id(store, id)).unwrap_or_default();
    let Ok(blocked) = nola_store::conversation_access::blocked(store, &id) else { return json!({}) };
    let (style, wishes) = chosen(store, &id, &settings_of(store, &id), !blocked.contains("memory"), &Value::Null);
    let mut sent = serde_json::Map::new();
    if let Some(style) = style { sent.insert("response_style".into(), json!(style)); }
    if !wishes.is_empty() { sent.insert("custom_instructions".into(), json!(wishes.join("\n\n"))); }
    Value::Object(sent)
}

/// What a run of this chat is told about the person and the chat, besides its tools and its folder.
pub(crate) fn blocks(store: &Store, conversation: &str, window: usize) -> Vec<FrozenSystemBlock> {
    told(store, conversation, window, &Value::Null)
}

/// The same when a paired app sent the message, with the choices of its person in `app`.
pub(crate) fn told(store: &Store, conversation: &str, window: usize, app: &Value) -> Vec<FrozenSystemBlock> {
    let id = crate::runtime_state::resolve_canonical_session_id(store, conversation);
    let settings = settings_of(store, &id);
    // Without an answer from the store nothing private is sent.
    let Ok(blocked) = nola_store::conversation_access::blocked(store, &id) else { return Vec::new() };
    let most = LONGEST.min(window / 8);
    let (style, wishes) = chosen(store, &id, &settings, !blocked.contains("memory"), app);
    let mut blocks: Vec<_> = style.and_then(style_block).into_iter().chain(instructions_block(&wishes, most)).collect();

    blocks.extend(crate::conversation_knowledge::block(store, &id).map(|notes| block(&notes.id, shortened(&notes.text, most))));
    if !blocked.contains("files") {
        let mut left = window / 8;
        let documents: Vec<_> = setting(store, "assistant.uploaded_documents").as_array().into_iter().flatten()
            .filter(|item| item.bool_any(&["enabled"]) != Some(false))
            .filter_map(|item| {
                let text = shortened(item.str_non_empty(&["content"])?, left.min(LONGEST));
                left = left.saturating_sub(estimate_text_tokens(&text));
                Some(format!("--- {} ---\n{text}", item.str_or(&["name"], "Document")))
            })
            .collect();
        if !documents.is_empty() {
            blocks.push(block(DOCUMENTS, format!("Documents that the user wants you to know in every chat:\n\n{}", documents.join("\n\n"))));
        }
    }
    blocks
}

/// The same for an agent that runs its own program. It keeps the documents from its first message on.
pub(crate) fn for_agent(store: &Store, conversation: &str, knows_chat: bool) -> String {
    blocks(store, conversation, AGENT_WINDOW).into_iter().filter(|block| !knows_chat || block.id != DOCUMENTS)
        .map(|block| format!("{}\n\n", block.text)).collect()
}

/// The apps had prompt templates once. A chat keeps the one that its person wrote.
fn template(store: &Store, settings: &Value) -> Option<String> {
    let id = settings.str_non_empty(&["selectedPromptTemplateID", "promptTemplateID"])?;
    setting(store, "prompt.templates")["customTemplates"].as_array()?.iter()
        .find(|item| item["id"].as_str().is_some_and(|other| other.eq_ignore_ascii_case(id)))
        .and_then(|item| item.str_non_empty(&["content"])).map(str::to_owned)
}

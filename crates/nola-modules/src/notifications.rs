// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative Rust Core Notification Engine.
//!
//! Single source of truth for:
//! - Strict allowlist of Nola agent/automation events (hard-blocking passive
//!   sources like health/step stats, calendar holidays/festivals, and low-noise
//!   process steps).
//! - 4-tier attention classification (`critical`, `actionable`, `digest`, `silent`).
//! - 5-stage anti-spam decision pipeline (tier gate, foreground focus guard,
//!   idempotent dedupe + `collapse_key` in-place merging, per-scope cooldown &
//!   global rate limit, and quiet hours).
//! - 9-locale real-time template rendering (`zh-Hans`, `zh-Hant`, `en`, `ja`,
//!   `ko`, `de`, `es`, `fr`, `ru`) so switching locale immediately re-renders
//!   inbox history without stale English strings.

use std::collections::BTreeMap;

use chrono::{Local, Timelike};
use nola_store::{Store, StoreError, StoreTx};
use nola_types::{new_id, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const KIND_NOTIFICATION_ITEM: &str = "notification_item";
const KV_NOTIFICATION_PREFS: &str = "notification_preferences";
const KV_NOTIFICATION_FOCUS: &str = "notification_focus_state";
const KV_NOTIFICATION_RATE_LOG: &str = "notification_os_alert_timestamps";

/// Focus state TTL (90 seconds): if a client stops heartbeating, assume unfocused.
const FOCUS_TTL_MS: i64 = 90_000;
/// Maximum inbox items retained in SQLite (oldest read items pruned first).
const MAX_INBOX_ITEMS: usize = 200;

/// Supported 9 Nola locales in canonical order.
pub const SUPPORTED_LOCALES: [&str; 14] = [
    "zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru",
    "pt-BR", "ar", "it", "hi", "id",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationTier {
    Critical,
    Actionable,
    Digest,
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    ApprovalRequired,
    QuestionPending,
    RunBlocked,
    OrchestrationReadyToMerge,
    RunFailed,
    OrchestrationFailed,
    AutomationFailed,
    LongTurnCompleted,
    OrchestrationCompleted,
    AutomationCompleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationPage {
    Conversation,
    Review,
}

impl NotificationKind {
    pub const ALL: [NotificationKind; 10] = [
        NotificationKind::ApprovalRequired,
        NotificationKind::QuestionPending,
        NotificationKind::RunBlocked,
        NotificationKind::OrchestrationReadyToMerge,
        NotificationKind::RunFailed,
        NotificationKind::OrchestrationFailed,
        NotificationKind::AutomationFailed,
        NotificationKind::LongTurnCompleted,
        NotificationKind::OrchestrationCompleted,
        NotificationKind::AutomationCompleted,
    ];

    pub fn default_tier(self) -> NotificationTier {
        match self {
            Self::ApprovalRequired | Self::QuestionPending | Self::RunBlocked => {
                NotificationTier::Critical
            }
            Self::OrchestrationReadyToMerge
            | Self::RunFailed
            | Self::OrchestrationFailed
            | Self::AutomationFailed
            | Self::AutomationCompleted => NotificationTier::Actionable,
            Self::LongTurnCompleted | Self::OrchestrationCompleted => NotificationTier::Digest,
        }
    }

    /// The page that shows what the notification is about.
    pub fn opens(self) -> NotificationPage {
        match self {
            Self::OrchestrationReadyToMerge | Self::OrchestrationFailed | Self::OrchestrationCompleted => NotificationPage::Review,
            _ => NotificationPage::Conversation,
        }
    }
}

/// Hard-block passive/noisy sources (health stats, step counters, calendar
/// holidays/festivals, birthday scans, intermediate delegation/cancel events).
/// Those remain readable as Data Sources in chat context, never OS alerts.
pub fn is_blocked_passive_source(raw_source: &str) -> bool {
    let s = raw_source.trim().to_ascii_lowercase();
    matches!(
        s.as_str(),
        "health"
            | "healthkit"
            | "steps"
            | "step_reminder"
            | "step_reminders"
            | "sleep"
            | "heart_rate"
            | "calendar"
            | "calendars"
            | "holiday"
            | "holidays"
            | "festival"
            | "festivals"
            | "birthday"
            | "birthdays"
            | "contacts"
            | "delegation_accepted"
            | "cancelled"
            | "canceled"
            | "memory_worker"
            | "data_source_index"
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierPreferences {
    #[serde(default = "default_true")]
    pub critical: bool,
    #[serde(default = "default_true")]
    pub actionable: bool,
    #[serde(default)]
    pub digest: bool,
}

impl Default for TierPreferences {
    fn default() -> Self {
        Self {
            critical: true,
            actionable: true,
            digest: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHoursConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_quiet_start")]
    pub start_hour: u8,
    #[serde(default = "default_quiet_end")]
    pub end_hour: u8,
    #[serde(default = "default_true")]
    pub allow_critical: bool,
}

impl Default for QuietHoursConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            start_hour: 22,
            end_hour: 8,
            allow_critical: true,
        }
    }
}

impl QuietHoursConfig {
    pub fn is_quiet_at_hour(&self, hour: u8) -> bool {
        if !self.enabled || self.start_hour == self.end_hour {
            return false;
        }
        let h = hour % 24;
        let s = self.start_hour % 24;
        let e = self.end_hour % 24;
        if s < e {
            h >= s && h < e
        } else {
            h >= s || h < e
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationPreferences {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub tiers: TierPreferences,
    #[serde(default = "default_true")]
    pub sound_for_critical: bool,
    #[serde(default = "default_long_task_secs")]
    pub long_task_threshold_secs: u32,
    #[serde(default = "default_cooldown_secs")]
    pub cooldown_secs: u32,
    #[serde(default = "default_max_alerts_per_min")]
    pub max_alerts_per_minute: u32,
    #[serde(default)]
    pub quiet_hours: QuietHoursConfig,
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            tiers: TierPreferences::default(),
            sound_for_critical: true,
            long_task_threshold_secs: 15,
            cooldown_secs: 60,
            max_alerts_per_minute: 2,
            quiet_hours: QuietHoursConfig::default(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_quiet_start() -> u8 {
    22
}
fn default_quiet_end() -> u8 {
    8
}
fn default_long_task_secs() -> u32 {
    15
}
fn default_cooldown_secs() -> u32 {
    60
}
fn default_max_alerts_per_min() -> u32 {
    2
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClientFocusState {
    #[serde(default)]
    pub app_focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_conversation_id: Option<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// Persisted language-neutral notification item stored in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationRecord {
    pub id: String,
    pub kind: NotificationKind,
    pub tier: NotificationTier,
    pub dedupe_key: String,
    pub collapse_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default = "default_count_one")]
    pub count: u32,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub is_read: bool,
    #[serde(default)]
    pub os_alerted: bool,
    #[serde(default)]
    pub last_os_alert_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_count_one() -> u32 {
    1
}

/// Wire projection rendered in the caller's requested locale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedNotification {
    pub id: String,
    pub kind: NotificationKind,
    pub tier: NotificationTier,
    pub dedupe_key: String,
    pub collapse_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub opens: NotificationPage,
    pub count: u32,
    pub title: String,
    pub body: String,
    pub locale: String,
    pub is_read: bool,
    pub os_alerted: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct NotificationCandidate {
    pub kind: NotificationKind,
    pub dedupe_key: String,
    pub collapse_key: String,
    pub conversation_id: Option<String>,
    pub run_id: Option<String>,
    pub params: BTreeMap<String, String>,
    /// Optional duration of the completed task in seconds (for `LongTurnCompleted`).
    pub duration_secs: Option<u32>,
    /// Optional explicit source tag to double-check against passive-source blocklist.
    pub source_tag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationDispatchDecision {
    pub stored: bool,
    pub should_alert_os: bool,
    pub play_sound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppressed_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<RenderedNotification>,
}

/// Normalize any BCP-47 / Accept-Language tag to one of the 9 supported Nola locales.
pub fn normalize_locale(raw: Option<&str>) -> &'static str {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "en";
    };
    let primary = raw
        .split(',')
        .next()
        .unwrap_or(raw)
        .split(';')
        .next()
        .unwrap_or(raw)
        .trim()
        .replace('_', "-")
        .to_ascii_lowercase();
    if primary.starts_with("zh-hant")
        || primary.starts_with("zh-tw")
        || primary.starts_with("zh-hk")
        || primary.starts_with("zh-mo")
    {
        return "zh-Hant";
    }
    if primary.starts_with("zh") {
        return "zh-Hans";
    }
    if primary.starts_with("ja") {
        return "ja";
    }
    if primary.starts_with("ko") {
        return "ko";
    }
    if primary.starts_with("de") {
        return "de";
    }
    if primary.starts_with("es") {
        return "es";
    }
    if primary.starts_with("fr") {
        return "fr";
    }
    if primary.starts_with("ru") {
        return "ru";
    }
    if primary.starts_with("pt") {
        return "pt-BR";
    }
    if primary.starts_with("ar") {
        return "ar";
    }
    if primary.starts_with("it") {
        return "it";
    }
    if primary.starts_with("hi") {
        return "hi";
    }
    if primary.starts_with("id") || primary.starts_with("in") {
        return "id";
    }
    "en"
}

fn locale_index(locale: &str) -> usize {
    match locale {
        "zh-Hans" => 0,
        "zh-Hant" => 1,
        "en" => 2,
        "ja" => 3,
        "ko" => 4,
        "de" => 5,
        "es" => 6,
        "fr" => 7,
        "ru" => 8,
        "pt-BR" => 9,
        "ar" => 10,
        "it" => 11,
        "hi" => 12,
        "id" => 13,
        _ => 2,
    }
}

pub(crate) fn pick9(arr: [&str; 14], locale: &str) -> String {
    arr[locale_index(locale)].to_string()
}

fn subst(template: String, title: &str, count: u32, detail: &str) -> String {
    template
        .replace("{title}", title)
        .replace("{count}", &count.to_string())
        .replace("{detail}", detail)
}

/// Render a language-neutral `NotificationRecord` into any of the 9 supported locales.
pub fn render_notification(record: &NotificationRecord, raw_locale: Option<&str>) -> RenderedNotification {
    let locale = normalize_locale(raw_locale);
    let subject = record
        .params
        .get("title")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Nola");
    let detail = record
        .params
        .get("detail")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(subject);
    let count = record.count.max(1);
    let multi = count > 1;

    let (title_tpl, body_tpl) = match (record.kind, multi) {
        (NotificationKind::ApprovalRequired, false) => (
            [
                "需要你的权限确认",
                "需要您的權限確認",
                "Permission confirmation needed",
                "権限の確認が必要です",
                "권한 확인이 필요합니다",
                "Berechtigung erforderlich",
                "Se requiere confirmación de permiso",
                "Confirmation d’autorisation requise",
                "Требуется подтверждение разрешения", "Confirmação de permissão necessária", "تأكيد الإذن مطلوب", "Conferma autorizzazione necessaria", "अनुमति की पुष्टि आवश्यक है", "Konfirmasi izin diperlukan",
            ],
            [
                "「{title}」正在等待你的审批：{detail}",
                "「{title}」正在等待您的核准：{detail}",
                "\"{title}\" is waiting for your approval: {detail}",
                "「{title}」が承認待ちです：{detail}",
                "\"{title}\"에서 승인을 기다리고 있습니다: {detail}",
                "„{title}“ wartet auf deine Freigabe: {detail}",
                "«{title}» espera tu aprobación: {detail}",
                "« {title} » attend votre approbation : {detail}",
                "«{title}» ожидает вашего одобрения: {detail}", "\"{title}\" está aguardando sua aprovação: {detail}", "\"{title}\" بانتظار موافقتك: {detail}", "\"{title}\" è in attesa della tua approvazione: {detail}", "\"{title}\" आपकी स्वीकृति की प्रतीक्षा कर रहा है: {detail}", "\"{title}\" sedang menunggu persetujuan Anda: {detail}",
            ],
        ),
        (NotificationKind::ApprovalRequired, true) => (
            [
                "{count} 项权限确认待处理",
                "{count} 項權限確認待處理",
                "{count} permission requests pending",
                "{count} 件の権限確認が保留中です",
                "권한 확인 요청 {count}건 대기 중",
                "{count} Berechtigungsanfragen offen",
                "{count} solicitudes de permiso pendientes",
                "{count} demandes d’autorisation en attente",
                "Ожидают подтверждения: {count}", "{count} solicitações de permissão pendentes", "{count} طلبات أذونات معلّقة", "{count} richieste di autorizzazione in sospeso", "{count} अनुमति अनुरोध लंबित हैं", "{count} permintaan izin tertunda",
            ],
            [
                "「{title}」有 {count} 项操作等待你的确认。",
                "「{title}」有 {count} 項操作等待您的確認。",
                "\"{title}\" has {count} actions waiting for your confirmation.",
                "「{title}」に {count} 件の承認待ち操作があります。",
                "\"{title}\"에 확인을 기다리는 작업이 {count}건 있습니다.",
                "„{title}“ hat {count} offene Freigaben.",
                "«{title}» tiene {count} acciones esperando confirmación.",
                "« {title} » comporte {count} actions en attente.",
                "В «{title}» ожидают подтверждения {count} действия.", "\"{title}\" tem {count} ações aguardando sua confirmação.", "لدى \"{title}\" عدد {count} من الإجراءات بانتظار تأكيدك.", "\"{title}\" ha {count} azioni in attesa della tua conferma.", "\"{title}\" में {count} कार्रवाइयाँ आपकी पुष्टि की प्रतीक्षा कर रही हैं।", "\"{title}\" memiliki {count} tindakan yang menunggu konfirmasi Anda.",
            ],
        ),
        (NotificationKind::QuestionPending, false) => (
            [
                "Nola 等待你的回答",
                "Nola 等待您的回答",
                "Nola has a question for you",
                "Nola から確認事項があります",
                "Nola가 답변을 기다리고 있습니다",
                "Nola wartet auf deine Antwort",
                "Nola espera tu respuesta",
                "Nola attend votre réponse",
                "Nola ждёт вашего ответа", "O Nola tem uma pergunta para você", "لدى Nola سؤال لك", "Nola ha una domanda per te", "Nola का आपसे एक प्रश्न है", "Nola punya pertanyaan untuk Anda",
            ],
            [
                "「{title}」需要你补充信息：{detail}",
                "「{title}」需要您補充資訊：{detail}",
                "\"{title}\" needs your input: {detail}",
                "「{title}」で入力が必要です：{detail}",
                "\"{title}\"에서 추가 입력이 필요합니다: {detail}",
                "„{title}“ benötigt deine Eingabe: {detail}",
                "«{title}» necesita tu respuesta: {detail}",
                "« {title} » nécessite votre réponse : {detail}",
                "«{title}» требует вашего ответа: {detail}", "\"{title}\" precisa da sua entrada: {detail}", "يحتاج \"{title}\" إلى إدخالك: {detail}", "\"{title}\" richiede il tuo intervento: {detail}", "\"{title}\" को आपके इनपुट की आवश्यकता है: {detail}", "\"{title}\" memerlukan masukan Anda: {detail}",
            ],
        ),
        (NotificationKind::QuestionPending, true) => (
            [
                "{count} 个问题等待你的回答",
                "{count} 個問題等待您的回答",
                "{count} questions waiting for your answer",
                "{count} 件の質問が回答待ちです",
                "답변 대기 중인 질문 {count}건",
                "{count} Fragen warten auf Antwort",
                "{count} preguntas esperan tu respuesta",
                "{count} questions attendent votre réponse",
                "Ожидают ответа: {count}", "{count} perguntas aguardando sua resposta", "{count} أسئلة بانتظار إجابتك", "{count} domande in attesa della tua risposta", "{count} प्रश्न आपके उत्तर की प्रतीक्षा में हैं", "{count} pertanyaan menunggu jawaban Anda",
            ],
            [
                "「{title}」有 {count} 项待回答内容。",
                "「{title}」有 {count} 項待回答內容。",
                "\"{title}\" has {count} pending questions.",
                "「{title}」に {count} 件の未回答があります。",
                "\"{title}\"에 답변이 필요한 항목이 {count}건 있습니다.",
                "„{title}“ hat {count} offene Fragen.",
                "«{title}» tiene {count} preguntas pendientes.",
                "« {title} » comporte {count} questions en attente.",
                "В «{title}» есть {count} вопросов без ответа.", "\"{title}\" tem {count} perguntas pendentes.", "لدى \"{title}\" عدد {count} من الأسئلة المعلّقة.", "\"{title}\" ha {count} domande in sospeso.", "\"{title}\" में {count} लंबित प्रश्न हैं।", "\"{title}\" memiliki {count} pertanyaan tertunda.",
            ],
        ),
        (NotificationKind::RunBlocked, _) => (
            [
                "任务已阻塞，需要处理",
                "任務已阻塞，需要處理",
                "Task is blocked and needs attention",
                "タスクが停止しています（対応が必要）",
                "작업이 차단되어 확인이 필요합니다",
                "Aufgabe blockiert – Eingriff erforderlich",
                "Tarea bloqueada: requiere atención",
                "Tâche bloquée : action requise",
                "Задача заблокирована и требует внимания", "A tarefa está bloqueada e precisa de atenção", "المهمة محظورة وتحتاج إلى اهتمام", "L'attività è bloccata e richiede attenzione", "कार्य रुका हुआ है और ध्यान देने की आवश्यकता है", "Tugas terblokir dan memerlukan perhatian",
            ],
            [
                "「{title}」暂时无法继续：{detail}",
                "「{title}」暫時無法繼續：{detail}",
                "\"{title}\" cannot proceed yet: {detail}",
                "「{title}」を続行できません：{detail}",
                "\"{title}\" 작업을 계속할 수 없습니다: {detail}",
                "„{title}“ kann nicht fortfahren: {detail}",
                "«{title}» no puede continuar: {detail}",
                "« {title} » ne peut pas continuer : {detail}",
                "«{title}» не может продолжиться: {detail}", "\"{title}\" ainda não pode prosseguir: {detail}", "تعذّر متابعة \"{title}\" بعد: {detail}", "\"{title}\" non può ancora procedere: {detail}", "\"{title}\" अभी आगे नहीं बढ़ सकता: {detail}", "\"{title}\" belum dapat dilanjutkan: {detail}",
            ],
        ),
        (NotificationKind::OrchestrationReadyToMerge, false) => (
            [
                "协作成果待合并",
                "協作成果待合併",
                "Delegated work is ready to merge",
                "委任したタスクがマージ待ちです",
                "위임한 작업이 병합을 기다립니다",
                "Delegierte Aufgabe bereit zum Zusammenführen",
                "Trabajo delegado listo para fusionar",
                "Travail délégué prêt à fusionner",
                "Порученная задача готова к слиянию", "O trabalho delegado está pronto para mesclar", "العمل المفوّض جاهز للدمج", "Il lavoro delegato è pronto per il merge", "सौंपा गया कार्य मर्ज के लिए तैयार है", "Pekerjaan yang didelegasikan siap digabungkan",
            ],
            [
                "「{title}」：{detail}",
                "「{title}」：{detail}",
                "“{title}”: {detail}",
                "「{title}」：{detail}",
                "‘{title}’: {detail}",
                "„{title}“: {detail}",
                "«{title}»: {detail}",
                "« {title} » : {detail}",
                "«{title}»: {detail}",
                "“{title}”: {detail}",
                "«{title}»: {detail}",
                "«{title}»: {detail}",
                "“{title}”: {detail}",
                "“{title}”: {detail}",
            ],
        ),
        (NotificationKind::OrchestrationReadyToMerge, true) => (
            [
                "{count} 项协作成果待合并",
                "{count} 項協作成果待合併",
                "{count} delegated results are ready to merge",
                "委任したタスク {count} 件がマージ待ちです",
                "위임한 작업 {count}건이 병합을 기다립니다",
                "{count} delegierte Aufgaben bereit zum Zusammenführen",
                "{count} trabajos delegados listos para fusionar",
                "{count} travaux délégués prêts à fusionner",
                "Порученные задачи готовы к слиянию: {count}", "{count} resultados delegados estão prontos para mesclar", "{count} نتائج مفوّضة جاهزة للدمج", "{count} risultati delegati sono pronti per il merge", "{count} सौंपे गए परिणाम मर्ज करने के लिए तैयार हैं", "{count} hasil yang didelegasikan siap digabungkan",
            ],
            [
                "请查看「{title}」的改动，再决定是否合并。",
                "請檢視「{title}」的變更，再決定是否合併。",
                "Review the changes of “{title}” before merging them.",
                "マージする前に「{title}」の変更内容を確認してください。",
                "병합하기 전에 ‘{title}’의 변경 내용을 확인하세요.",
                "Prüfe die Änderungen von „{title}“, bevor du sie zusammenführst.",
                "Revisa los cambios de «{title}» antes de fusionarlos.",
                "Examinez les modifications de « {title} » avant de les fusionner.",
                "Перед слиянием проверьте изменения в «{title}».", "Revise as alterações de “{title}” antes de mesclá-las.", "راجع تغييرات «{title}» قبل دمجها.", "Esamina le modifiche di “{title}” prima di unirle.", "मर्ज करने से पहले “{title}” के परिवर्तनों की समीक्षा करें।", "Tinjau perubahan “{title}” sebelum menggabungkannya.",
            ],
        ),
        (NotificationKind::RunFailed, false) => (
            [
                "后台任务执行失败",
                "背景任務執行失敗",
                "Background task failed",
                "バックグラウンドタスクが失敗しました",
                "백그라운드 작업이 실패했습니다",
                "Hintergrundaufgabe fehlgeschlagen",
                "Error en tarea en segundo plano",
                "Échec d’une tâche en arrière-plan",
                "Ошибка фоновой задачи", "Falha na tarefa em segundo plano", "فشلت المهمة في الخلفية", "Attività in background non riuscita", "बैकग्राउंड कार्य विफल रहा", "Tugas latar belakang gagal",
            ],
            [
                "「{title}」执行出错：{detail}",
                "「{title}」執行出錯：{detail}",
                "\"{title}\" encountered an error: {detail}",
                "「{title}」でエラーが発生しました：{detail}",
                "\"{title}\" 실행 중 오류가 발생했습니다: {detail}",
                "Fehler bei „{title}“: {detail}",
                "Error en «{title}»: {detail}",
                "Erreur dans « {title} » : {detail}",
                "Ошибка при выполнении «{title}»: {detail}", "\"{title}\" encontrou um erro: {detail}", "واجه \"{title}\" خطأً: {detail}", "\"{title}\" ha riscontrato un errore: {detail}", "\"{title}\" में एक त्रुटि हुई: {detail}", "\"{title}\" mengalami kesalahan: {detail}",
            ],
        ),
        (NotificationKind::RunFailed, true) => (
            [
                "{count} 项后台任务执行失败",
                "{count} 項背景任務執行失敗",
                "{count} background tasks failed",
                "{count} 件のバックグラウンドタスクが失敗",
                "백그라운드 작업 {count}건 실패",
                "{count} Hintergrundaufgaben fehlgeschlagen",
                "{count} tareas en segundo plano fallaron",
                "{count} tâches en arrière-plan ont échoué",
                "Завершились с ошибкой фоновые задачи: {count}", "{count} tarefas em segundo plano falharam", "فشلت {count} مهام في الخلفية", "{count} attività in background non riuscite", "{count} बैकग्राउंड कार्य विफल रहे", "{count} tugas latar belakang gagal",
            ],
            [
                "「{title}」等 {count} 项任务遇到错误，请查看详情。",
                "「{title}」等 {count} 項任務遇到錯誤，請檢視詳情。",
                "{count} tasks including \"{title}\" failed. Review details in conversation.",
                "「{title}」を含む {count} 件のタスクが失敗しました。",
                "\"{title}\" 포함 {count}건의 작업이 실패했습니다.",
                "{count} Aufgaben inkl. „{title}“ sind fehlgeschlagen.",
                "{count} tareas, incluida «{title}», fallaron.",
                "{count} tâches dont « {title} » ont échoué.",
                "Не удалось выполнить {count} задач, включая «{title}».", "{count} tarefas, incluindo \"{title}\", falharam. Revise os detalhes na conversa.", "فشلت {count} مهام، بما في ذلك \"{title}\". راجع التفاصيل في المحادثة.", "{count} attività, inclusa \"{title}\", non riuscite. Controlla i dettagli nella conversazione.", "\"{title}\" सहित {count} कार्य विफल रहे। बातचीत में विवरण देखें।", "{count} tugas termasuk \"{title}\" gagal. Tinjau detailnya di percakapan.",
            ],
        ),
        (NotificationKind::OrchestrationFailed, _) => (
            [
                "协作任务失败",
                "協作任務失敗",
                "Delegated work failed",
                "委任したタスクが失敗しました",
                "위임한 작업이 실패했습니다",
                "Delegierte Aufgabe fehlgeschlagen",
                "Falló un trabajo delegado",
                "Échec d’un travail délégué",
                "Порученная задача не выполнена", "O trabalho delegado falhou", "فشل العمل المفوّض", "Lavoro delegato non riuscito", "सौंपा गया कार्य विफल रहा", "Pekerjaan yang didelegasikan gagal",
            ],
            [
                "「{title}」：{detail}",
                "「{title}」：{detail}",
                "“{title}”: {detail}",
                "「{title}」：{detail}",
                "‘{title}’: {detail}",
                "„{title}“: {detail}",
                "«{title}»: {detail}",
                "« {title} » : {detail}",
                "«{title}»: {detail}",
                "“{title}”: {detail}",
                "«{title}»: {detail}",
                "«{title}»: {detail}",
                "“{title}”: {detail}",
                "“{title}”: {detail}",
            ],
        ),
        (NotificationKind::AutomationFailed, _) => (
            [
                "自动化任务执行失败",
                "自動化任務執行失敗",
                "Automation failed",
                "オートメーションの実行に失敗しました",
                "자동화 작업 실패",
                "Automatisierung fehlgeschlagen",
                "Error en la automatización",
                "Échec de l’automatisation",
                "Ошибка автоматизации", "Falha na automação", "فشلت الأتمتة", "Automazione non riuscita", "ऑटोमेशन विफल", "Otomasi gagal",
            ],
            [
                "自动化「{title}」运行失败：{detail}",
                "自動化「{title}」執行失敗：{detail}",
                "Automation \"{title}\" failed: {detail}",
                "オートメーション「{title}」が失敗しました：{detail}",
                "자동화 \"{title}\" 실행이 실패했습니다: {detail}",
                "Automatisierung „{title}“ fehlgeschlagen: {detail}",
                "La automatización «{title}» falló: {detail}",
                "L’automatisation « {title} » a échoué : {detail}",
                "Автоматизация «{title}» завершилась с ошибкой: {detail}", "Automação \"{title}\" falhou: {detail}", "فشلت الأتمتة \"{title}\": {detail}", "Automazione \"{title}\" non riuscita: {detail}", "ऑटोमेशन \"{title}\" विफल रहा: {detail}", "Otomasi \"{title}\" gagal: {detail}",
            ],
        ),
        (NotificationKind::LongTurnCompleted, false) => (
            [
                "后台任务已完成",
                "背景任務已完成",
                "Background task completed",
                "バックグラウンドタスクが完了しました",
                "백그라운드 작업이 완료되었습니다",
                "Hintergrundaufgabe abgeschlossen",
                "Tarea en segundo plano completada",
                "Tâche en arrière-plan terminée",
                "Фоновая задача завершена", "Tarefa em segundo plano concluída", "اكتملت المهمة في الخلفية", "Attività in background completata", "बैकग्राउंड कार्य पूर्ण हुआ", "Tugas latar belakang selesai",
            ],
            [
                "「{title}」已完成处理。",
                "「{title}」已完成處理。",
                "\"{title}\" has finished.",
                "「{title}」の処理が完了しました。",
                "\"{title}\" 처리가 완료되었습니다.",
                "„{title}“ wurde abgeschlossen.",
                "«{title}» ha finalizado.",
                "« {title} » est terminée.",
                "«{title}» завершена.", "\"{title}\" foi concluído.", "اكتمل \"{title}\".", "\"{title}\" è terminato.", "\"{title}\" पूरा हो गया है।", "\"{title}\" telah selesai.",
            ],
        ),
        (NotificationKind::LongTurnCompleted, true) => (
            [
                "{count} 项后台任务已完成",
                "{count} 項背景任務已完成",
                "{count} background tasks completed",
                "{count} 件のバックグラウンドタスクが完了",
                "백그라운드 작업 {count}건 완료",
                "{count} Hintergrundaufgaben abgeschlossen",
                "{count} tareas en segundo plano completadas",
                "{count} tâches en arrière-plan terminées",
                "Завершены фоновые задачи: {count}", "{count} tarefas em segundo plano concluídas", "اكتملت {count} مهام في الخلفية", "{count} attività in background completate", "{count} बैकग्राउंड कार्य पूरे हुए", "{count} tugas latar belakang selesai",
            ],
            [
                "「{title}」等 {count} 项任务已完成。",
                "「{title}」等 {count} 項任務已完成。",
                "{count} tasks including \"{title}\" have finished.",
                "「{title}」を含む {count} 件のタスクが完了しました。",
                "\"{title}\" 포함 {count}건의 작업이 완료되었습니다.",
                "{count} Aufgaben inkl. „{title}“ wurden abgeschlossen.",
                "{count} tareas, incluida «{title}», han finalizado.",
                "{count} tâches dont « {title} » sont terminées.",
                "Завершено {count} задач, включая «{title}».", "{count} tarefas, incluindo \"{title}\", foram concluídas.", "انتهت {count} مهام، بما في ذلك \"{title}\".", "{count} attività, inclusa \"{title}\", sono terminate.", "\"{title}\" सहित {count} कार्य पूरे हो गए हैं।", "{count} tugas termasuk \"{title}\" telah selesai.",
            ],
        ),
        (NotificationKind::OrchestrationCompleted, _) => (
            [
                "协作任务已完成",
                "協作任務已完成",
                "Delegated work is finished",
                "委任したタスクが完了しました",
                "위임한 작업이 완료되었습니다",
                "Delegierte Aufgaben abgeschlossen",
                "Trabajo delegado terminado",
                "Travail délégué terminé",
                "Порученные задачи выполнены", "O trabalho delegado foi concluído", "اكتمل العمل المفوّض", "Il lavoro delegato è terminato", "सौंपा गया कार्य पूरा हो गया है", "Pekerjaan yang didelegasikan selesai",
            ],
            [
                "「{title}」的任务已全部完成。",
                "「{title}」的任務已全部完成。",
                "Everything in “{title}” is done.",
                "「{title}」のタスクがすべて完了しました。",
                "‘{title}’의 작업이 모두 끝났습니다.",
                "Alle Aufgaben in „{title}“ sind erledigt.",
                "Todas las tareas de «{title}» han terminado.",
                "Toutes les tâches de « {title} » sont terminées.",
                "Все задачи в «{title}» выполнены.", "Tudo em “{title}” foi concluído.", "اكتمل كل شيء في «{title}».", "Tutto in “{title}” è completato.", "“{title}” में सब कुछ पूरा हो गया है।", "Semua di “{title}” sudah selesai.",
            ],
        ),
        (NotificationKind::AutomationCompleted, false) => (
            [
                "自动化任务已完成",
                "自動化任務已完成",
                "Automation completed",
                "オートメーションが完了しました",
                "자동화 작업 완료",
                "Automatisierung abgeschlossen",
                "Automatización completada",
                "Automatisation terminée",
                "Автоматизация завершена", "Automação concluída", "اكتملت الأتمتة", "Automazione completata", "ऑटोमेशन पूरा हुआ", "Otomasi selesai",
            ],
            [
                "自动化「{title}」已执行完成。",
                "自動化「{title}」已執行完成。",
                "Automation \"{title}\" completed.",
                "オートメーション「{title}」の実行が完了しました。",
                "자동화 \"{title}\" 실행이 완료되었습니다.",
                "Automatisierung „{title}“ abgeschlossen.",
                "La automatización «{title}» se completó.",
                "L’automatisation « {title} » est terminée.",
                "Автоматизация «{title}» выполнена.", "Automação \"{title}\" concluída.", "اكتملت الأتمتة \"{title}\".", "Automazione \"{title}\" completata.", "ऑटोमेशन \"{title}\" पूरा हो गया।", "Otomasi \"{title}\" selesai.",
            ],
        ),
        (NotificationKind::AutomationCompleted, true) => (
            [
                "{count} 项自动化任务已完成",
                "{count} 項自動化任務已完成",
                "{count} automations completed",
                "{count} 件のオートメーションが完了",
                "자동화 작업 {count}건 완료",
                "{count} Automatisierungen abgeschlossen",
                "{count} automatizaciones completadas",
                "{count} automatisations terminées",
                "Выполнены автоматизации: {count}", "{count} automações concluídas", "اكتملت {count} أتمتة", "{count} automazioni completate", "{count} ऑटोमेशन पूरे हुए", "{count} otomatisasi selesai",
            ],
            [
                "「{title}」等 {count} 项自动化已执行完成。",
                "「{title}」等 {count} 項自動化已執行完成。",
                "{count} automations including \"{title}\" completed.",
                "「{title}」を含む {count} 件のオートメーションが完了しました。",
                "\"{title}\" 포함 {count}건의 자동화가 완료되었습니다.",
                "{count} Automatisierungen inkl. „{title}“ abgeschlossen.",
                "{count} automatizaciones, incluida «{title}», completadas.",
                "{count} automatisations dont « {title} » terminées.",
                "Выполнено {count} автоматизаций, включая «{title}».", "{count} automações, incluindo \"{title}\", concluídas.", "اكتملت {count} أتمتة، بما في ذلك \"{title}\".", "{count} automazioni, inclusa \"{title}\", completate.", "\"{title}\" सहित {count} ऑटोमेशन पूरे हुए।", "{count} otomatisasi termasuk \"{title}\" selesai.",
            ],
        ),
    };

    RenderedNotification {
        id: record.id.clone(),
        kind: record.kind,
        tier: record.tier,
        dedupe_key: record.dedupe_key.clone(),
        collapse_key: record.collapse_key.clone(),
        conversation_id: record.conversation_id.clone(),
        run_id: record.run_id.clone(),
        opens: record.kind.opens(),
        count,
        title: subst(pick9(title_tpl, locale), subject, count, detail),
        body: subst(pick9(body_tpl, locale), subject, count, detail),
        locale: locale.to_string(),
        is_read: record.is_read,
        os_alerted: record.os_alerted,
        created_at_ms: record.created_at_ms,
        updated_at_ms: record.updated_at_ms,
    }
}

fn decode_setting<T: serde::de::DeserializeOwned + Default>(value: Option<Value>) -> Result<T, StoreError> {
    Ok(value.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

pub fn load_notification_preferences(store: &Store) -> Result<NotificationPreferences, StoreError> {
    decode_setting(store.get_kv(KV_NOTIFICATION_PREFS)?)
}

pub fn patch_notification_preferences(store: &Store, patch: &Value) -> Result<NotificationPreferences, StoreError> {
    store.with_write_tx(|tx| {
        let mut prefs: NotificationPreferences = decode_setting(tx.get_kv(KV_NOTIFICATION_PREFS)?)?;
        let flag = |v: &Value, dst: &mut bool| {
            if let Some(b) = v.as_bool() {
                *dst = b;
            }
        };
        flag(&patch["enabled"], &mut prefs.enabled);
        flag(&patch["sound_for_critical"], &mut prefs.sound_for_critical);
        let tiers = &patch["tiers"];
        flag(&tiers["critical"], &mut prefs.tiers.critical);
        flag(&tiers["actionable"], &mut prefs.tiers.actionable);
        flag(&tiers["digest"], &mut prefs.tiers.digest);
        let hours = &patch["quiet_hours"];
        let quiet = &mut prefs.quiet_hours;
        flag(&hours["enabled"], &mut quiet.enabled);
        flag(&hours["allow_critical"], &mut quiet.allow_critical);
        let hour = |key: &str, current: u8| (hours[key].as_u64().unwrap_or(current.into()) % 24) as u8;
        quiet.start_hour = hour("start_hour", quiet.start_hour);
        quiet.end_hour = hour("end_hour", quiet.end_hour);
        let limit = |key: &str, current: u32, min, max| patch[key].as_u64().unwrap_or(current.into()).clamp(min, max) as u32;
        prefs.long_task_threshold_secs = limit("long_task_threshold_secs", prefs.long_task_threshold_secs, 5, 600);
        prefs.cooldown_secs = limit("cooldown_secs", prefs.cooldown_secs, 10, 3600);
        prefs.max_alerts_per_minute = limit("max_alerts_per_minute", prefs.max_alerts_per_minute, 1, 20);
        tx.set_kv(KV_NOTIFICATION_PREFS, &serde_json::to_value(&prefs)?)?;
        Ok(prefs)
    })
}

pub fn report_client_focus(
    store: &Store,
    app_focused: bool,
    active_conversation_id: Option<String>,
) -> Result<ClientFocusState, StoreError> {
    let state = ClientFocusState {
        app_focused,
        active_conversation_id: active_conversation_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        updated_at_ms: now_ms(),
    };
    store.set_kv(KV_NOTIFICATION_FOCUS, &serde_json::to_value(&state)?)?;
    Ok(state)
}

/// Evaluate and persist a candidate notification through the 5-stage anti-spam pipeline.
pub fn dispatch_notification(
    store: &Store,
    candidate: NotificationCandidate,
    locale: Option<&str>,
) -> Result<NotificationDispatchDecision, StoreError> {
    let local_hour = Local::now().hour() as u8;
    store.with_write_tx(|tx| dispatch_in_tx(tx, candidate, locale, now_ms(), local_hour))
}

fn dispatch_in_tx(
    store: &StoreTx<'_>,
    candidate: NotificationCandidate,
    locale: Option<&str>,
    ts_ms: i64,
    local_hour: u8,
) -> Result<NotificationDispatchDecision, StoreError> {
    if let Some(src) = candidate.source_tag.as_deref() {
        if is_blocked_passive_source(src) {
            return Ok(NotificationDispatchDecision {
                stored: false,
                should_alert_os: false,
                play_sound: false,
                suppressed_reason: Some("blocked_passive_source".to_string()),
                item: None,
            });
        }
    }

    let prefs: NotificationPreferences = decode_setting(store.get_kv(KV_NOTIFICATION_PREFS)?)?;
    let tier = candidate.kind.default_tier();
    if tier == NotificationTier::Silent {
        return Ok(NotificationDispatchDecision {
            stored: false,
            should_alert_os: false,
            play_sound: false,
            suppressed_reason: Some("silent_tier".to_string()),
            item: None,
        });
    }

    // Short work is silent and never clutters the inbox.
    if matches!(candidate.kind, NotificationKind::LongTurnCompleted | NotificationKind::OrchestrationCompleted) {
        if let Some(dur) = candidate.duration_secs {
            if dur < prefs.long_task_threshold_secs {
                return Ok(NotificationDispatchDecision {
                    stored: false,
                    should_alert_os: false,
                    play_sound: false,
                    suppressed_reason: Some("short_turn_below_threshold".to_string()),
                    item: None,
                });
            }
        }
    }

    let existing = store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?;

    // Stage 3a: Strict dedupe_key idempotency.
    if !candidate.dedupe_key.trim().is_empty() {
        if let Some(dup) = existing.iter().find(|r| r.dedupe_key == candidate.dedupe_key) {
            return Ok(NotificationDispatchDecision {
                stored: false,
                should_alert_os: false,
                play_sound: false,
                suppressed_reason: Some("duplicate_dedupe_key".to_string()),
                item: Some(render_notification(dup, locale)),
            });
        }
    }

    // Stage 3b: Collapse-key in-place merge on existing unread item.
    let collapse_key = if candidate.collapse_key.trim().is_empty() {
        format!("{:?}:{}", candidate.kind, candidate.conversation_id.as_deref().unwrap_or("global"))
    } else {
        candidate.collapse_key.trim().to_string()
    };

    let mut record = if let Some(prev) = existing
        .iter()
        .find(|r| !r.is_read && r.collapse_key == collapse_key && r.kind == candidate.kind)
    {
        let mut merged = prev.clone();
        merged.dedupe_key = candidate.dedupe_key;
        merged.count = merged.count.saturating_add(1);
        merged.updated_at_ms = ts_ms;
        if candidate.conversation_id.is_some() {
            merged.conversation_id = candidate.conversation_id;
        }
        if candidate.run_id.is_some() {
            merged.run_id = candidate.run_id;
        }
        for (k, v) in candidate.params {
            merged.params.insert(k, v);
        }
        merged
    } else {
        NotificationRecord {
            id: format!("ntf_{}", &new_id()[..12]),
            kind: candidate.kind,
            tier,
            dedupe_key: candidate.dedupe_key,
            collapse_key,
            conversation_id: candidate.conversation_id,
            run_id: candidate.run_id,
            count: 1,
            params: candidate.params,
            is_read: false,
            os_alerted: false,
            last_os_alert_ms: 0,
            created_at_ms: ts_ms,
            updated_at_ms: ts_ms,
        }
    };

    // Determine whether this stored item should also trigger an OS-level alert.
    let mut should_alert_os = prefs.enabled
        && match tier {
            NotificationTier::Critical => prefs.tiers.critical,
            NotificationTier::Actionable => prefs.tiers.actionable,
            NotificationTier::Digest => prefs.tiers.digest,
            NotificationTier::Silent => false,
        };
    let mut suppressed_reason: Option<String> = None;

    if !should_alert_os {
        suppressed_reason = Some(if !prefs.enabled {
            "notifications_disabled".to_string()
        } else {
            "tier_inbox_only".to_string()
        });
    }

    // Stage 2: Foreground focus suppression.
    if should_alert_os {
        let focus: ClientFocusState = decode_setting(store.get_kv(KV_NOTIFICATION_FOCUS)?)?;
        let focus_fresh = focus.updated_at_ms > 0 && ts_ms.saturating_sub(focus.updated_at_ms) <= FOCUS_TTL_MS;
        if focus_fresh
            && focus.app_focused
            && record.conversation_id.is_some()
            && focus.active_conversation_id == record.conversation_id
        {
            should_alert_os = false;
            suppressed_reason = Some("foreground_conversation_focused".to_string());
        }
    }

    // Stage 5: Quiet hours.
    let mut play_sound = should_alert_os && tier == NotificationTier::Critical && prefs.sound_for_critical;
    if should_alert_os && prefs.quiet_hours.is_quiet_at_hour(local_hour) {
        if tier == NotificationTier::Critical && prefs.quiet_hours.allow_critical {
            play_sound = false; // Allow banner silently during quiet hours.
        } else {
            should_alert_os = false;
            play_sound = false;
            suppressed_reason = Some("quiet_hours".to_string());
        }
    }

    // Stage 4a: Per-scope collapse_key cooldown (non-critical).
    if should_alert_os && tier != NotificationTier::Critical && record.last_os_alert_ms > 0 {
        let cooldown_ms = i64::from(prefs.cooldown_secs) * 1000;
        if ts_ms.saturating_sub(record.last_os_alert_ms) < cooldown_ms {
            should_alert_os = false;
            play_sound = false;
            suppressed_reason = Some("scope_cooldown".to_string());
        }
    }

    // Stage 4b: Global per-minute alert budget (non-critical).
    if should_alert_os && tier != NotificationTier::Critical {
        let mut recent_ts: Vec<i64> = decode_setting(store.get_kv(KV_NOTIFICATION_RATE_LOG)?)?;
        recent_ts.retain(|&t| ts_ms.saturating_sub(t) < 60_000);
        if recent_ts.len() >= prefs.max_alerts_per_minute as usize {
            should_alert_os = false;
            play_sound = false;
            suppressed_reason = Some("global_rate_limit".to_string());
        } else {
            recent_ts.push(ts_ms);
            store.set_kv(KV_NOTIFICATION_RATE_LOG, &json!(recent_ts))?;
        }
    }

    if should_alert_os {
        record.os_alerted = true;
        record.last_os_alert_ms = ts_ms;
    }

    store.put_module_record(KIND_NOTIFICATION_ITEM, &record.id, &record)?;
    if existing.len() >= MAX_INBOX_ITEMS && !existing.iter().any(|r| r.id == record.id) {
        let mut items = existing;
        items.push(record.clone());
        items.sort_by_key(|r| (r.is_read, std::cmp::Reverse(r.updated_at_ms)));
        for excess in items.into_iter().skip(MAX_INBOX_ITEMS) {
            store.delete_module_record(KIND_NOTIFICATION_ITEM, &excess.id)?;
        }
    }

    Ok(NotificationDispatchDecision {
        stored: true,
        should_alert_os,
        play_sound,
        suppressed_reason,
        item: Some(render_notification(&record, locale)),
    })
}

pub fn list_notifications(
    store: &Store,
    locale: Option<&str>,
    unread_only: bool,
    tier_filter: Option<NotificationTier>,
    limit: usize,
) -> Result<(Vec<RenderedNotification>, usize), StoreError> {
    let mut records = store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?;
    records.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
    let unread_count = records.iter().filter(|r| !r.is_read).count();
    let cap = limit.clamp(1, MAX_INBOX_ITEMS);
    let rendered = records
        .into_iter()
        .filter(|r| !unread_only || !r.is_read)
        .filter(|r| tier_filter.map_or(true, |t| r.tier == t))
        .take(cap)
        .map(|r| render_notification(&r, locale))
        .collect();
    Ok((rendered, unread_count))
}

pub fn mark_notifications_read(
    store: &Store,
    id: Option<&str>,
    conversation_id: Option<&str>,
    all: bool,
) -> Result<usize, StoreError> {
    store.with_write_tx(|store| {
        let records = store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?;
        let mut updated = 0usize;
        for mut rec in records {
            if rec.is_read {
                continue;
            }
            let matches = all
                || id.is_some_and(|target| rec.id == target)
                || conversation_id.is_some_and(|cid| rec.conversation_id.as_deref() == Some(cid));
            if matches {
                rec.is_read = true;
                store.put_module_record(KIND_NOTIFICATION_ITEM, &rec.id, &rec)?;
                updated += 1;
            }
        }
        Ok(updated)
    })
}

/// Bring an unread notification in line with what is still open: the names of the
/// open subjects, newest last. Without any it needs nobody's attention anymore.
pub fn settle_notification(store: &Store, kind: NotificationKind, collapse_key: &str, open: &[&str]) -> Result<(), StoreError> {
    let current = |r: &NotificationRecord| !r.is_read && r.kind == kind && r.collapse_key == collapse_key;
    let settled = |mut r: NotificationRecord| {
        match open.last() {
            Some(name) => {
                r.count = open.len() as u32;
                let known = r.params.get("detail").is_some_and(|shown| open.contains(&shown.as_str()));
                if !known { r.params.insert("detail".into(), (*name).to_owned()); }
            }
            None => r.is_read = true,
        }
        r
    };
    // Most changes concern no notification, so look before taking the write lock.
    let stale = |r: &NotificationRecord| current(r) && settled(r.clone()) != *r;
    if !store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?.iter().any(stale) { return Ok(()); }
    store.with_write_tx(|store| {
        for record in store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?.into_iter().filter(stale) {
            let record = settled(record);
            store.put_module_record(KIND_NOTIFICATION_ITEM, &record.id, &record)?;
        }
        Ok(())
    })
}

/// The scopes with an unread notification of this kind.
pub fn unread_notification_scopes(store: &Store, kind: NotificationKind) -> Result<Vec<String>, StoreError> {
    Ok(store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?.into_iter()
        .filter(|r| !r.is_read && r.kind == kind).map(|r| r.collapse_key).collect())
}

pub fn delete_notification(store: &Store, id: &str) -> Result<bool, StoreError> {
    store.delete_module_record(KIND_NOTIFICATION_ITEM, id)
}

pub fn clear_notifications(store: &Store) -> Result<usize, StoreError> {
    store.with_write_tx(|store| {
        let records = store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?;
        let mut deleted = 0usize;
        for rec in records {
            if store.delete_module_record(KIND_NOTIFICATION_ITEM, &rec.id)? {
                deleted += 1;
            }
        }
        Ok(deleted)
    })
}

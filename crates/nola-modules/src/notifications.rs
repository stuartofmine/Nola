// SPDX-License-Identifier: Apache-2.0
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
use nola_store::{Store, StoreError};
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
pub const SUPPORTED_LOCALES: [&str; 9] = [
    "zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru",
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
            Self::OrchestrationReadyToMerge | Self::RunFailed | Self::OrchestrationFailed | Self::AutomationFailed => {
                NotificationTier::Actionable
            }
            Self::LongTurnCompleted | Self::OrchestrationCompleted | Self::AutomationCompleted => {
                NotificationTier::Digest
            }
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
            | "reminder"
            | "reminders"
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
        _ => 2,
    }
}

fn pick9(arr: [&str; 9], locale: &str) -> String {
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
                "Требуется подтверждение разрешения",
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
                "«{title}» ожидает вашего одобрения: {detail}",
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
                "Ожидают подтверждения: {count}",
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
                "В «{title}» ожидают подтверждения {count} действия.",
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
                "Nola ждёт вашего ответа",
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
                "«{title}» требует вашего ответа: {detail}",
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
                "Ожидают ответа: {count}",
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
                "В «{title}» есть {count} вопросов без ответа.",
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
                "Задача заблокирована и требует внимания",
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
                "«{title}» не может продолжиться: {detail}",
            ],
        ),
        (NotificationKind::OrchestrationReadyToMerge, false) => (
            [
                "代理分支已就绪，等待合并审阅",
                "代理分支已就緒，等待合併審閱",
                "Agent branch ready for review & merge",
                "エージェントのブランチがマージ準備完了",
                "에이전트 브랜치가 병합 검토 준비 완료됨",
                "Agent-Branch bereit zur Prüfung",
                "Rama de agente lista para revisar y fusionar",
                "Branche d’agent prête à être fusionnée",
                "Ветка агента готова к проверке и слиянию",
            ],
            [
                "「{title}」已完成验证，可在工作区审阅中查看 Diff 并合并。",
                "「{title}」已完成驗證，可在工作區審閱中檢視 Diff 並合併。",
                "\"{title}\" passed verification and is ready to inspect and merge.",
                "「{title}」の検証が完了しました。差分を確認してマージできます。",
                "\"{title}\" 검증이 완료되었습니다. Diff를 확인하고 병합하세요.",
                "„{title}“ wurde geprüft und kann jetzt zusammengeführt werden.",
                "«{title}» superó la verificación y está lista para fusionar.",
                "« {title} » a passé la vérification et est prête à être fusionnée.",
                "«{title}» прошла проверку и готова к слиянию.",
            ],
        ),
        (NotificationKind::OrchestrationReadyToMerge, true) => (
            [
                "{count} 个代理分支已就绪，等待合并审阅",
                "{count} 個代理分支已就緒，等待合併審閱",
                "{count} agent branches ready for review",
                "{count} 件のエージェントブランチがマージ待ち",
                "병합 검토 대기 중인 에이전트 브랜치 {count}개",
                "{count} Agent-Branches bereit zur Prüfung",
                "{count} ramas de agente listas para revisar",
                "{count} branches d’agent prêtes à être fusionnées",
                "Готовы к слиянию ветки агентов: {count}",
            ],
            [
                "「{title}」已有 {count} 个任务项通过验证，请打开工作区审阅合并。",
                "「{title}」已有 {count} 個任務項通過驗證，請開啟工作區審閱合併。",
                "\"{title}\" has {count} verified work items ready to merge.",
                "「{title}」で {count} 件のタスクが検証済みです。レビュー画面で確認してください。",
                "\"{title}\"에서 {count}개 작업이 검증되었습니다. 작업 공간 검토에서 병합하세요.",
                "„{title}“ hat {count} geprüfte Aufgaben bereit zum Zusammenführen.",
                "«{title}» tiene {count} tareas verificadas listas para fusionar.",
                "« {title} » compte {count} tâches vérifiées prêtes à fusionner.",
                "В «{title}» проверено и готово к слиянию задач: {count}.",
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
                "Ошибка фоновой задачи",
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
                "Ошибка при выполнении «{title}»: {detail}",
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
                "Завершились с ошибкой фоновые задачи: {count}",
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
                "Не удалось выполнить {count} задач, включая «{title}».",
            ],
        ),
        (NotificationKind::OrchestrationFailed, _) => (
            [
                "多代理编排任务失败",
                "多代理編排任務失敗",
                "Multi-agent orchestration failed",
                "マルチエージェント実行が失敗しました",
                "멀티 에이전트 오케스트레이션 실패",
                "Multi-Agent-Orchestrierung fehlgeschlagen",
                "Error en la orquestación multiagente",
                "Échec de l’orchestration multi-agents",
                "Сбой оркестрации мультиагентов",
            ],
            [
                "「{title}」存在失败的工作项：{detail}",
                "「{title}」存在失敗的工作項：{detail}",
                "\"{title}\" has failed work items: {detail}",
                "「{title}」に失敗した作業項目があります：{detail}",
                "\"{title}\"에 실패한 작업 항목이 있습니다: {detail}",
                "„{title}“ enthält fehlgeschlagene Arbeitselemente: {detail}",
                "«{title}» tiene elementos con error: {detail}",
                "« {title} » comporte des tâches en échec : {detail}",
                "В «{title}» есть неудачные задачи: {detail}",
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
                "Ошибка автоматизации",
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
                "Автоматизация «{title}» завершилась с ошибкой: {detail}",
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
                "Фоновая задача завершена",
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
                "«{title}» завершена.",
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
                "Завершены фоновые задачи: {count}",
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
                "Завершено {count} задач, включая «{title}».",
            ],
        ),
        (NotificationKind::OrchestrationCompleted, _) => (
            [
                "多代理编排全部完成",
                "多代理編排全部完成",
                "Multi-agent orchestration completed",
                "マルチエージェント実行がすべて完了しました",
                "멀티 에이전트 오케스트레이션 완료",
                "Multi-Agent-Orchestrierung abgeschlossen",
                "Orquestación multiagente completada",
                "Orchestration multi-agents terminée",
                "Оркестрация мультиагентов завершена",
            ],
            [
                "「{title}」的所有编排工作项已全部完成。",
                "「{title}」的所有編排工作項已全部完成。",
                "All orchestrated work items in \"{title}\" are complete.",
                "「{title}」のすべての作業項目が完了しました。",
                "\"{title}\"의 모든 오케스트레이션 작업이 완료되었습니다.",
                "Alle Arbeitselemente in „{title}“ sind abgeschlossen.",
                "Todas las tareas de «{title}» han finalizado.",
                "Toutes les tâches de « {title} » sont terminées.",
                "Все задачи оркестрации в «{title}» завершены.",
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
                "Автоматизация завершена",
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
                "Автоматизация «{title}» выполнена.",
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
                "Выполнены автоматизации: {count}",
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
                "Выполнено {count} автоматизаций, включая «{title}».",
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

pub fn load_notification_preferences(store: &Store) -> NotificationPreferences {
    store
        .get_kv(KV_NOTIFICATION_PREFS)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn save_notification_preferences(
    store: &Store,
    prefs: &NotificationPreferences,
) -> Result<NotificationPreferences, StoreError> {
    let mut normalized = prefs.clone();
    normalized.long_task_threshold_secs = normalized.long_task_threshold_secs.clamp(5, 600);
    normalized.cooldown_secs = normalized.cooldown_secs.clamp(10, 3600);
    normalized.max_alerts_per_minute = normalized.max_alerts_per_minute.clamp(1, 20);
    normalized.quiet_hours.start_hour %= 24;
    normalized.quiet_hours.end_hour %= 24;
    store.set_kv(KV_NOTIFICATION_PREFS, &serde_json::to_value(&normalized)?)?;
    Ok(normalized)
}

pub fn patch_notification_preferences(
    store: &Store,
    patch: &Value,
) -> Result<NotificationPreferences, StoreError> {
    let mut prefs = load_notification_preferences(store);
    if let Some(v) = patch.get("enabled").and_then(Value::as_bool) {
        prefs.enabled = v;
    }
    if let Some(tiers) = patch.get("tiers").and_then(Value::as_object) {
        if let Some(v) = tiers.get("critical").and_then(Value::as_bool) {
            prefs.tiers.critical = v;
        }
        if let Some(v) = tiers.get("actionable").and_then(Value::as_bool) {
            prefs.tiers.actionable = v;
        }
        if let Some(v) = tiers.get("digest").and_then(Value::as_bool) {
            prefs.tiers.digest = v;
        }
    }
    if let Some(v) = patch.get("sound_for_critical").and_then(Value::as_bool) {
        prefs.sound_for_critical = v;
    }
    if let Some(v) = patch.get("long_task_threshold_secs").and_then(Value::as_u64) {
        prefs.long_task_threshold_secs = v as u32;
    }
    if let Some(v) = patch.get("cooldown_secs").and_then(Value::as_u64) {
        prefs.cooldown_secs = v as u32;
    }
    if let Some(v) = patch.get("max_alerts_per_minute").and_then(Value::as_u64) {
        prefs.max_alerts_per_minute = v as u32;
    }
    if let Some(qh) = patch.get("quiet_hours").and_then(Value::as_object) {
        if let Some(v) = qh.get("enabled").and_then(Value::as_bool) {
            prefs.quiet_hours.enabled = v;
        }
        if let Some(v) = qh.get("start_hour").and_then(Value::as_u64) {
            prefs.quiet_hours.start_hour = (v % 24) as u8;
        }
        if let Some(v) = qh.get("end_hour").and_then(Value::as_u64) {
            prefs.quiet_hours.end_hour = (v % 24) as u8;
        }
        if let Some(v) = qh.get("allow_critical").and_then(Value::as_bool) {
            prefs.quiet_hours.allow_critical = v;
        }
    }
    save_notification_preferences(store, &prefs)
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

pub fn load_client_focus(store: &Store) -> ClientFocusState {
    store
        .get_kv(KV_NOTIFICATION_FOCUS)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Evaluate and persist a candidate notification through the 5-stage anti-spam pipeline.
pub fn dispatch_notification(
    store: &Store,
    candidate: NotificationCandidate,
    locale: Option<&str>,
) -> Result<NotificationDispatchDecision, StoreError> {
    let current_hour = Local::now().hour() as u8;
    dispatch_notification_at(store, candidate, locale, now_ms(), current_hour)
}

/// Deterministic variant with explicit `ts_ms` and `local_hour` for unit testing.
pub fn dispatch_notification_at(
    store: &Store,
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

    let prefs = load_notification_preferences(store);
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

    // Short turns below threshold are silent and never clutter the inbox.
    if candidate.kind == NotificationKind::LongTurnCompleted {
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
        merged.count = merged.count.saturating_add(1);
        merged.updated_at_ms = ts_ms;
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
        let focus = load_client_focus(store);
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
        let mut recent_ts: Vec<i64> = store
            .get_kv(KV_NOTIFICATION_RATE_LOG)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        recent_ts.retain(|&t| ts_ms.saturating_sub(t) < 60_000);
        if recent_ts.len() >= prefs.max_alerts_per_minute as usize {
            should_alert_os = false;
            play_sound = false;
            suppressed_reason = Some("global_rate_limit".to_string());
        } else {
            recent_ts.push(ts_ms);
            let _ = store.set_kv(KV_NOTIFICATION_RATE_LOG, &json!(recent_ts));
        }
    }

    if should_alert_os {
        record.os_alerted = true;
        record.last_os_alert_ms = ts_ms;
    }

    store.put_module_record(KIND_NOTIFICATION_ITEM, &record.id, &record)?;
    prune_old_notifications(store)?;

    Ok(NotificationDispatchDecision {
        stored: true,
        should_alert_os,
        play_sound,
        suppressed_reason,
        item: Some(render_notification(&record, locale)),
    })
}

fn prune_old_notifications(store: &Store) -> Result<(), StoreError> {
    let mut items = store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?;
    if items.len() <= MAX_INBOX_ITEMS {
        return Ok(());
    }
    // Keep newest unread first, then newest read; delete overflow.
    items.sort_by(|a, b| {
        a.is_read
            .cmp(&b.is_read)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
    });
    for excess in items.into_iter().skip(MAX_INBOX_ITEMS) {
        let _ = store.delete_module_record(KIND_NOTIFICATION_ITEM, &excess.id);
    }
    Ok(())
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
}

pub fn delete_notification(store: &Store, id: &str) -> Result<bool, StoreError> {
    store.delete_module_record(KIND_NOTIFICATION_ITEM, id)
}

pub fn clear_notifications(store: &Store) -> Result<usize, StoreError> {
    let records = store.list_module_records::<NotificationRecord>(KIND_NOTIFICATION_ITEM)?;
    let mut deleted = 0usize;
    for rec in records {
        if store.delete_module_record(KIND_NOTIFICATION_ITEM, &rec.id)? {
            deleted += 1;
        }
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> Store {
        Store::open_in_memory().expect("open in-memory store")
    }

    fn make_candidate(
        kind: NotificationKind,
        dedupe: &str,
        collapse: &str,
        conv_id: Option<&str>,
    ) -> NotificationCandidate {
        let mut params = BTreeMap::new();
        params.insert("title".to_string(), "Auth Refactor".to_string());
        params.insert("detail".to_string(), "cargo test --locked".to_string());
        NotificationCandidate {
            kind,
            dedupe_key: dedupe.to_string(),
            collapse_key: collapse.to_string(),
            conversation_id: conv_id.map(str::to_string),
            run_id: None,
            params,
            duration_secs: Some(30),
            source_tag: None,
        }
    }

    #[test]
    fn all_nine_locales_render_every_kind_single_and_multi_without_leaked_placeholders() {
        for loc in SUPPORTED_LOCALES {
            assert_eq!(normalize_locale(Some(loc)), loc);
            for kind in NotificationKind::ALL {
                for count in [1u32, 3u32] {
                    let mut params = BTreeMap::new();
                    params.insert("title".into(), "Payment Service".into());
                    params.insert("detail".into(), "Verify tests".into());
                    let rec = NotificationRecord {
                        id: "ntf_test".into(),
                        kind,
                        tier: kind.default_tier(),
                        dedupe_key: "d1".into(),
                        collapse_key: "c1".into(),
                        conversation_id: Some("conv_1".into()),
                        run_id: None,
                        count,
                        params,
                        is_read: false,
                        os_alerted: false,
                        last_os_alert_ms: 0,
                        created_at_ms: 1000,
                        updated_at_ms: 1000,
                    };
                    let out = render_notification(&rec, Some(loc));
                    assert!(!out.title.trim().is_empty(), "empty title for {loc}/{kind:?}/{count}");
                    assert!(!out.body.trim().is_empty(), "empty body for {loc}/{kind:?}/{count}");
                    assert!(!out.title.contains('{'), "unexpanded placeholder in title: {}", out.title);
                    assert!(!out.body.contains('{'), "unexpanded placeholder in body: {}", out.body);
                }
            }
        }
    }

    #[test]
    fn passive_health_and_holiday_sources_are_hard_blocked() {
        let store = test_store();
        for blocked in ["health", "steps", "holiday", "festival", "calendar", "birthday", "delegation_accepted", "cancelled"] {
            assert!(is_blocked_passive_source(blocked));
            let mut c = make_candidate(NotificationKind::LongTurnCompleted, "d", "c", None);
            c.source_tag = Some(blocked.to_string());
            let dec = dispatch_notification_at(&store, c, Some("zh-Hans"), 10_000, 14).unwrap();
            assert!(!dec.stored);
            assert!(!dec.should_alert_os);
            assert_eq!(dec.suppressed_reason.as_deref(), Some("blocked_passive_source"));
        }
    }

    #[test]
    fn anti_spam_pipeline_enforces_focus_collapse_cooldown_rate_limit_and_quiet_hours() {
        let store = test_store();

        // 1. Short turn below 15s threshold is silently dropped.
        let mut short = make_candidate(NotificationKind::LongTurnCompleted, "short_1", "conv:1", Some("conv_1"));
        short.duration_secs = Some(4);
        let d_short = dispatch_notification_at(&store, short, Some("zh-Hans"), 100_000, 14).unwrap();
        assert!(!d_short.stored);
        assert_eq!(d_short.suppressed_reason.as_deref(), Some("short_turn_below_threshold"));

        // 2. Foreground focus suppresses OS alert for the active conversation, but still stores in inbox.
        let _ = store.set_kv(
            KV_NOTIFICATION_FOCUS,
            &serde_json::to_value(ClientFocusState {
                app_focused: true,
                active_conversation_id: Some("conv_active".into()),
                updated_at_ms: 100_000,
            })
            .unwrap(),
        );
        let c_focused = make_candidate(
            NotificationKind::ApprovalRequired,
            "appr_1",
            "appr:conv_active",
            Some("conv_active"),
        );
        let d_focused = dispatch_notification_at(&store, c_focused, Some("zh-Hans"), 105_000, 14).unwrap();
        assert!(d_focused.stored);
        assert!(!d_focused.should_alert_os);
        assert_eq!(d_focused.suppressed_reason.as_deref(), Some("foreground_conversation_focused"));

        // 3. Actionable item on another conversation alerts OS silently, and a second one within 60s
        //    merges in-place (count = 2) and is suppressed by scope_cooldown.
        let c_orch1 = make_candidate(
            NotificationKind::OrchestrationReadyToMerge,
            "orch_w1",
            "orch:run_1",
            Some("conv_bg"),
        );
        let d_orch1 = dispatch_notification_at(&store, c_orch1, Some("zh-Hans"), 200_000, 14).unwrap();
        assert!(d_orch1.stored);
        assert!(d_orch1.should_alert_os);
        assert!(!d_orch1.play_sound);
        assert_eq!(d_orch1.item.as_ref().unwrap().count, 1);

        let c_orch2 = make_candidate(
            NotificationKind::OrchestrationReadyToMerge,
            "orch_w2",
            "orch:run_1",
            Some("conv_bg"),
        );
        let d_orch2 = dispatch_notification_at(&store, c_orch2, Some("zh-Hans"), 210_000, 14).unwrap();
        assert!(d_orch2.stored);
        assert!(!d_orch2.should_alert_os);
        assert_eq!(d_orch2.suppressed_reason.as_deref(), Some("scope_cooldown"));
        assert_eq!(d_orch2.item.as_ref().unwrap().count, 2);

        // 4. Switching locale dynamically re-renders the stored record!
        let (ja_items, unread) = list_notifications(&store, Some("ja"), false, None, 20).unwrap();
        assert_eq!(unread, 2);
        assert!(ja_items.iter().any(|i| i.locale == "ja" && i.count == 2 && i.title.contains("2")));

        // 5. Quiet hours suppress actionable alerts, while allowing critical silently.
        patch_notification_preferences(
            &store,
            &json!({"quiet_hours": {"enabled": true, "start_hour": 22, "end_hour": 8, "allow_critical": true}}),
        )
        .unwrap();
        let c_night_act = make_candidate(NotificationKind::RunFailed, "fail_night", "fail:conv_2", Some("conv_2"));
        let d_night_act = dispatch_notification_at(&store, c_night_act, Some("en"), 300_000, 23).unwrap();
        assert!(d_night_act.stored);
        assert!(!d_night_act.should_alert_os);
        assert_eq!(d_night_act.suppressed_reason.as_deref(), Some("quiet_hours"));

        let c_night_crit = make_candidate(NotificationKind::ApprovalRequired, "appr_night", "appr:conv_2", Some("conv_2"));
        let d_night_crit = dispatch_notification_at(&store, c_night_crit, Some("en"), 305_000, 23).unwrap();
        assert!(d_night_crit.stored);
        assert!(d_night_crit.should_alert_os);
        assert!(!d_night_crit.play_sound); // muted during quiet hours
    }
}

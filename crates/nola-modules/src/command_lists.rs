// SPDX-License-Identifier: AGPL-3.0-only
//! What the listing commands show. Core, the terminal and messaging channels
//! all print these lists, so `/skills` says the same everywhere.

use std::path::Path;

use nola_store::{Store, StoreError};
use nola_types::commands::Text;
use nola_types::conversation_access::BotCapabilities;
use nola_types::locale::LOCALE_CODES;
use nola_types::ToolSpec;
use serde_json::Value;

use crate::ModulesSuite;

/// Longer results are cut, so one command cannot flood a chat.
pub const MAX_BYTES: usize = 16 * 1024;

pub const ON: Text = ["On", "已开启", "已開啟", "オン", "켜짐", "Ein", "Activado", "Activé", "Включено", "Ativado", "تشغيل", "Attivato", "चालू", "Aktif"];
pub const OFF: Text = ["Off", "已关闭", "已關閉", "オフ", "꺼짐", "Aus", "Desactivado", "Désactivé", "Отключено", "Desativado", "إيقاف", "Disattivato", "बंद", "Nonaktif"];
pub const RUNNING: Text = ["Running", "运行中", "執行中", "実行中", "실행 중", "Läuft", "En curso", "En cours", "Выполняется", "Em execução", "قيد التشغيل", "In esecuzione", "चल रहा है", "Berjalan"];
pub const COMPLETED: Text = ["Completed", "已完成", "已完成", "完了", "완료", "Fertig", "Completado", "Terminé", "Завершено", "Concluído", "مكتمل", "Completato", "पूर्ण हुआ", "Selesai"];
pub const FAILED: Text = ["Failed", "失败", "失敗", "失敗", "실패", "Fehlgeschlagen", "Fallido", "Échec", "Ошибка", "Falhou", "فشل", "Non riuscito", "विफल", "Gagal"];
pub const STOPPED: Text = ["Stopped", "已停止", "已停止", "停止済み", "중지됨", "Gestoppt", "Detenido", "Arrêté", "Остановлено", "Parado", "متوقف", "Interrotto", "रुका हुआ", "Dihentikan"];
pub const INTERRUPTED: Text = ["Interrupted", "已中断", "已中斷", "中断", "중단됨", "Unterbrochen", "Interrumpido", "Interrompu", "Прервано", "Interrompido", "تمت المقاطعة", "Interrotto", "रोका गया", "Diinterupsi"];
pub const CANCELLING: Text = ["Stopping", "正在停止", "正在停止", "停止中", "중지 중", "Wird gestoppt", "Deteniendo", "Arrêt en cours", "Остановка", "Interrompendo", "جارٍ الإيقاف", "Arresto in corso", "रोका जा रहा है", "Menghentikan"];
pub const PENDING: Text = ["Queued", "等待执行", "等待執行", "待機中", "대기 중", "In Warteschlange", "En cola", "En attente", "В очереди", "Na fila", "في قائمة الانتظار", "In coda", "कतार में", "Dalam antrean"];
pub const WAITING: Text = ["Waiting for input", "等待确认", "等待確認", "入力待ち", "입력 대기 중", "Wartet auf Eingabe", "Esperando respuesta", "En attente de saisie", "Ожидание ввода", "Aguardando entrada", "في انتظار الإدخال", "In attesa di input", "इनपुट की प्रतीक्षा है", "Menunggu input"];
pub const PAUSED: Text = ["Paused", "已暂停", "已暫停", "一時停止中", "일시 정지됨", "Pausiert", "En pausa", "En pause", "Приостановлено", "Pausado", "متوقف مؤقتًا", "In pausa", "रोका गया", "Dijeda"];
pub const SCHEDULED: Text = ["Scheduled", "已安排", "已排程", "予定済み", "예약됨", "Geplant", "Programado", "Planifié", "Запланировано", "Agendado", "مجدول", "Pianificato", "शेड्यूल किया गया", "Terjadwal"];
pub const TIMED_OUT: Text = ["Timed out", "已超时", "已逾時", "タイムアウト", "시간 초과", "Zeitüberschreitung", "Tiempo agotado", "Délai dépassé", "Время истекло", "Tempo esgotado", "انتهت المهلة", "Tempo scaduto", "समय समाप्त", "Waktu habis"];
pub const DRAFT: Text = ["Draft", "草稿", "草稿", "下書き", "초안", "Entwurf", "Borrador", "Brouillon", "Черновик", "Rascunho", "مسودة", "Bozza", "ड्राफ़्ट", "Draf"];
pub const APPROVED: Text = ["Approved", "已批准", "已核准", "承認済み", "승인됨", "Genehmigt", "Aprobado", "Approuvé", "Одобрено", "Aprovado", "تمت الموافقة", "Approvato", "अनुमोदित", "Disetujui"];
pub const TRUNCATED: Text = ["Only part of the result is shown.", "内容较长，仅显示部分结果。", "內容較長，只顯示部分結果。", "結果の一部のみ表示しています。", "결과의 일부만 표시됩니다.", "Nur ein Teil des Ergebnisses wird angezeigt.", "Solo se muestra parte del resultado.", "Seule une partie du résultat est affichée.", "Показана только часть результата.", "Apenas parte do resultado é exibida.", "تم عرض جزء من النتيجة فقط.", "È mostrata solo una parte del risultato.", "परिणाम का केवल एक हिस्सा दिखाया गया है।", "Hanya sebagian hasil yang ditampilkan."];

const PROPOSED: Text = ["Waiting for approval", "待批准", "待核准", "承認待ち", "승인 대기 중", "Wartet auf Freigabe", "Pendiente de aprobación", "En attente d'approbation", "Ожидает одобрения", "Aguardando aprovação", "في انتظار الموافقة", "In attesa di approvazione", "अनुमोदन की प्रतीक्षा है", "Menunggu persetujuan"];
const REJECTED: Text = ["Rejected", "已拒绝", "已拒絕", "却下済み", "거절됨", "Abgelehnt", "Rechazado", "Refusé", "Отклонено", "Rejeitado", "مرفوض", "Rifiutato", "अस्वीकृत", "Ditolak"];
const NO_TOOLS: Text = ["No matching tools.", "没有匹配的工具。", "沒有符合的工具。", "一致するツールはありません。", "일치하는 도구가 없습니다.", "Keine passenden Werkzeuge.", "No hay herramientas coincidentes.", "Aucun outil correspondant.", "Нет подходящих инструментов.", "Nenhuma ferramenta correspondente.", "لا توجد أدوات مطابقة.", "Nessuno strumento corrispondente.", "कोई मेल खाने वाला टूल नहीं।", "Tidak ada alat yang cocok."];
const NO_SKILLS: Text = ["No skills available.", "暂无可用技能。", "尚無可用技能。", "利用可能なスキルはありません。", "사용 가능한 스킬이 없습니다.", "Keine Fähigkeiten verfügbar.", "No hay habilidades disponibles.", "Aucune compétence disponible.", "Нет доступных навыков.", "Nenhuma habilidade disponível.", "لا توجد مهارات متاحة.", "Nessuna competenza disponibile.", "कोई कौशल उपलब्ध नहीं है।", "Tidak ada keahlian yang tersedia."];
const NO_MEMORY: Text = ["No matching memory entries.", "没有匹配的长期记忆。", "沒有符合的長期記憶。", "一致する記憶はありません。", "일치하는 장기 기억이 없습니다.", "Keine passenden Erinnerungen.", "No hay recuerdos coincidentes.", "Aucun souvenir correspondant.", "Нет подходящих записей памяти.", "Nenhuma entrada de memória correspondente.", "لا توجد إدخالات ذاكرة مطابقة.", "Nessuna voce di memoria corrispondente.", "कोई मेल खाने वाली मेमोरी प्रविष्टि नहीं मिली।", "Tidak ada entri memori yang cocok."];
const NO_MCP: Text = ["No MCP servers configured.", "暂无 MCP 服务。", "尚無 MCP 服務。", "MCP サーバーが設定されていません。", "설정된 MCP 서버가 없습니다.", "Keine MCP-Server eingerichtet.", "No hay servidores MCP configurados.", "Aucun serveur MCP configuré.", "Серверы MCP не настроены.", "Nenhum servidor MCP configurado.", "لا توجد خوادم MCP مُكوّنة.", "Nessun server MCP configurato.", "कोई MCP सर्वर कॉन्फ़िगर नहीं है।", "Tidak ada server MCP yang dikonfigurasi."];
const NO_GOALS: Text = ["No autonomous goals yet.", "暂无自主目标。", "尚無自主目標。", "自律目標はありません。", "자율 목표가 없습니다.", "Keine autonomen Ziele.", "No hay objetivos autónomos.", "Aucun objectif autonome.", "Нет автономных целей.", "Nenhuma meta autônoma ainda.", "لا توجد أهداف ذاتية بعد.", "Nessun obiettivo autonomo ancora presente.", "अभी कोई स्वायत्त लक्ष्य नहीं हैं।", "Belum ada tujuan otonom."];
const NEEDS_SIGN_IN: Text = ["needs sign-in", "需要登录", "需要登入", "サインインが必要", "로그인 필요", "Anmeldung nötig", "requiere iniciar sesión", "connexion requise", "нужен вход", "precisa de login", "يلزم تسجيل الدخول", "accesso richiesto", "साइन-इन ज़रूरी", "perlu masuk"];
const UNREACHABLE: Text = ["unavailable", "不可用", "無法使用", "利用不可", "사용할 수 없음", "nicht verfügbar", "no disponible", "indisponible", "недоступно", "indisponível", "غير متاح", "non disponibile", "अनुपलब्ध", "tidak tersedia"];

/// How a list looks: the column of `Text` and how much fits.
#[derive(Clone, Copy)]
pub struct Lists {
    pub language: usize,
    pub rows: usize,
    pub detail: usize,
}

pub fn single_line(value: &str, limit: usize) -> String {
    let mut chars = value.trim().chars();
    let mut out = String::new();
    for c in chars.by_ref().take(limit) {
        out.push(if c.is_control() { ' ' } else { c });
    }
    if chars.next().is_some() { out.push('…'); }
    out
}

/// The word for a stored status. An unknown one is shown as it is.
pub fn status(value: &str, language: usize) -> &str {
    let text = match value {
        "completed" | "succeeded" | "done" | "sealed" => COMPLETED,
        "running" | "active" => RUNNING,
        "stopped" | "canceled" | "cancelled" => STOPPED,
        "interrupted" => INTERRUPTED,
        "failed" => FAILED,
        "cancelling" => CANCELLING,
        "queued" | "pending" => PENDING,
        "needs_user" | "waiting" | "waiting_interaction" => WAITING,
        "paused" => PAUSED,
        "scheduled" => SCHEDULED,
        "timed_out" => TIMED_OUT,
        "draft" => DRAFT,
        "approved" => APPROVED,
        "proposed" => PROPOSED,
        "rejected" => REJECTED,
        _ => return value,
    };
    text[language]
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter().find_map(|key| value[*key].as_str().filter(|text| !text.is_empty())).unwrap_or("")
}

impl Lists {
    pub fn pick(self, text: Text) -> &'static str { text[self.language] }

    pub fn row(self, id: &str, name: &str, detail: &str) -> String {
        let mut row = format!("• {}", single_line(name, 96));
        if !id.is_empty() && id != name {
            row.push_str(&format!("  ({})", single_line(id, 100)));
        }
        if !detail.is_empty() {
            row.push_str(&format!(" — {}", single_line(detail, self.detail)));
        }
        row
    }

    /// The rows that fit, or `empty` when there are none.
    pub fn show(self, rows: impl IntoIterator<Item = String>, empty: Text) -> String {
        let mut output = String::new();
        for (index, row) in rows.into_iter().enumerate() {
            if index >= self.rows || output.len() + row.len() + 4 > MAX_BYTES {
                output.push('\n');
                output.push_str(self.pick(TRUNCATED));
                break;
            }
            if index != 0 { output.push('\n'); }
            output.push_str(&row);
        }
        if output.is_empty() { self.pick(empty).to_owned() } else { output }
    }

    fn toggle(self, on: bool) -> &'static str { self.pick(if on { ON } else { OFF }) }

    pub fn mcp(self, store: &Store, workspace: &Path, limits: &BotCapabilities) -> Result<String, StoreError> {
        let servers = crate::local_models_plugins::effective_mcp_servers(store, workspace)?;
        Ok(self.show(servers.iter().filter(|s| limits.allows_mcp(&s.id)).map(|s| {
            // What the last contact showed says more than the switch.
            let state = store.get_kv(&nola_store::db::mcp_status_key(&s.id)).ok().flatten().unwrap_or_default();
            let detail = match state["availability"].as_str().filter(|_| s.enabled) {
                Some("authorization_required") => self.pick(NEEDS_SIGN_IN),
                Some("unavailable") => self.pick(UNREACHABLE),
                _ => self.toggle(s.enabled),
            };
            self.row(&s.id, &s.name, detail)
        }), NO_MCP))
    }

    /// What the servers offered when they were last asked. An empty `server` means all.
    pub fn mcp_tools(self, store: &Store, workspace: &Path, server: &str) -> Result<String, StoreError> {
        let mut tools = Vec::new();
        for one in crate::local_models_plugins::effective_mcp_servers(store, workspace)?.iter().filter(|s| s.enabled && (server.is_empty() || s.id == server)) {
            let state = store.get_kv(&nola_store::db::mcp_status_key(&one.id))?.unwrap_or_default();
            for (name, about) in state["tools"].as_object().into_iter().flatten() {
                tools.push(self.row(&one.id, name, field(about, &["description"])));
            }
        }
        Ok(self.show(tools.into_iter(), NO_TOOLS))
    }

    pub fn skills(self, store: &Store, workspace: &Path, home: Option<&Path>, limits: &BotCapabilities) -> Result<String, StoreError> {
        let mut skills = crate::skills::try_discover_skills(store, workspace, home, true)?;
        skills.retain(|s| s["id"].as_str().is_some_and(|id| crate::skills::allowed(limits, id)));
        let of = |kind: &Value| skills.iter().filter(|s| if s["source"] == "builtin" { s["category"] == *kind } else { kind == crate::shipped_skills::OWN }).collect::<Vec<_>>();
        let kinds: Vec<_> = crate::shipped_skills::CATEGORIES.iter().map(|kind| (kind, of(&kind["id"]))).filter(|(_, skills)| !skills.is_empty()).collect();
        let mut rows = Vec::new();
        for (kind, skills) in &kinds {
            for (at, s) in skills.iter().enumerate() {
                let detail = if s["enabled"] == false { self.toggle(false) } else { self.skill_text(s, "summary", "description") };
                let row = self.row(field(s, &["id"]), self.skill_text(s, "display_name", "name"), detail);
                // The name of the kind stands above its first Skill. One kind alone needs no name.
                if at > 0 || kinds.len() == 1 { rows.push(row); continue; }
                let gap = if rows.is_empty() { "" } else { "\n" };
                rows.push(format!("{gap}{}\n{row}", kind["title"][LOCALE_CODES[self.language]].as_str().unwrap_or_default()));
            }
        }
        Ok(self.show(rows, NO_SKILLS))
    }

    /// A shipped Skill has its name and summary in every language.
    pub fn skill_text<'a>(&self, skill: &'a Value, text: &str, plain: &str) -> &'a str {
        skill["localized"][text][LOCALE_CODES[self.language]].as_str().unwrap_or_else(|| field(skill, &[plain, "id"]))
    }

    /// Without words, the latest memories. Sensitive ones stay out of the list.
    pub fn memory(self, store: &Store, words: &str) -> Result<String, StoreError> {
        let filter = crate::MemorySearchFilter { exclude_sensitive: true, ..Default::default() };
        let found = crate::search_memory_v2(store, words, &filter, self.rows.min(15))?;
        Ok(self.show(found.iter().map(|m| {
            let title = if m.item.title.trim().is_empty() { &m.item.id } else { &m.item.title };
            self.row("", title, &m.item.content)
        }), NO_MEMORY))
    }

    pub fn tools(self, specs: &[ToolSpec]) -> String {
        self.show(specs.iter().map(|s| self.row("", &s.schema.name, s.schema.description.lines().next().unwrap_or(""))), NO_TOOLS)
    }

    pub fn goals(self, suite: &ModulesSuite) -> Result<String, StoreError> {
        let goals = suite.list_records::<Value>(crate::goals_sops::KIND_GOAL)?;
        Ok(self.show(goals.iter().filter(|g| g["deleted_at_ms"].is_null()).map(|g| {
            let mut detail = status(field(g, &["status"]), self.language).to_owned();
            let question = field(g, &["needs_user_question"]);
            if !question.is_empty() { detail.push_str(&format!(": {question}")); }
            self.row(field(g, &["id"]), field(g, &["title", "name", "objective", "id"]), &detail)
        }), NO_GOALS))
    }
}

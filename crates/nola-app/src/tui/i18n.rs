// SPDX-License-Identifier: AGPL-3.0-only
//! Full 9-language internationalization (i18n) catalog for Nola CLI / TUI,
//! matching Nola's cross-platform locale set across macOS, iOS, Android, and Web:
//! `en`, `zh-Hans`, `zh-Hant`, `ja`, `ko`, `de`, `es`, `fr`, `ru`.

use nola_engine::TaskStatus;
use nola_types::{ModelProtocol, ModelRouteConfig, PermissionProfile, TokenUsage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum TuiLocale {
    En = 0,
    ZhHans = 1,
    ZhHant = 2,
    Ja = 3,
    Ko = 4,
    De = 5,
    Es = 6,
    Fr = 7,
    Ru = 8,
}

const LOCALE_CODES: [&str; 9] = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru"];
const LOCALE_NAMES: [&str; 9] = [
    "English", "简体中文", "繁體中文", "日本語", "한국어", "Deutsch", "Español", "Français", "Русский",
];

impl TuiLocale {
    pub(super) const ALL: [TuiLocale; 9] = [
        Self::En, Self::ZhHans, Self::ZhHant, Self::Ja, Self::Ko,
        Self::De, Self::Es, Self::Fr, Self::Ru,
    ];

    pub(super) fn code(self) -> &'static str { LOCALE_CODES[self as usize] }
    pub(super) fn native_name(self) -> &'static str { LOCALE_NAMES[self as usize] }

    pub(crate) fn detect() -> Self {
        Self::from_env()
    }

    pub(super) fn from_env() -> Self {
        if let Ok(val) = std::env::var("NOLA_LANG") {
            if !val.trim().is_empty() {
                return Self::from_lang_str(&val);
            }
        }
        for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
            if let Ok(val) = std::env::var(var) {
                let first = val.split(':').next().unwrap_or(&val).trim();
                if first.is_empty()
                    || first.eq_ignore_ascii_case("utf-8")
                    || first.eq_ignore_ascii_case("utf8")
                    || first.eq_ignore_ascii_case("c")
                    || first.eq_ignore_ascii_case("posix")
                    || first.eq_ignore_ascii_case("c.utf-8")
                {
                    continue;
                }
                return Self::from_lang_str(first);
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
            {
                if output.status.success() {
                    let raw = String::from_utf8_lossy(&output.stdout);
                    for line in raw.lines() {
                        let cleaned = line.trim().trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')').trim();
                        if !cleaned.is_empty() {
                            if let Some(loc) = Self::parse_explicit(cleaned) {
                                return loc;
                            }
                        }
                    }
                }
            }
            if let Ok(output) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLocale"])
                .output()
            {
                if output.status.success() {
                    let raw = String::from_utf8_lossy(&output.stdout);
                    if let Some(loc) = Self::parse_explicit(raw.trim()) {
                        return loc;
                    }
                }
            }
        }
        Self::En
    }

    pub(crate) fn from_env_or_override(explicit: Option<&str>, saved: Option<&str>) -> Self {
        for candidate in [explicit, saved].into_iter().flatten() {
            let raw = candidate.trim();
            if !raw.is_empty()
                && !raw.eq_ignore_ascii_case("system")
                && !raw.eq_ignore_ascii_case("auto")
            {
                return Self::from_lang_str(raw);
            }
        }
        Self::from_env()
    }

    pub(super) fn parse_explicit(raw: &str) -> Option<Self> {
        let cleaned = raw
            .trim()
            .split('.').next().unwrap_or("")
            .split('@').next().unwrap_or("")
            .replace('_', "-")
            .to_ascii_lowercase();
        match cleaned.as_str() {
            "en" | "english" => Some(Self::En),
            "zh" | "zh-hans" | "zh-cn" | "zh-sg" | "cn" | "sc" => Some(Self::ZhHans),
            "zh-hant" | "zh-tw" | "zh-hk" | "zh-mo" | "tw" | "hk" | "tc" => Some(Self::ZhHant),
            "ja" | "ja-jp" | "jp" | "japanese" => Some(Self::Ja),
            "ko" | "ko-kr" | "kr" | "korean" => Some(Self::Ko),
            "de" | "de-de" | "de-at" | "de-ch" | "german" => Some(Self::De),
            "es" | "es-es" | "es-mx" | "es-419" | "spanish" => Some(Self::Es),
            "fr" | "fr-fr" | "fr-ca" | "fr-ch" | "french" => Some(Self::Fr),
            "ru" | "ru-ru" | "russian" => Some(Self::Ru),
            s if s.starts_with("en-") => Some(Self::En),
            s if s.starts_with("zh-hant") || s.starts_with("zh-tw")
                || s.starts_with("zh-hk") || s.starts_with("zh-mo") => Some(Self::ZhHant),
            s if s.starts_with("zh") => Some(Self::ZhHans),
            s if s.starts_with("ja-") => Some(Self::Ja),
            s if s.starts_with("ko-") => Some(Self::Ko),
            s if s.starts_with("de-") => Some(Self::De),
            s if s.starts_with("es-") => Some(Self::Es),
            s if s.starts_with("fr-") => Some(Self::Fr),
            s if s.starts_with("ru-") => Some(Self::Ru),
            _ => None,
        }
    }

    pub(crate) fn from_lang_str(raw: &str) -> Self {
        Self::parse_explicit(raw).unwrap_or(Self::En)
    }

    /// Translate an English UI string key into the active locale.
    /// `zh_hans` is accepted directly for `ZhHans`; all other 7 non-English locales
    /// resolve through the canonical 9-language catalog below.
    pub(super) fn t<'a>(self, en: &'a str, zh_hans: &'a str) -> &'a str {
        match self {
            Self::En => en,
            Self::ZhHans => zh_hans,
            other => lookup_catalog(en, other).unwrap_or(en),
        }
    }

    pub(crate) fn pick<'a>(self, rows: [&'a str; 9]) -> &'a str {
        rows[self as usize]
    }

    pub(crate) fn unavailable_model(self) -> &'static str {
        self.pick([
            "The selected model or connection is unavailable. Choose another model.",
            "所选模型或连接不可用，请选择其他模型。",
            "所選模型或連線無法使用，請選擇其他模型。",
            "選択したモデルまたは接続を利用できません。別のモデルを選択してください。",
            "선택한 모델 또는 연결을 사용할 수 없습니다. 다른 모델을 선택하세요.",
            "Das gewählte Modell oder die Verbindung ist nicht verfügbar. Wähle ein anderes Modell.",
            "El modelo o la conexión no están disponibles. Elige otro modelo.",
            "Le modèle ou la connexion est indisponible. Choisissez un autre modèle.",
            "Выбранная модель или подключение недоступны. Выберите другую модель.",
        ])
    }

    pub(super) fn queue_hint(self, count: usize, paused: bool) -> String {
        let rows = if paused {
            [
                "Queue paused ({n}). /now sends only the first message.",
                "队列已暂停（{n} 条）。输入 /now 只发送第一条。",
                "佇列已暫停（{n} 則）。輸入 /now 只傳送第一則。",
                "送信待ち {n} 件を一時停止中。/now で先頭の 1 件だけ送信します。",
                "대기열이 일시 중지되었습니다({n}개). /now 로 첫 메시지만 보냅니다.",
                "Warteschlange pausiert ({n}). /now sendet nur die erste Nachricht.",
                "Cola en pausa ({n}). /now envía solo el primer mensaje.",
                "File en pause ({n}). /now envoie uniquement le premier message.",
                "Очередь приостановлена ({n}). /now отправит только первое сообщение.",
            ]
        } else {
            [
                "Queued ({n}). /now interrupts the reply and sends the first message.",
                "已排队（{n} 条）。输入 /now 可中断当前回复并发送第一条。",
                "已排入佇列（{n} 則）。輸入 /now 可中斷目前回覆並傳送第一則。",
                "送信待ち {n} 件。/now で応答を中断し、先頭のメッセージを送信します。",
                "대기 중({n}개). /now 로 답변을 중단하고 첫 메시지를 보냅니다.",
                "In der Warteschlange ({n}). /now unterbricht die Antwort und sendet die erste Nachricht.",
                "En cola ({n}). /now interrumpe la respuesta y envía el primer mensaje.",
                "En attente ({n}). /now interrompt la réponse et envoie le premier message.",
                "В очереди ({n}). /now прервёт ответ и отправит первое сообщение.",
            ]
        };
        self.fmt(rows, &[("{n}", &count.to_string())])
    }

    pub(super) fn interrupt_and_send(self) -> &'static str {
        self.pick([
            "Interrupting the reply to send this message…", "正在中断回复并发送这条消息…", "正在中斷回覆並傳送這則訊息…",
            "応答を中断してこのメッセージを送信します…", "답변을 중단하고 이 메시지를 보내는 중…",
            "Die Antwort wird unterbrochen, um diese Nachricht zu senden…", "Interrumpiendo la respuesta para enviar este mensaje…",
            "Interruption de la réponse pour envoyer ce message…", "Прерываю ответ для отправки сообщения…",
        ])
    }

    pub(super) fn continuity_error(self, (code, detail): crate::continuity::Error) -> String {
        if !detail.is_empty() && code != detail {
            return detail;
        }
        self.pick(match code {
            "conversation_locked" | "handoff_expired" => [
                "Hand this chat back from the other device to continue here.",
                "请先在另一台设备上归还会话，再在这里继续。", "請先在另一部裝置上交還對話，再在這裡繼續。",
                "もう一方の端末で会話を返してから、ここで続けてください。", "다른 기기에서 대화를 돌려준 후 여기에서 계속하세요.",
                "Gib den Chat auf dem anderen Gerät zurück, um hier fortzufahren.",
                "Devuelve el chat desde el otro dispositivo para continuar aquí.",
                "Rendez la main depuis l’autre appareil pour continuer ici.",
                "Верните чат с другого устройства, чтобы продолжить здесь.",
            ],
            "conversation_busy" | "revision_conflict" => [
                "The chat is changing. Wait for the current task to finish and try again.",
                "会话正在更新，请等当前任务结束后重试。", "對話正在更新，請等目前的工作結束後再試。",
                "会話を更新中です。タスクの完了後にもう一度お試しください。", "대화가 업데이트 중입니다. 현재 작업이 끝난 후 다시 시도하세요.",
                "Der Chat wird aktualisiert. Versuche es nach der aktuellen Aufgabe erneut.",
                "El chat se está actualizando. Vuelve a intentarlo al terminar la tarea.",
                "La discussion est en cours de mise à jour. Réessayez une fois la tâche terminée.",
                "Чат обновляется. Повторите попытку после завершения задачи.",
            ],
            _ => [
                "Couldn’t read the chat. Reopen it and try again.",
                "无法读取会话，请重新打开后重试。", "無法讀取對話，請重新開啟後再試。",
                "会話を読み込めません。開き直してお試しください。", "대화를 읽을 수 없습니다. 다시 열고 시도하세요.",
                "Der Chat konnte nicht geladen werden. Öffne ihn erneut.",
                "No se pudo leer el chat. Ábrelo de nuevo e inténtalo otra vez.",
                "Impossible de lire la discussion. Rouvrez-la et réessayez.",
                "Не удалось прочитать чат. Откройте его заново и повторите попытку.",
            ],
        }).into()
    }

    pub(super) fn queue_error(self, code: &str) -> &'static str {
        self.pick(match code {
            "empty" => [
                "No messages are queued. Use /now <text> to send a new message.", "队列为空。输入 /now <消息> 可立即发送新消息。",
                "佇列為空。輸入 /now <訊息> 可立即傳送新訊息。", "送信待ちはありません。/now <本文> で新しいメッセージを送信できます。",
                "대기열이 비어 있습니다. /now <내용> 으로 새 메시지를 보내세요.", "Die Warteschlange ist leer. /now <Text> sendet eine neue Nachricht.",
                "La cola está vacía. Usa /now <texto> para enviar un mensaje nuevo.", "File vide. /now <texte> envoie un nouveau message.",
                "Очередь пуста. Для отправки нового сообщения введите /now <текст>.",
            ],
            "queue_full" => [
                "Queue full. Your draft is still in the editor.", "队列已满，草稿已留在输入框。", "佇列已滿，草稿已留在輸入欄。",
                "待ち行列がいっぱいです。下書きは入力欄に残っています。", "대기열이 가득 찼습니다. 초안은 입력란에 남아 있습니다.",
                "Die Warteschlange ist voll. Dein Entwurf bleibt im Eingabefeld.", "La cola está llena. El borrador sigue en el editor.",
                "File pleine. Votre brouillon reste dans le champ de saisie.", "Очередь заполнена. Черновик остался в поле ввода.",
            ],
            _ => [
                "The turn or queue changed. Nothing was sent. Check the queue and try again.",
                "当前回复或队列已变化，消息未发送。请检查队列后重试。", "目前回覆或佇列已變更，訊息未傳送。請檢查佇列後再試。",
                "応答または送信待ちの内容が変わりました。未送信です。キューを確認して再試行してください。",
                "답변이나 대기열이 변경되어 보내지 않았습니다. 대기열을 확인하고 다시 시도하세요.",
                "Antwort oder Warteschlange geändert. Nichts gesendet. Prüfe die Warteschlange und versuche es erneut.",
                "Cambió la respuesta o la cola. No se envió nada. Revisa la cola e inténtalo de nuevo.",
                "La réponse ou la file a changé. Rien n’a été envoyé. Vérifiez la file et réessayez.",
                "Ответ или очередь изменились. Сообщение не отправлено. Проверьте очередь и повторите попытку.",
            ],
        })
    }

    pub(crate) fn fmt(self, templates: [&str; 9], args: &[(&str, &str)]) -> String {
        let mut out = templates[self as usize].to_string();
        for (k, v) in args {
            out = out.replace(k, v);
        }
        out
    }

    pub(super) fn effort_label(self, effort: Option<&str>) -> &'static str {
        const AUTO: [&str; 9] = ["auto", "自动", "自動", "自動", "자동", "auto", "auto", "auto", "авто"];
        const NONE: [&str; 9] = ["none", "关", "關", "オフ", "끔", "aus", "no", "non", "выкл"];
        const LOW: [&str; 9] = ["low", "低", "低", "低", "낮음", "niedrig", "bajo", "bas", "низк"];
        const MED: [&str; 9] = ["medium", "中", "中", "中", "보통", "mittel", "medio", "moyen", "сред"];
        const HIGH: [&str; 9] = ["high", "高", "高", "高", "높음", "hoch", "alto", "haut", "выс"];
        const CUSTOM: [&str; 9] = ["custom", "自定义", "自訂", "カスタム", "사용자 지정", "benutzerdef.", "pers.", "perso", "свой"];
        self.pick(match effort.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("" | "auto" | "automatic" | "default") => AUTO,
            Some("none" | "off") => NONE,
            Some("low") => LOW,
            Some("medium") => MED,
            Some("high") => HIGH,
            Some(_) => CUSTOM,
        })
    }

    pub(super) fn permission_label(self, profile: PermissionProfile) -> &'static str {
        const WS_AUTO: [&str; 9] = ["workspace_auto", "工作区自主", "工作區自主", "ワークスペース自律", "워크스페이스 자율", "workspace_auto", "workspace_auto", "workspace_auto", "workspace_auto"];
        const CAUTIOUS: [&str; 9] = ["cautious", "谨慎", "謹慎", "慎重", "신중", "vorsichtig", "prudente", "prudent", "осторожно"];
        const ALLOW_ALL: [&str; 9] = ["allow_all", "全部允许", "全部允許", "すべて許可", "모두 허용", "alle zulassen", "permitir todo", "tout autoriser", "разрешить всё"];
        self.pick(match profile {
            PermissionProfile::WorkspaceAuto => WS_AUTO,
            PermissionProfile::Cautious => CAUTIOUS,
            PermissionProfile::AllowAll => ALLOW_ALL,
        })
    }

    pub(crate) fn task_status_label(self, status: &TaskStatus) -> &'static str {
        const RUNNING: [&str; 9] = ["Running", "运行中", "執行中", "実行中", "실행 중", "Läuft", "En curso", "En cours", "Выполняется"];
        const COMPLETED: [&str; 9] = ["Completed", "已完成", "已完成", "完了", "완료", "Fertig", "Completado", "Terminé", "Завершено"];
        const FAILED: [&str; 9] = ["Failed", "失败", "失敗", "失敗", "실패", "Fehlgeschlagen", "Fallido", "Échec", "Ошибка"];
        const STOPPED: [&str; 9] = ["Stopped", "已停止", "已停止", "停止済み", "중지됨", "Gestoppt", "Detenido", "Arrêté", "Остановлено"];
        const INTERRUPTED: [&str; 9] = ["Interrupted", "已中断", "已中斷", "中断", "중단됨", "Unterbrochen", "Interrumpido", "Interrompu", "Прервано"];
        self.pick(match status {
            TaskStatus::Running => RUNNING,
            TaskStatus::Completed => COMPLETED,
            TaskStatus::Failed => FAILED,
            TaskStatus::Stopped => STOPPED,
            TaskStatus::Interrupted => INTERRUPTED,
        })
    }

    pub(super) fn format_experts_badge(self, count: usize) -> String {
        let c = count.to_string();
        self.fmt([
            " · {0} experts", " · {0} 位专家", " · {0} 位專家", " · {0} 人のエキスパート",
            " · 전문가 {0}명", " · {0} Experten", " · {0} expertos", " · {0} experts", " · {0} эксперт(ов)",
        ], &[("{0}", &c)])
    }

    pub(super) fn format_tools_count(self, count: usize) -> String {
        let c = count.to_string();
        self.fmt([
            "{0} tools", "{0} 个工具", "{0} 個工具", "{0} 個のツール",
            "도구 {0}개", "{0} Werkzeuge", "{0} herramientas", "{0} outils", "{0} инстр.",
        ], &[("{0}", &c)])
    }

    pub(super) fn tool_label(self, name: &str) -> &str {
        static CATALOG: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../../../../shared/localization/tool-names.json"))
                .expect("valid shared tool catalog")
        });
        let canonical = CATALOG["aliases"][name].as_str().unwrap_or(name);
        CATALOG["labels"][canonical][self.code()].as_str().unwrap_or(name)
    }

    /// Only built-in v2 status summaries are translated, never the tool data.
    pub(super) fn tool_summary<'a>(self, name: &str, raw: &'a str) -> std::borrow::Cow<'a, str> {
        use std::{borrow::Cow, collections::HashMap, sync::LazyLock};
        type Catalog = HashMap<String, Vec<(regex::Regex, HashMap<String, String>)>>;
        static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
            #[derive(serde::Deserialize)]
            struct Rule {
                pattern: String,
                labels: HashMap<String, String>,
            }
            let entries: HashMap<String, Vec<Rule>> =
                serde_json::from_str(include_str!("../../../../shared/localization/tool-summaries.json"))
                    .expect("valid shared tool summaries");
            entries.into_iter().map(|(key, rules)| {
                let compiled = rules.into_iter().map(|rule| {
                    let regex = regex::Regex::new(&rule.pattern).expect("valid tool summary pattern");
                    let formats = rule.labels.into_iter().map(|(lang, text)| {
                        (lang, text.replace('$', "$$").replace('{', "${"))
                    }).collect();
                    (regex, formats)
                }).collect();
                (key, compiled)
            }).collect()
        });
        if !raw.is_empty() && raw.encode_utf16().take(4097).count() <= 4096 {
            for key in [name, "*"] {
                for (regex, labels) in CATALOG.get(key).into_iter().flatten() {
                    if let Some(captures) = regex.captures(raw) {
                        if let Some(template) = labels.get(self.code()).or_else(|| labels.get("en")) {
                            let mut display = String::new();
                            captures.expand(template, &mut display);
                            return Cow::Owned(display);
                        }
                    }
                }
            }
        }
        Cow::Borrowed(raw)
    }

    pub(super) fn localize_approval_reason(self, reason: &str) -> String {
        if self == Self::En {
            return reason.to_string();
        }
        let r = reason.trim();
        // (prefix, suffix, localize_captured_as_tool, 8 non-En templates: [ZhHans..Ru])
        const RULES: &[(&str, &str, bool, [&str; 8])] = &[
            ("workspace_auto profile requires approval for delete_file", "", false, [
                "工作区自主模式下删除文件需要确认", "工作區自主模式下刪除檔案需要確認",
                "ワークスペース自律モードではファイル削除に承認が必要です", "워크스페이스 자율 모드에서는 파일 삭제에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert das Löschen von Dateien eine Genehmigung", "El modo workspace_auto requiere aprobación para eliminar archivos",
                "Le mode workspace_auto nécessite une approbation pour supprimer un fichier", "В режиме workspace_auto удаление файлов требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for desktop control via computer_use", "", false, [
                "工作区自主模式下桌面控制（computer_use）需要确认", "工作區自主模式下桌面控制（computer_use）需要確認",
                "ワークスペース自律モードではデスクトップ操作（computer_use）に承認が必要です", "워크스페이스 자율 모드에서는 데스크톱 제어(computer_use)에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert die Desktop-Steuerung (computer_use) eine Genehmigung", "El modo workspace_auto requiere aprobación para el control de escritorio (computer_use)",
                "Le mode workspace_auto nécessite une approbation pour le contrôle du bureau (computer_use)", "В режиме workspace_auto управление рабочим столом (computer_use) требует подтверждения",
            ]),
            ("cautious profile requires approval to overwrite existing file via ", "", true, [
                "谨慎模式下通过「{0}」覆盖已有文件需要确认", "謹慎模式下透過「{0}」覆寫既有檔案需要確認",
                "慎重モードでは「{0}」による既存ファイルの上書きに承認が必要です", "신중 모드에서는 '{0}'로 기존 파일을 덮어쓰려면 승인이 필요합니다",
                "Im vorsichtigen Modus erfordert das Überschreiben vorhandener Dateien per „{0}“ eine Genehmigung", "El modo prudente requiere aprobación para sobrescribir archivos existentes mediante «{0}»",
                "Le mode prudent nécessite une approbation pour écraser un fichier existant via « {0} »", "В осторожном режиме перезапись существующего файла через «{0}» требует подтверждения",
            ]),
            ("cautious profile requires approval for ", "", true, [
                "谨慎模式下执行「{0}」需要确认", "謹慎模式下執行「{0}」需要確認",
                "慎重モードでは「{0}」の実行に承認が必要です", "신중 모드에서는 '{0}' 실행에 승인이 필요합니다",
                "Im vorsichtigen Modus erfordert „{0}“ eine Genehmigung", "El modo prudente requiere aprobación para «{0}»",
                "Le mode prudent nécessite une approbation pour « {0} »", "В осторожном режиме для «{0}» требуется подтверждение",
            ]),
            ("workspace_auto profile requires approval for ", " outside workspace", true, [
                "工作区自主模式下在工作区外执行「{0}」需要确认", "工作區自主模式下在工作區外執行「{0}」需要確認",
                "ワークスペース自律モードではワークスペース外での「{0}」に承認が必要です", "워크스페이스 자율 모드에서는 워크스페이스 외부의 '{0}' 실행에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert „{0}“ außerhalb des Arbeitsbereichs eine Genehmigung", "El modo workspace_auto requiere aprobación para «{0}» fuera del espacio de trabajo",
                "Le mode workspace_auto nécessite une approbation pour « {0} » hors de l'espace de travail", "В режиме workspace_auto выполнение «{0}» вне рабочей области требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for mutating MCP tool ", "", false, [
                "工作区自主模式下写入型 MCP 工具「{0}」需要确认", "工作區自主模式下寫入型 MCP 工具「{0}」需要確認",
                "ワークスペース自律モードでは変更系 MCP ツール「{0}」に承認が必要です", "워크스페이스 자율 모드에서는 변경형 MCP 도구 '{0}'에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert das schreibende MCP-Tool „{0}“ eine Genehmigung", "El modo workspace_auto requiere aprobación para la herramienta MCP de escritura «{0}»",
                "Le mode workspace_auto nécessite une approbation pour l'outil MCP modifiant « {0} »", "В режиме workspace_auto изменяющий MCP-инструмент «{0}» требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for network tool ", "", true, [
                "工作区自主模式下联网工具「{0}」需要确认", "工作區自主模式下聯網工具「{0}」需要確認",
                "ワークスペース自律モードではネットワークツール「{0}」に承認が必要です", "워크스페이스 자율 모드에서는 네트워크 도구 '{0}'에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert das Netzwerk-Tool „{0}“ eine Genehmigung", "El modo workspace_auto requiere aprobación para la herramienta de red «{0}»",
                "Le mode workspace_auto nécessite une approbation pour l'outil réseau « {0} »", "В режиме workspace_auto сетевой инструмент «{0}» требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for destructive git action ", "", false, [
                "工作区自主模式下高风险 Git 操作（{0}）需要确认", "工作區自主模式下高風險 Git 操作（{0}）需要確認",
                "ワークスペース自律モードでは破壊的な Git 操作（{0}）に承認が必要です", "워크스페이스 자율 모드에서는 위험한 Git 작업({0})에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert die destruktive Git-Aktion ({0}) eine Genehmigung", "El modo workspace_auto requiere aprobación para la acción Git destructiva ({0})",
                "Le mode workspace_auto nécessite une approbation pour l'action Git destructive ({0})", "В режиме workspace_auto опасная операция Git ({0}) требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for ", "", true, [
                "工作区自主模式下执行「{0}」需要确认", "工作區自主模式下執行「{0}」需要確認",
                "ワークスペース自律モードでは「{0}」の実行に承認が必要です", "워크스페이스 자율 모드에서는 '{0}' 실행에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert „{0}“ eine Genehmigung", "El modo workspace_auto requiere aprobación para «{0}»",
                "Le mode workspace_auto nécessite une approbation pour « {0} »", "В режиме workspace_auto для «{0}» требуется подтверждение",
            ]),
            ("dangerous shell command (", ") requires approval", false, [
                "高风险终端命令（{0}）需要确认", "高風險終端機命令（{0}）需要確認",
                "危険なシェルコマンド（{0}）は承認が必要です", "위험한 셸 명령({0})은 승인이 필요합니다",
                "Gefährlicher Shell-Befehl ({0}) erfordert eine Genehmigung", "El comando de shell peligroso ({0}) requiere aprobación",
                "La commande shell dangereuse ({0}) nécessite une approbation", "Опасная команда оболочки ({0}) требует подтверждения",
            ]),
            ("modifying protected workspace metadata '", "' requires approval", false, [
                "修改受保护的工作区元数据「{0}」需要确认", "修改受保護的工作區中繼資料「{0}」需要確認",
                "保護されたワークスペースメタデータ「{0}」の変更には承認が必要です", "보호된 워크스페이스 메타데이터 '{0}' 수정에는 승인이 필요합니다",
                "Das Ändern geschützter Arbeitsbereichs-Metadaten „{0}“ erfordert eine Genehmigung", "Modificar metadatos protegidos del espacio de trabajo «{0}» requiere aprobación",
                "La modification des métadonnées protégées « {0} » nécessite une approbation", "Изменение защищённых метаданных рабочей области «{0}» требует подтверждения",
            ]),
            ("domain policy requires approval for mutating call '", "'", true, [
                "域安全策略要求对写入调用「{0}」进行确认", "域安全策略要求對寫入呼叫「{0}」進行確認",
                "ドメインポリシーにより変更呼び出し「{0}」の承認が必要です", "도메인 정책에 따라 변경 호출 '{0}'에 승인이 필요합니다",
                "Die Domänenrichtlinie erfordert eine Genehmigung für den schreibenden Aufruf „{0}“", "La política de dominio requiere aprobación para la llamada de escritura «{0}»",
                "La politique de domaine nécessite une approbation pour l'appel modifiant « {0} »", "Политика домена требует подтверждения изменяющего вызова «{0}»",
            ]),
        ];
        for (prefix, suffix, is_tool, tpls) in RULES {
            let captured = if suffix.is_empty() && !tpls[0].contains("{0}") {
                (r == *prefix).then_some("")
            } else {
                r.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix))
            };
            if let Some(inner) = captured {
                let tpl = tpls[(self as usize) - 1];
                return if inner.is_empty() {
                    tpl.to_string()
                } else {
                    let arg = if *is_tool { self.tool_label(inner) } else { inner };
                    tpl.replace("{0}", arg)
                };
            }
        }
        reason.to_string()
    }

    pub(super) fn tool_result_unavailable(self) -> &'static str {
        self.pick([
            "Result unavailable", "结果不可用", "結果無法取得", "結果を取得できません", "결과를 확인할 수 없음",
            "Ergebnis nicht verfügbar", "Resultado no disponible", "Résultat indisponible", "Результат недоступен",
        ])
    }

    pub(super) fn completed_tool_calls(self, count: usize) -> String {
        format!("{count} {}", self.pick([
            "tool calls completed", "次工具调用已完成", "次工具呼叫已完成",
            "件のツール呼び出しが完了", "건의 도구 호출 완료", "Werkzeugaufrufe abgeschlossen",
            "llamadas a herramientas completadas", "appels d’outils terminés", "вызовов инструментов завершено",
        ]))
    }

    pub(super) fn format_scrollback_pill(self, lines: usize) -> String {
        let n = lines.to_string();
        self.fmt([
            " ↑ {0} lines above · PgDn/End to follow ", " ↑ 向上 {0} 行 · PgDn/End 回到底部 ",
            " ↑ 向上 {0} 行 · PgDn/End 回到底部 ", " ↑ {0} 行上 · PgDn/End で最新へ ",
            " ↑ 위로 {0}줄 · PgDn/End로 맨 아래로 ", " ↑ {0} Zeilen oben · Bild↓/Ende zum Folgen ",
            " ↑ {0} líneas arriba · AvPág/Fin para seguir ", " ↑ {0} lignes au-dessus · PgSuiv/Fin pour suivre ",
            " ↑ {0} строк выше · PgDn/End вниз ",
        ], &[("{0}", &n)])
    }

    pub(super) fn format_welcome_shortcuts(self, wide: bool) -> Vec<String> {
        const SHORTCUTS: [(&str, [&str; 9]); 6] = [
            ("/model", ["switch model", "切换模型", "切換模型", "モデル切替", "모델 전환", "Modell wechseln", "cambiar modelo", "changer de modèle", "сменить модель"]),
            ("/experts", ["choose expert", "选择专家角色", "選擇專家角色", "エキスパート選択", "전문가 선택", "Experten wählen", "elegir experto", "choisir un expert", "выбрать эксперта"]),
            ("/delegate", ["spawn subagent", "委派子智能体", "委派子智慧體", "サブエージェント起動", "서브에이전트 위임", "Subagent starten", "delegar subagente", "déléguer un sous-agent", "запустить субагента"]),
            ("Ctrl+B", ["toggle agents panel", "开关委派侧边栏", "開關委派側邊欄", "委任サイドバー切替", "위임 사이드바 전환", "Seitenleiste ein/aus", "panel de agentes", "panneau d'agents", "панель агентов"]),
            ("/lang", ["switch language", "切换界面语言", "切換介面語言", "言語を切替", "언어 전환", "Sprache wechseln", "cambiar idioma", "changer de langue", "сменить язык"]),
            ("/help", ["all commands", "全部命令", "全部命令", "全コマンド", "전체 명령어", "alle Befehle", "todos los comandos", "toutes les commandes", "все команды"]),
        ];
        if wide {
            (0..3).map(|row| {
                let (c1, d1) = (SHORTCUTS[row * 2].0, self.pick(SHORTCUTS[row * 2].1));
                let (c2, d2) = (SHORTCUTS[row * 2 + 1].0, self.pick(SHORTCUTS[row * 2 + 1].1));
                let pad = 20usize.saturating_sub(super::str_display_width(d1)).max(2);
                format!(
                    "   \x1b[38;5;250m{c1:<9}\x1b[0m \x1b[38;5;242m{d1}{}\x1b[38;5;250m{c2:<10}\x1b[0m \x1b[38;5;242m{d2}\x1b[0m",
                    " ".repeat(pad)
                )
            }).collect()
        } else {
            SHORTCUTS[..4].iter().map(|(c, rows)| {
                let d = self.pick(*rows);
                format!("   \x1b[38;5;250m{c:<10}\x1b[0m \x1b[38;5;242m{d}\x1b[0m")
            }).collect()
        }
    }

    pub(super) fn format_switched_model(self, conn: &str, model: &str, effort: Option<&str>, running: bool) -> String {
        let eff = self.effort_label(effort);
        let tpl = if running {
            [
                "Next message will use {0}:{1} (reasoning: {2})", "下一条消息将使用 {0}:{1}（思考强度：{2}）",
                "下一則訊息將使用 {0}:{1}（思考強度：{2}）", "次のメッセージでは {0}:{1} を使用します（思考強度：{2}）",
                "다음 메시지부터 {0}:{1} 모델을 사용합니다 (추론 강도: {2})", "Nächste Nachricht mit {0}:{1} (Denktiefe: {2})",
                "El próximo mensaje usará {0}:{1} (razonamiento: {2})", "Le prochain message utilisera {0}:{1} (réflexion : {2})",
                "Следующее сообщение будет использовать {0}:{1} (глубина рассуждения: {2})",
            ]
        } else {
            [
                "Switched active model to {0}:{1} (think:{2})", "已切换当前模型为 {0}:{1}（思考:{2}）",
                "已切換目前模型為 {0}:{1}（思考:{2}）", "アクティブモデルを {0}:{1} に切り替えました（思考:{2}）",
                "활성 모델을 {0}:{1}(으)로 전환했습니다 (사고:{2})", "Aktives Modell auf {0}:{1} umgestellt (Denken:{2})",
                "Modelo activo cambiado a {0}:{1} (razonamiento:{2})", "Modèle actif changé vers {0}:{1} (réflexion:{2})",
                "Активная модель переключена на {0}:{1} (мышление:{2})",
            ]
        };
        self.fmt(tpl, &[("{0}", conn), ("{1}", model), ("{2}", eff)])
    }

    pub(super) fn format_switched_thinking(self, effort: Option<&str>, running: bool) -> String {
        let eff = self.effort_label(effort);
        let tpl = if running {
            [
                "Reasoning effort for the next message: {0}", "下一条消息的思考强度：{0}",
                "下一則訊息的思考強度：{0}", "次のメッセージの思考強度：{0}",
                "다음 메시지의 추론 강도: {0}", "Denktiefe für die nächste Nachricht: {0}",
                "Intensidad de razonamiento del próximo mensaje: {0}", "Intensité de réflexion du prochain message : {0}",
                "Глубина рассуждения для следующего сообщения: {0}",
            ]
        } else {
            [
                "Switched reasoning effort to '{0}'", "已切换思考强度为「{0}」",
                "已切換思考強度為「{0}」", "思考強度を「{0}」に切り替えました",
                "사고 강도를 '{0}'(으)로 전환했습니다", "Denktiefe auf „{0}“ umgestellt",
                "Intensidad de razonamiento cambiada a «{0}»", "Intensité de réflexion réglée sur « {0} »",
                "Глубина мышления изменена на «{0}»",
            ]
        };
        self.fmt(tpl, &[("{0}", eff)])
    }

    pub(super) fn format_switched_permission(self, profile: PermissionProfile) -> String {
        let lbl = self.permission_label(profile);
        self.fmt([
            "Switched permission profile to '{0}'", "已切换权限模式为「{0}」",
            "已切換權限模式為「{0}」", "権限モードを「{0}」に切り替えました",
            "권한 모드를 '{0}'(으)로 전환했습니다", "Berechtigungsmodus auf „{0}“ umgestellt",
            "Modo de permisos cambiado a «{0}»", "Mode de permissions changé sur « {0} »",
            "Режим разрешений переключён на «{0}»",
        ], &[("{0}", lbl)])
    }

    pub(super) fn format_switched_lang(self, target: TuiLocale, reset_system: bool) -> String {
        let tpl = if reset_system {
            [
                "Language reset to system default: {0} ({1})", "已恢复跟随系统语言：{0} ({1})",
                "已恢復跟隨系統語言：{0} ({1})", "システム言語にリセットしました：{0} ({1})",
                "시스템 기본 언어로 재설정했습니다: {0} ({1})", "Sprache auf Systemstandard zurückgesetzt: {0} ({1})",
                "Idioma restablecido al del sistema: {0} ({1})", "Langue réinitialisée sur le système : {0} ({1})",
                "Язык сброшен на системный: {0} ({1})",
            ]
        } else {
            [
                "Switched UI language to {0} ({1})", "已切换界面语言为 {0} ({1})",
                "已切換介面語言為 {0} ({1})", "UI言語を {0} ({1}) に切り替えました",
                "UI 언어를 {0} ({1})(으)로 전환했습니다", "Sprache auf {0} ({1}) umgestellt",
                "Idioma cambiado a {0} ({1})", "Langue de l'interface changée vers {0} ({1})",
                "Язык интерфейса переключён на {0} ({1})",
            ]
        };
        target.fmt(tpl, &[("{0}", target.native_name()), ("{1}", target.code())])
    }

    pub(super) fn format_paused_before(self, tool: &str, target: &str) -> String {
        self.fmt([
            "Paused before `{0}` ({1}) — returned to input.", "已在 `{0}` ({1}) 前暂停并回到输入框。",
            "已在 `{0}` ({1}) 前暫停並回到輸入框。", "`{0}` ({1}) の実行前で一時停止し、入力欄に戻りました。",
            "`{0}` ({1}) 실행 전 일시 중지하고 입력창으로 돌아왔습니다.", "Vor `{0}` ({1}) pausiert — zurück zur Eingabe.",
            "Pausado antes de `{0}` ({1}) — de vuelta a la entrada.", "En pause avant `{0}` ({1}) — retour à la saisie.",
            "Пауза перед `{0}` ({1}) — возврат к вводу.",
        ], &[("{0}", tool), ("{1}", target)])
    }

    pub(super) fn format_denied_tool(self, tool: &str, target: &str) -> String {
        self.fmt([
            "Denied `{0}` ({1}).", "已拒绝 `{0}` ({1})。",
            "已拒絕 `{0}` ({1})。", "`{0}` ({1}) を拒否しました。",
            "`{0}` ({1}) 실행을 거부했습니다.", "`{0}` ({1}) abgelehnt.",
            "Se denegó `{0}` ({1}).", "`{0}` ({1}) refusé.",
            "Отклонено: `{0}` ({1}).",
        ], &[("{0}", tool), ("{1}", target)])
    }

    pub(super) fn format_compacted_context(self, before: usize, after: usize) -> String {
        let (b, a) = (before.to_string(), after.to_string());
        self.fmt([
            "Compacted context: {0} -> {1} tokens", "已压缩上下文：{0} -> {1} tokens",
            "已壓縮上下文：{0} -> {1} tokens", "コンテキストを圧縮しました：{0} -> {1} tokens",
            "컨텍스트 압축 완료: {0} -> {1} tokens", "Kontext komprimiert: {0} -> {1} Tokens",
            "Contexto compactado: {0} -> {1} tokens", "Contexte compacté : {0} -> {1} tokens",
            "Контекст сжат: {0} -> {1} токенов",
        ], &[("{0}", &b), ("{1}", &a)])
    }

    pub(super) fn format_compacted_session(self, before: u64, after: u64, summary: &str) -> String {
        let (b, a) = (before.to_string(), after.to_string());
        self.fmt([
            "Compacted session ({0} -> {1} messages): {2}", "已压缩会话（{0} -> {1} 条消息）：{2}",
            "已壓縮工作階段（{0} -> {1} 則訊息）：{2}", "セッションを圧縮しました（{0} -> {1} 件）：{2}",
            "세션 압축 완료 ({0} -> {1}개 메시지): {2}", "Sitzung komprimiert ({0} -> {1} Nachrichten): {2}",
            "Sesión compactada ({0} -> {1} mensajes): {2}", "Session compactée ({0} -> {1} messages) : {2}",
            "Сессия сжата ({0} -> {1} сообщений): {2}",
        ], &[("{0}", &b), ("{1}", &a), ("{2}", summary)])
    }

    pub(super) fn format_unknown_slash(self, cmd: &str) -> String {
        self.fmt([
            "Unknown slash command '{0}'. Type /help for available commands (use // to send a literal leading '/').",
            "未知斜杠命令 '{0}'。输入 /help 查看全部命令（发送字面 '/' 可使用 //）。",
            "未知斜線命令 '{0}'。輸入 /help 查看全部命令（傳送字面 '/' 可使用 //）。",
            "不明なスラッシュコマンド '{0}'。/help で一覧表示（先頭の '/' を送るには // を使用）。",
            "알 수 없는 슬래시 명령어 '{0}'. /help 로 명령어 목록 확인 (리터럴 '/' 입력은 // 사용).",
            "Unbekannter Befehl '{0}'. /help zeigt alle Befehle (// für ein wörtliches '/').",
            "Comando desconocido '{0}'. Escribe /help para ver comandos (usa // para '/' literal).",
            "Commande inconnue '{0}'. Tapez /help pour l'aide (utilisez // pour un '/' littéral).",
            "Неизвестная команда '{0}'. Введите /help для списка (используйте // для символа '/').",
        ], &[("{0}", cmd)])
    }

    pub(super) fn format_session_not_found(self, arg: &str) -> String {
        self.fmt([
            "Session '{0}' not found. Run /resume or /sessions to list.",
            "未找到会话 '{0}'，可输入 /resume 或 /sessions 查看列表。",
            "找不到工作階段 '{0}'，可輸入 /resume 或 /sessions 查看列表。",
            "セッション '{0}' が見つかりません。/resume または /sessions で一覧表示してください。",
            "세션 '{0}'을(를) 찾을 수 없습니다. /resume 또는 /sessions 로 목록을 확인하세요.",
            "Sitzung '{0}' nicht gefunden. /resume oder /sessions listet Sitzungen auf.",
            "Sesión '{0}' no encontrada. Usa /resume o /sessions para listar.",
            "Session '{0}' introuvable. Utilisez /resume ou /sessions pour la liste.",
            "Сессия '{0}' не найдена. Используйте /resume или /sessions для списка.",
        ], &[("{0}", arg)])
    }

    pub(super) fn format_session_prefix_ambiguous(self, arg: &str, n: usize) -> String {
        let ns = n.to_string();
        self.fmt([
            "Session prefix '{0}' matches {1} sessions; please type more characters.",
            "会话前缀 '{0}' 匹配到 {1} 条记录，请输入更多字符。",
            "工作階段前綴 '{0}' 符合 {1} 筆記錄，請輸入更多字元。",
            "プレフィックス '{0}' が {1} 件に一致します。さらに文字を入力してください。",
            "세션 접두사 '{0}'이(가) {1}개와 일치합니다. 더 많은 문자를 입력하세요.",
            "Präfix '{0}' passt auf {1} Sitzungen; bitte mehr Zeichen eingeben.",
            "El prefijo '{0}' coincide con {1} sesiones; escribe más caracteres.",
            "Le préfixe '{0}' correspond à {1} sessions ; saisissez plus de caractères.",
            "Префикс '{0}' подходит к {1} сессиям; введите больше символов.",
        ], &[("{0}", arg), ("{1}", &ns)])
    }

    pub(super) fn format_main_session_tasks_header(self, sid: &str, active: usize, total: usize) -> String {
        let (a, t) = (active.to_string(), total.to_string());
        self.fmt([
            "◆ Main Session · {0} ({1} active / {2} total subagents)",
            "◆ 主会话 · {0}（{1} 运行中 / 共 {2} 个子智能体）",
            "◆ 主工作階段 · {0}（{1} 執行中 / 共 {2} 個子智慧體）",
            "◆ メインセッション · {0}（実行中 {1} / 全 {2} サブエージェント）",
            "◆ 메인 세션 · {0} (실행 중 {1} / 총 {2} 서브에이전트)",
            "◆ Hauptsitzung · {0} ({1} aktiv / {2} Subagenten)",
            "◆ Sesión principal · {0} ({1} activos / {2} subagentes)",
            "◆ Session principale · {0} ({1} actifs / {2} sous-agents)",
            "◆ Основная сессия · {0} ({1} активн. / всего {2} субагентов)",
        ], &[("{0}", sid), ("{1}", &a), ("{2}", &t)])
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn format_status_overview(
        self,
        session_id: &str,
        route: Option<&ModelRouteConfig>,
        permission: PermissionProfile,
        plan_on: bool,
        expert: &str,
        running: bool,
        bg: usize,
        undo_d: usize,
        redo_d: usize,
        attachments: usize,
        usage_line: &str,
    ) -> String {
        let think_lbl = route.map_or("—", |r| self.effort_label(r.reasoning_effort.as_deref()));
        let model = route.map_or_else(|| self.unavailable_model().to_owned(),
            |r| format!("{}:{} ({})", r.connection_id, r.model, r.protocol.as_str()));
        let perm_lbl = self.permission_label(permission);
        let plan_lbl = if plan_on { self.t("ON [PLAN]", "已开启 [计划]") } else { self.t("OFF", "已关闭") };
        let run_lbl = if running { self.t("Running", "运行中") } else { self.t("ready", "就绪") };
        let l_sess = self.pick(["Session", "会话", "工作階段", "セッション", "세션", "Sitzung", "Sesión", "Session", "Сессия"]);
        let l_model = self.pick(["Model", "模型", "模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель"]);
        let l_think = self.pick(["Thinking", "思考强度", "思考強度", "思考強度", "사고 강도", "Denktiefe", "Razonamiento", "Réflexion", "Мышление"]);
        let l_perm = self.pick(["Permission", "权限模式", "權限模式", "権限モード", "권한 모드", "Berechtigung", "Permisos", "Permissions", "Права"]);
        let l_plan = self.pick(["Plan Mode", "计划模式", "計畫模式", "プランモード", "플랜 모드", "Planmodus", "Modo Plan", "Mode Plan", "Режим плана"]);
        let l_exp = self.pick(["Expert", "当前专家", "目前專家", "エキスパート", "전문가", "Experte", "Experto", "Expert", "Эксперт"]);
        let l_state = self.pick(["State", "运行状态", "執行狀態", "状態", "상태", "Status", "Estado", "État", "Состояние"]);
        let l_bg = self.pick(["Tasks/Jobs", "后台任务", "背景任務", "バックグラウンド", "백그라운드", "Aufgaben", "Tareas", "Tâches", "Задачи"]);
        let l_cp = self.pick(["Checkpoints", "检查点", "檢查點", "チェックポイント", "체크포인트", "Prüfpunkte", "Puntos control", "Points contrôle", "Точки восст."]);
        let l_att = self.pick(["Attachments", "待发送附件", "待傳送附件", "添付ファイル", "첨부파일", "Anhänge", "Adjuntos", "Pièces jointes", "Вложения"]);
        let l_lang = self.pick(["Language", "界面语言", "介面語言", "言語", "언어", "Sprache", "Idioma", "Langue", "Язык"]);
        let active_word = self.t("active", "运行中");
        format!(
            "{l_sess}: {session_id}\n\
             {l_model}: {model}\n\
             {l_think}: {think_lbl}\n\
             {l_perm}: {perm_lbl}\n\
             {l_plan}: {plan_lbl}\n\
             {l_exp}: {expert}\n\
             {l_state}: {run_lbl}\n\
             {l_bg}: {bg} {active_word}\n\
             {l_cp}: undo={undo_d}, redo={redo_d}\n\
             {l_att}: {attachments}\n\
             {l_lang}: {} ({})\n\
             {usage_line}",
            self.native_name(), self.code(),
        )
    }

    pub(super) fn format_context_usage_line(
        self,
        route: &ModelRouteConfig,
        latest_usage: &TokenUsage,
    ) -> String {
        let excl_cache = route.protocol == ModelProtocol::AnthropicMessages;
        let used_tokens = latest_usage.prompt_tokens(excl_cache);
        let window = route.context_window.max(1) as u64;
        let pct = ((used_tokens as f64 / window as f64) * 100.0).min(100.0);
        let used_k = used_tokens as f64 / 1000.0;
        let win_k = window as f64 / 1000.0;
        let ctx_lbl = self.pick(["Context", "上下文", "上下文", "コンテキスト", "컨텍스트", "Kontext", "Contexto", "Contexte", "Контекст"]);
        let cache_lbl = self.pick(["cache hit", "缓存命中", "快取命中", "キャッシュヒット", "캐시 적중", "Cache-Treffer", "acierto caché", "taux cache", "попадание кэша"]);
        let Some(cache_bps) = latest_usage.cache_hit_rate_bps_normalized(excl_cache) else {
            return format!("{ctx_lbl} {pct:.0}% · {used_k:.1}k/{win_k:.0}k · {cache_lbl} —");
        };
        let cache_pct = cache_bps as f64 / 100.0;
        format!("{ctx_lbl} {pct:.0}% · {used_k:.1}k/{win_k:.0}k · {cache_lbl} {cache_pct:.0}%")
    }

    pub(super) fn format_tui_help(self) -> String {
        let header = self.pick([
            "Slash commands (Tab-completable; live commands work mid-run):",
            "斜杠命令列表（支持 Tab 自动补全与运行中实时切换）：",
            "斜線命令列表（支援 Tab 自動補全與執行中即時切換）：",
            "スラッシュコマンド一覧（Tab補完対応・実行中ライブ切替可）：",
            "슬래시 명령어 목록 (Tab 자동 완성 및 실행 중 실시간 전환 지원):",
            "Slash-Befehle (Tab-Vervollständigung; Live-Steuerung während Ausführung):",
            "Comandos slash (autocompletado con Tab; comandos en vivo durante ejecución):",
            "Commandes slash (complétion Tab ; commandes à chaud pendant l'exécution) :",
            "Слэш-команды (автодополнение по Tab; смена на лету во время выполнения):",
        ]);
        let sec_session = self.pick(["Session & Composer:", "会话与编辑：", "工作階段與編輯：", "セッションと編集：", "세션 및 편집:", "Sitzung & Eingabe:", "Sesión y editor:", "Session et saisie :", "Сессия и ввод:"]);
        let sec_model = self.pick(["Model, Language & Live Controls:", "模型、语言与实时控制：", "模型、語言與即時控制：", "モデル・言語・ライブ制御：", "모델, 언어 및 실시간 제어:", "Modell, Sprache & Steuerung:", "Modelo, idioma y control en vivo:", "Modèle, langue et contrôles :", "Модель, язык и управление:"]);
        let sec_git = self.pick(["Checkpoints & Git:", "代码检查点与 Git：", "程式碼檢查點與 Git：", "チェックポイントと Git：", "체크포인트 및 Git:", "Prüfpunkte & Git:", "Puntos de control y Git:", "Points de contrôle et Git :", "Точки восстановления и Git:"]);
        let sec_agents = self.pick(["Agents, Mission Control & Integrations:", "多智能体、任务边栏与知识库：", "多智慧體、任務邊欄與知識庫：", "エージェント・サイドバー・連携：", "에이전트, 사이드바 및 통합:", "Agenten, Übersicht & Integrationen:", "Agentes, panel e integraciones:", "Agents, panneau et intégrations :", "Агенты, панель и интеграции:"]);
        let d = |cmd: &str| slash_command_description(cmd, self);
        format!(
            "{header}\n  {sec_session}\n    \
             /new | /resume [id] | /sessions [n]    {}\n    \
             /compact | /clear | /history [n]       {}\n    \
             /btw <question>                        {}\n    \
             /continue [msg] | /export | /edit      {}\n    \
             /attach | /paste | /copy | /mouse      {}\n    \
             /status | /config | /verbose           {}\n  \
             {sec_model}\n    \
             /model [id] [effort] | /thinking       {}\n    \
             /lang [code|system]                    {}\n    \
             /guide <text> | /now [text]            {}\n    \
             /allow [workspace_auto|cautious|allow_all] {}\n    \
             /plan [on|off|show|approve]            {}\n  \
             {sec_git}\n    \
             /checkpoint [label] | /checkpoints     {}\n    \
             /undo | /redo                          {}\n    \
             /diff [--staged]                       {}\n    \
             /worktree [list|create|remove|integrate] {}\n  \
             {sec_agents}\n    \
             /sidebar [on|off] | Ctrl+B             {}\n    \
             /focus [main|<task_id>] | Ctrl+J/P     {}\n    \
             /delegate <@expert> <task>             {}\n    \
             /experts | /agent [name|clear]         {}\n    \
             /tasks [id] | /jobs | /stop [id]       {}\n    \
             /goal | /sources | /mcp | /memory      {}\n    \
             /room <id> <msg> | /skills | /tools    {}\n    \
             /quit | /exit | //<text>               {}",
            d("/resume"), d("/compact"), d("/btw"), d("/export"), d("/copy"), d("/status"),
            d("/model"), d("/lang"), d("/guide"), d("/allow"), d("/plan"),
            d("/checkpoint"), d("/undo"), d("/diff"), d("/worktree"),
            d("/sidebar"), d("/focus"), d("/delegate"), d("/experts"),
            d("/tasks"), d("/goal"), d("/room"), d("/exit"),
        )
    }
}

const SLASH_DESCRIPTIONS: &[(&str, [&str; 9])] = &[
    ("/help", ["Show all slash commands", "查看所有斜杠命令", "查看所有斜線命令", "全スラッシュコマンドを表示", "모든 슬래시 명령어 보기", "Alle Slash-Befehle anzeigen", "Mostrar todos los comandos", "Afficher toutes les commandes", "Показать все команды"]),
    ("/model", ["Choose a model and reasoning effort", "选择模型和思考强度", "選擇模型和思考強度", "モデルと思考強度を選択", "모델 및 추론 강도 선택", "Modell und Denktiefe wählen", "Elegir modelo e intensidad de razonamiento", "Choisir le modèle et l’intensité de réflexion", "Выбрать модель и глубину рассуждения"]),
    ("/thinking", ["Select reasoning effort (auto/none/low/medium/high)", "选择推理思考强度（自动/关/低/中/高）", "選擇推理思考強度（自動/關/低/中/高）", "思考強度を選択（自動/オフ/低/中/高）", "추론 강도 선택 (자동/끔/낮음/보통/높음)", "Denktiefe wählen (auto/aus/niedrig/mittel/hoch)", "Elegir intensidad de razonamiento", "Choisir l'intensité de réflexion", "Выбрать глубину мышления"]),
    ("/lang", ["Switch CLI/TUI language (9 languages)", "切换终端界面语言（支持 9 种语言）", "切換終端介面語言（支援 9 種語言）", "CLI/TUI言語を切替（9言語対応）", "CLI/TUI 언어 전환 (9개 언어 지원)", "CLI/TUI-Sprache wechseln (9 Sprachen)", "Cambiar idioma de CLI/TUI (9 idiomas)", "Changer la langue CLI/TUI (9 langues)", "Сменить язык CLI/TUI (9 языков)"]),
    ("/allow", ["Switch permission mode (workspace_auto / cautious / allow_all)", "切换权限模式（工作区自主 / 谨慎 / 全部允许）", "切換權限模式（工作區自主 / 謹慎 / 全部允許）", "権限モードを切替（自律 / 慎重 / すべて許可）", "권한 모드 전환 (자율 / 신중 / 모두 허용)", "Berechtigungsmodus wechseln (workspace_auto / vorsichtig / alle)", "Cambiar modo de permisos (workspace_auto / prudente / permitir todo)", "Changer le mode de permissions (workspace_auto / prudent / tout)", "Сменить режим разрешений (workspace_auto / осторожно / всё)"]),
    ("/new", ["Start a fresh conversation", "开启新会话", "開啟新工作階段", "新しい会話を開始", "새 대화 시작", "Neue Sitzung starten", "Iniciar nueva conversación", "Démarrer une nouvelle session", "Начать новую сессию"]),
    ("/resume", ["Resume a previous session (picker or ID)", "恢复历史会话（支持弹窗选择或 ID）", "恢復歷史工作階段（支援彈窗選擇或 ID）", "過去のセッションを再開（選択・ID対応）", "이전 세션 재개 (선택기 또는 ID)", "Vorherige Sitzung fortsetzen (Auswahl/ID)", "Reanudar sesión anterior (selector o ID)", "Reprendre une session précédente", "Возобновить прошлую сессию"]),
    ("/sessions", ["List recent sessions", "列出最近会话", "列出最近工作階段", "最近のセッション一覧", "최근 세션 목록", "Letzte Sitzungen auflisten", "Listar sesiones recientes", "Lister les sessions récentes", "Список недавних сессий"]),
    ("/compact", ["Compact model context while preserving full history", "压缩模型上下文，同时保留完整历史", "壓縮模型上下文並保留完整歷史", "履歴を保持してコンテキストを圧縮", "전체 기록을 유지하며 컨텍스트 압축", "Kontext komprimieren (Verlauf bleibt erhalten)", "Compactar contexto conservando historial", "Compacter le contexte en gardant l'historique", "Сжать контекст с сохранением истории"]),
    ("/config", ["Inspect active configuration and model sources", "查看当前配置与模型来源", "查看目前設定與模型來源", "現在の設定とモデル接続を確認", "현재 설정 및 모델 소스 확인", "Aktive Konfiguration prüfen", "Ver configuración activa y modelos", "Inspecter la configuration active", "Просмотр активной конфигурации"]),
    ("/continue", ["Continue the current session", "继续当前会话", "繼續目前工作階段", "現在のセッションを続行", "현재 세션 계속하기", "Aktuelle Sitzung fortsetzen", "Continuar la sesión actual", "Continuer la session en cours", "Продолжить текущую сессию"]),
    ("/verbose", ["Toggle full reasoning & detailed tool arguments", "开关完整思考过程与工具详情", "開關完整思考過程與工具詳情", "詳細な思考過程とツール引数の表示切替", "전체 사고 과정 및 도구 상세 표시 전환", "Ausführliches Denken & Tool-Details umschalten", "Alternar razonamiento y detalles de herramientas", "Afficher/masquer la réflexion détaillée", "Подробный вывод мышления и инструментов"]),
    ("/plan", ["Toggle, inspect, or approve Plan Mode", "开关、查看或批准计划模式", "開關、檢視或核准計畫模式", "プランモードの切替・確認・承認", "플랜 모드 전환, 확인 또는 승인", "Planmodus umschalten, prüfen oder freigeben", "Alternar, ver o aprobar el Modo Plan", "Basculer, voir ou approuver le Mode Plan", "Переключить, открыть или утвердить план"]),
    ("/diff", ["Show git status and diff summary", "查看 Git 变更状态与差异", "查看 Git 變更狀態與差異", "Gitステータスと差分サマリーを表示", "Git 상태 및 diff 요약 보기", "Git-Status und Diff anzeigen", "Ver estado y resumen diff de Git", "Afficher l'état et le diff Git", "Показать git status и diff"]),
    ("/checkpoint", ["Create a persistent workspace checkpoint", "创建持久化工作区检查点", "建立持久化工作區檢查點", "ワークスペースのチェックポイントを作成", "영구 워크스페이스 체크포인트 생성", "Workspace-Prüfpunkt erstellen", "Crear punto de control del espacio de trabajo", "Créer un point de contrôle", "Создать точку восстановления"]),
    ("/checkpoints", ["List saved workspace checkpoints", "列出工作区检查点", "列出工作區檢查點", "保存済みチェックポイント一覧", "저장된 체크포인트 목록", "Gespeicherte Prüfpunkte auflisten", "Listar puntos de control guardados", "Lister les points de contrôle", "Список точек восстановления"]),
    ("/undo", ["Undo last workspace checkpoint changes", "撤销上次检查点修改", "復原上次檢查點修改", "直前のチェックポイント変更を元に戻す", "마지막 체크포인트 변경 실행 취소", "Letzte Prüfpunkt-Änderung rückgängig", "Deshacer cambios del último punto de control", "Annuler les modifications du dernier point", "Отменить изменения последней точки"]),
    ("/redo", ["Redo undone workspace checkpoint changes", "重做已撤销的检查点修改", "重做已復原的檢查點修改", "取り消したチェックポイント変更をやり直す", "취소한 체크포인트 변경 다시 실행", "Änderung wiederherstellen", "Rehacer cambios deshechos", "Rétablir les modifications annulées", "Повторить отменённые изменения"]),
    ("/worktree", ["Manage and integrate Git worktrees", "管理与集成 Git worktree", "管理與整合 Git worktree", "Git worktreeの管理と統合", "Git worktree 관리 및 통합", "Git-Worktrees verwalten & integrieren", "Gestionar e integrar Git worktrees", "Gérer et intégrer les Git worktrees", "Управление Git worktree"]),
    ("/tasks", ["Inspect subagent delegation tree or /tasks <id>", "查看子智能体委派树或 /tasks <id> 详情", "查看子智慧體委派樹或 /tasks <id> 詳情", "サブエージェント委任ツリー・詳細を確認", "서브에이전트 위임 트리 또는 상세 확인", "Subagenten-Baum oder /tasks <id> prüfen", "Ver árbol de delegación o /tasks <id>", "Voir l'arbre de délégation ou /tasks <id>", "Дерево делегирования или /tasks <id>"]),
    ("/sidebar", ["Toggle right Mission Control sidebar (Ctrl+B)", "开关右侧任务与委派边栏（Ctrl+B）", "開關右側任務與委派邊欄（Ctrl+B）", "右側タスク・委任サイドバー切替（Ctrl+B）", "오른쪽 작업 및 위임 사이드바 전환 (Ctrl+B)", "Rechte Aufgaben-Seitenleiste umschalten (Ctrl+B)", "Alternar barra lateral de tareas (Ctrl+B)", "Afficher/masquer le panneau latéral (Ctrl+B)", "Показать/скрыть боковую панель (Ctrl+B)"]),
    ("/focus", ["Focus main session or a subagent task (Ctrl+J/P)", "聚焦主会话或指定子智能体（Ctrl+J/P）", "聚焦主工作階段或指定子智慧體（Ctrl+J/P）", "メインまたはサブエージェントにフォーカス（Ctrl+J/P）", "메인 세션 또는 서브에이전트 포커스 (Ctrl+J/P)", "Fokus auf Haupt- oder Subagent (Ctrl+J/P)", "Enfocar sesión principal o subagente (Ctrl+J/P)", "Cibler la session ou un sous-agent (Ctrl+J/P)", "Фокус на сессию или субагента (Ctrl+J/P)"]),
    ("/delegate", ["Delegate a background task directly to an @expert", "直接向 @专家 委派后台子智能体任务", "直接向 @專家 委派背景子智慧體任務", "@エキスパートにバックグラウンドタスクを委任", "@전문가에게 백그라운드 작업 직접 위임", "Hintergrundaufgabe an @Experten delegieren", "Delegar tarea en segundo plano a un @experto", "Déléguer une tâche en arrière-plan à @expert", "Делегировать фоновую задачу @эксперту"]),
    ("/experts", ["Open interactive expert picker (saved + built-in)", "打开专家交互面板（已保存 + 内置角色）", "開啟專家互動面板（已儲存 + 內建角色）", "エキスパート選択パネルを開く", "전문가 선택 패널 열기 (저장됨 + 기본)", "Experten-Auswahl öffnen", "Abrir selector de expertos", "Ouvrir le sélecteur d'experts", "Открыть выбор эксперта"]),
    ("/jobs", ["Inspect background shell jobs", "查看后台终端任务", "查看背景終端任務", "バックグラウンドジョブを確認", "백그라운드 셸 작업 확인", "Hintergrund-Shell-Jobs prüfen", "Ver trabajos en segundo plano", "Voir les tâches shell en arrière-plan", "Просмотр фоновых задач"]),
    ("/stop", ["Stop active turn or background job", "停止当前任务或后台作业", "停止目前任務或背景作業", "実行中のターンやジョブを停止", "실행 중인 턴 또는 백그라운드 작업 중지", "Aktiven Lauf oder Job stoppen", "Detener turno activo o trabajo", "Arrêter le tour actif ou la tâche", "Остановить текущий ход или задачу"]),
    ("/guide", ["Inject live steering guidance mid-run", "运行中实时注入引导指令", "執行中即時注入引導指令", "実行中にライブ指示を注入", "실행 중 실시간 안내 지시 주입", "Live-Hinweis während Ausführung senden", "Inyectar guía en vivo durante ejecución", "Injecter une directive en cours de route", "Отправить подсказку во время выполнения"]),
    ("/goal", ["Manage autonomous goals", "管理自主目标", "管理自主目標", "自律目標を管理", "자율 목표 관리", "Autonome Ziele verwalten", "Gestionar objetivos autónomos", "Gérer les objectifs autonomes", "Управление автономными целями"]),
    ("/goals", ["List autonomous goals", "列出自主目标", "列出自主目標", "自律目標の一覧", "자율 목표 목록", "Autonome Ziele auflisten", "Listar objetivos autónomos", "Lister les objectifs autonomes", "Список автономных целей"]),
    ("/sources", ["Manage and search RAG data sources", "管理与检索 RAG 数据源", "管理與檢索 RAG 資料來源", "RAGデータソースの管理と検索", "RAG 데이터 소스 관리 및 검색", "RAG-Datenquellen verwalten & durchsuchen", "Gestionar y buscar fuentes RAG", "Gérer et rechercher les sources RAG", "Управление и поиск источников RAG"]),
    ("/mcp", ["Inspect MCP servers, tools, and OAuth", "查看 MCP 服务、工具与 OAuth", "查看 MCP 服務、工具與 OAuth", "MCPサーバー・ツール・OAuthを確認", "MCP 서버, 도구 및 OAuth 확인", "MCP-Server, Tools & OAuth prüfen", "Ver servidores MCP, herramientas y OAuth", "Voir les serveurs MCP, outils et OAuth", "Серверы MCP, инструменты и OAuth"]),
    ("/memory", ["List, search, or save persistent memory", "查看、检索或保存持久化记忆", "查看、檢索或儲存持久化記憶", "永続メモリの一覧・検索・保存", "영구 메모리 목록, 검색 또는 저장", "Dauerhaften Speicher anzeigen/speichern", "Listar, buscar o guardar memoria persistente", "Lister, chercher ou enregistrer la mémoire", "Просмотр, поиск и сохранение памяти"]),
    ("/agent", ["Select or clear active expert persona", "切换或清除专家角色", "切換或清除專家角色", "アクティブなエキスパートを切替・解除", "활성 전문가 역할 선택 또는 해제", "Aktiven Experten wählen oder entfernen", "Elegir o limpiar experto activo", "Choisir ou effacer l'expert actif", "Выбрать или сбросить эксперта"]),
    ("/room", ["Send a message in an AgentRoom", "在多智能体协作房间发消息", "在多智慧體協作房間傳訊息", "AgentRoomにメッセージを送信", "에이전트 룸에 메시지 보내기", "Nachricht an AgentRoom senden", "Enviar mensaje a un AgentRoom", "Envoyer un message dans un AgentRoom", "Отправить сообщение в AgentRoom"]),
    ("/rooms", ["List AgentRooms", "列出协作房间", "列出協作房間", "AgentRoom一覧を表示", "에이전트 룸 목록", "AgentRooms auflisten", "Listar AgentRooms", "Lister les AgentRooms", "Список комнат AgentRoom"]),
    ("/skills", ["List available skills", "查看可用技能列表", "查看可用技能列表", "利用可能なスキル一覧", "사용 가능한 스킬 목록", "Verfügbare Skills auflisten", "Listar habilidades disponibles", "Lister les compétences disponibles", "Список доступных навыков"]),
    ("/tools", ["Inspect registered tools", "查看已注册工具", "查看已註冊工具", "登録済みツールを確認", "등록된 도구 확인", "Registrierte Werkzeuge prüfen", "Ver herramientas registradas", "Inspecter les outils enregistrés", "Просмотр доступных инструментов"]),
    ("/questions", ["Inspect pending user questions", "查看待回答提问", "查看待回答提問", "未回答の質問を確認", "대기 중인 질문 확인", "Offene Rückfragen prüfen", "Ver preguntas pendientes", "Voir les questions en attente", "Просмотр ожидающих вопросов"]),
    ("/attach", ["Attach local file or image", "附加本地文件或图片", "附加本機檔案或圖片", "ローカルファイルや画像を添付", "로컬 파일 또는 이미지 첨부", "Lokale Datei oder Bild anhängen", "Adjuntar archivo o imagen local", "Joindre un fichier ou une image", "Прикрепить локальный файл или изображение"]),
    ("/paste", ["Attach image or text from clipboard", "粘贴剪贴板图片或文本", "貼上剪貼簿圖片或文字", "クリップボードの画像やテキストを添付", "클립보드 이미지 또는 텍스트 붙여넣기", "Bild/Text aus Zwischenablage einfügen", "Pegar imagen o texto del portapapeles", "Coller image ou texte du presse-papiers", "Вставить изображение или текст из буфера"]),
    ("/copy", ["Copy latest assistant reply to clipboard (OSC 52)", "复制最新助手回复到剪贴板（OSC 52）", "複製最新助手回覆到剪貼簿（OSC 52）", "最新の回答をクリップボードにコピー（OSC 52）", "최신 어시스턴트 답변을 클립보드에 복사 (OSC 52)", "Letzte Antwort in Zwischenablage kopieren (OSC 52)", "Copiar última respuesta al portapapeles (OSC 52)", "Copier la dernière réponse (OSC 52)", "Скопировать последний ответ в буфер (OSC 52)"]),
    ("/mouse", ["Toggle mouse capture on/off for native text selection", "开关鼠标捕获以便终端原生选中复制", "開關滑鼠擷取以便終端原生選取複製", "ネイティブ選択のためマウス捕捉を切替", "기본 텍스트 선택을 위해 마우스 캡처 전환", "Maus-Erfassung für Textauswahl umschalten", "Alternar captura de ratón para seleccionar texto", "Activer/désactiver la capture souris", "Вкл/выкл захват мыши для выделения текста"]),
    ("/edit", ["Edit a sent message [/edit seq]", "编辑已发消息，可指定序号", "編輯已傳訊息，可指定序號", "送信済みのメッセージを編集", "보낸 메시지 편집", "Gesendete Nachricht bearbeiten", "Editar un mensaje enviado", "Modifier un message envoyé", "Изменить отправленное сообщение"]),
    ("/cancel-edit", ["Cancel message edit", "取消消息编辑", "取消編輯訊息", "編集を取り消す", "메시지 편집 취소", "Bearbeitung abbrechen", "Cancelar edición", "Annuler la modification", "Отменить редактирование"]),
    ("/export", ["Export as text (.txt) or Markdown (.md)", "导出会话为文本（.txt）或 Markdown（.md）", "匯出對話為文字（.txt）或 Markdown（.md）", "テキスト（.txt）または Markdown（.md）で書き出す", "텍스트(.txt) 또는 Markdown(.md)으로 내보내기", "Als Text (.txt) oder Markdown (.md) exportieren", "Exportar a texto (.txt) o Markdown (.md)", "Exporter en texte (.txt) ou Markdown (.md)", "Экспорт в текст (.txt) или Markdown (.md)"]),
    ("/btw", ["Ask a side question without changing this conversation", "临时提问，不打断当前任务，也不写入会话", "臨時提問，不打斷目前工作，也不寫入對話", "会話に残さず、作業を中断せずに質問する", "작업을 중단하거나 대화에 남기지 않고 질문하기", "Eine Zwischenfrage stellen, ohne den Chat zu ändern", "Haz una pregunta aparte sin modificar la conversación", "Poser une question en aparté sans modifier la conversation", "Задать вопрос отдельно, не меняя беседу"]),
    ("/history", ["Inspect raw session event history", "查看会话底层事件历史", "查看工作階段底層事件歷史", "セッションのイベント履歴を確認", "세션 이벤트 기록 확인", "Sitzungs-Ereignisverlauf anzeigen", "Ver historial de eventos de sesión", "Voir l'historique des événements", "Просмотр истории событий сессии"]),
    ("/status", ["Show session, model, permission, and usage overview", "查看会话、模型、权限与用量总览", "查看工作階段、模型、權限與用量總覽", "セッション・モデル・権限・使用量の概要", "세션, 모델, 권한 및 사용량 개요", "Übersicht über Sitzung, Modell & Nutzung", "Ver resumen de sesión, modelo y uso", "Afficher l'état de session, modèle et usage", "Обзор сессии, модели, прав и расхода"]),
    ("/clear", ["Clear current screen transcript", "清空当前屏幕显示", "清空目前畫面顯示", "現在の画面表示をクリア", "현재 화면 내용 지우기", "Aktuelle Bildschirmausgabe leeren", "Limpiar transcripción en pantalla", "Effacer l'affichage actuel", "Очистить экран"]),
    ("/now", ["Send text or the first queued message, interrupting any reply", "立即发送指定消息或队首消息，会中断当前回复", "立即傳送指定訊息或佇列首則訊息，會中斷目前回覆", "応答を中断し、指定した本文か先頭の待機メッセージを送信", "답변을 중단하고 지정한 내용이나 첫 대기 메시지 전송", "Antwort unterbrechen und Text oder erste wartende Nachricht senden", "Interrumpir y enviar texto o el primer mensaje de la cola", "Interrompre et envoyer le texte ou le premier message en attente", "Прервать ответ и отправить текст или первое сообщение из очереди"]),
    ("/search", ["Search messages in the current conversation", "搜索当前会话中的消息", "搜尋目前對話中的訊息", "現在の会話内のメッセージを検索", "현재 대화에서 메시지 검색", "Nachrichten im aktuellen Gespräch suchen", "Buscar mensajes en la conversación actual", "Rechercher des messages dans la conversation", "Поиск сообщений в текущем диалоге"]),
    ("/resources", ["Open workspace files, memory, and context resources", "打开工作区文件、记忆与上下文资源", "開啟工作區檔案、記憶與上下文資源", "ワークスペース・メモリ・リソースを開く", "워크스페이스 파일, 메모리 및 리소스 열기", "Workspace-Dateien, Speicher und Ressourcen öffnen", "Abrir archivos, memoria y recursos del espacio", "Ouvrir les fichiers, la mémoire et les ressources", "Открыть файлы, память и ресурсы"]),
    ("/permissions", ["Inspect or change permission mode and approvals", "查看或修改权限模式与审批设置", "檢視或修改權限模式與核准設定", "権限モードと承認設定を確認・変更", "권한 모드 및 승인 설정 확인/변경", "Berechtigungsmodus und Freigaben verwalten", "Ver o cambiar modo de permisos y aprobaciones", "Voir ou modifier les permissions et approbations", "Просмотр и настройка прав и подтверждений"]),
    ("/exit", ["Exit interactive CLI", "退出交互式终端", "離開互動式終端", "対話型CLIを終了", "대화형 CLI 종료", "Interaktive CLI beenden", "Salir de la CLI interactiva", "Quitter la CLI interactive", "Выйти из интерактивной CLI"]),
    ("/quit", ["Exit interactive CLI", "退出交互式终端", "離開互動式終端", "対話型CLIを終了", "대화형 CLI 종료", "Interaktive CLI beenden", "Salir de la CLI interactiva", "Quitter la CLI interactive", "Выйти из интерактивной CLI"]),
];

pub(crate) fn slash_command_description(cmd: &str, locale: TuiLocale) -> &'static str {
    SLASH_DESCRIPTIONS
        .iter()
        .find(|(k, _)| *k == cmd)
        .map(|(_, rows)| locale.pick(*rows))
        .unwrap_or("")
}

/// Complete 9-language translation table for every static UI string used across `tui.rs`.
/// Columns: [ZhHant, Ja, Ko, De, Es, Fr, Ru] (En and ZhHans are supplied inline at call sites).
const CATALOG: &[(&str, [&str; 7])] = &[
    ("cache", ["快取", "キャッシュ", "캐시", "Cache", "caché", "cache", "кэш"]),
    ("ctx", ["上下文", "コンテキスト", "컨텍스트", "Kontext", "ctx", "ctx", "контекст"]),
    ("think", ["思考", "思考", "사고", "Denken", "pensar", "réflexion", "мысл"]),
    ("agents", ["子代理", "サブ", "에이전트", "Agenten", "agentes", "agents", "агенты"]),
    ("files", ["附件", "添付", "파일", "Dateien", "archivos", "fichiers", "файлы"]),
    ("git root", ["倉庫根", "Gitルート", "Git 루트", "Git-Stamm", "raíz git", "racine git", "корень git"]),
    ("  answer› ", ["  回答› ", "  回答› ", "  답변› ", "  Antwort› ", "  resp› ", "  rép› ", "  ответ› "]),
    ("  filter› ", ["  篩選› ", "  検索› ", "  필터› ", "  Filter› ", "  filtrar› ", "  filtre› ", "  фильтр› "]),
    ("Ask anything…", ["輸入訊息…", "何でも聞いてください…", "무엇이든 입력하세요…", "Frag etwas…", "Pregunta lo que quieras…", "Posez une question…", "Спросите что угодно…"]),
    ("Running… /guide <msg> or Esc to stop", ["執行中… 輸入 /guide 引導或按 Esc 停止", "実行中… /guide で指示または Esc で停止", "실행 중… /guide 로 안내하거나 Esc로 중지", "Läuft… /guide <Text> oder Esc zum Stoppen", "En curso… /guide <msg> o Esc para detener", "En cours… /guide <msg> ou Échap pour arrêter", "Выполняется… /guide <текст> или Esc для отмены"]),
    ("Type to filter...", ["輸入關鍵字過濾...", "キーワードで絞り込み...", "필터링할 키워드 입력...", "Zum Filtern tippen...", "Escribe para filtrar...", "Tapez pour filtrer...", "Введите для фильтрации..."]),
    ("Type option number or answer...", ["輸入選項編號或回答...", "番号または回答を入力...", "옵션 번호 또는 답변 입력...", "Nummer oder Antwort eingeben...", "Escribe el número o respuesta...", "Numéro d'option ou réponse...", "Введите номер варианта или ответ..."]),
    ("↑↓ Select · Enter Confirm · 1/2/3/n shortcuts", ["↑↓ 選擇 · Enter 確認 · 1/2/3/n 快捷回應", "↑↓ 選択 · Enter 決定 · 1/2/3/n ショートカット", "↑↓ 선택 · Enter 확인 · 1/2/3/n 단축키", "↑↓ Auswählen · Enter Bestätigen · 1/2/3/n", "↑↓ Elegir · Enter Confirmar · atajos 1/2/3/n", "↑↓ Choisir · Entrée Valider · raccourcis 1/2/3/n", "↑↓ Выбор · Enter Подтвердить · 1/2/3/n"]),
    ("↑↓ Select · Tab Complete · Enter Run · Esc Dismiss", ["↑↓ 選擇 · Tab 補全 · Enter 執行 · Esc 收起", "↑↓ 選択 · Tab 補完 · Enter 実行 · Esc 閉じる", "↑↓ 선택 · Tab 완성 · Enter 실행 · Esc 닫기", "↑↓ Wählen · Tab Ergänzen · Enter Ausführen · Esc", "↑↓ Elegir · Tab Completar · Enter Ejecutar · Esc", "↑↓ Choisir · Tab Compléter · Entrée Lancer · Échap", "↑↓ Выбор · Tab Дополнить · Enter Выполнить · Esc"]),
    ("↑↓ Model · ←→ Thinking · Type to filter · Enter Next · Esc Cancel", ["↑↓ 選擇模型 · ←→ 切換思考強度 · 輸入過濾 · Enter 下一步 · Esc 取消", "↑↓ モデル · ←→ 思考強度 · 絞り込み · Enter 次へ · Esc キャンセル", "↑↓ 모델 · ←→ 사고 강도 · 필터 입력 · Enter 다음 · Esc 취소", "↑↓ Modell · ←→ Denken · Filtern · Enter Weiter · Esc", "↑↓ Modelo · ←→ Pensar · Filtrar · Enter Siguiente · Esc", "↑↓ Modèle · ←→ Réflexion · Filtrer · Entrée Suivant · Échap", "↑↓ Модель · ←→ Мышление · Фильтр · Enter Далее · Esc"]),
    ("↑↓ Select · Type to filter · Enter Confirm · Esc Cancel", ["↑↓ 選擇 · 輸入關鍵字過濾 · Enter 確認切換 · Esc 取消", "↑↓ 選択 · 絞り込み入力 · Enter 決定 · Esc キャンセル", "↑↓ 선택 · 필터 입력 · Enter 확인 · Esc 취소", "↑↓ Auswählen · Filtern · Enter Bestätigen · Esc Abbrechen", "↑↓ Elegir · Filtrar · Enter Confirmar · Esc Cancelar", "↑↓ Choisir · Filtrer · Entrée Valider · Échap Annuler", "↑↓ Выбор · Фильтр · Enter Подтвердить · Esc Отмена"]),
    ("↑↓ Select · Enter Confirm · 1/y 2/a 3/r/Esc 4/n", ["↑↓ 選擇 · Enter 確認 · 快捷鍵 1/y 2/a 3/r/Esc 4/n", "↑↓ 選択 · Enter 決定 · 1/y 2/a 3/r/Esc 4/n", "↑↓ 선택 · Enter 확인 · 단축키 1/y 2/a 3/r/Esc 4/n", "↑↓ Wählen · Enter Bestätigen · 1/y 2/a 3/r/Esc 4/n", "↑↓ Elegir · Enter Confirmar · 1/y 2/a 3/r/Esc 4/n", "↑↓ Choisir · Entrée Valider · 1/y 2/a 3/r/Échap 4/n", "↑↓ Выбор · Enter Подтвердить · 1/y 2/a 3/r/Esc 4/n"]),
    ("Type option number or answer · Enter Submit · Esc Cancel", ["輸入選項編號或內容 · Enter 提交 · Esc 取消", "番号または回答を入力 · Enter 送信 · Esc キャンセル", "번호 또는 답변 입력 · Enter 제출 · Esc 취소", "Nummer/Antwort eingeben · Enter Senden · Esc", "Número o respuesta · Enter Enviar · Esc Cancelar", "Option ou réponse · Entrée Envoyer · Échap Annuler", "Номер или ответ · Enter Отправить · Esc Отмена"]),
    ("No matching items", ["沒有符合項目", "一致する項目がありません", "일치하는 항목 없음", "Keine Treffer", "Sin coincidencias", "Aucun élément correspondant", "Совпадений не найдено"]),
    ("Permission Approval", ["權限審批", "権限の承認", "권한 승인", "Berechtigungsanfrage", "Aprobación de permisos", "Approbation de permission", "Подтверждение доступа"]),
    ("Tool", ["工具", "ツール", "도구", "Werkzeug", "Herramienta", "Outil", "Инструмент"]),
    ("Target", ["目標", "対象", "대상", "Ziel", "Objetivo", "Cible", "Цель"]),
    ("Detail", ["詳情", "詳細", "세부 정보", "Details", "Detalle", "Détail", "Детали"]),
    ("Reason", ["原因", "理由", "사유", "Grund", "Motivo", "Raison", "Причина"]),
    ("Allow once", ["允許一次", "今回のみ許可", "한 번 허용", "Einmal erlauben", "Permitir una vez", "Autoriser une fois", "Разрешить один раз"]),
    ("Run this tool call once", ["僅放行本次工具呼叫", "このツール実行を1回のみ許可", "이 도구 호출을 한 번만 허용", "Diesen Aufruf einmal ausführen", "Ejecutar esta llamada una vez", "Exécuter cet appel une seule fois", "Выполнить этот вызов один раз"]),
    ("Allow in session", ["本工作階段始終允許", "このセッションで許可", "세션 동안 허용", "In Sitzung erlauben", "Permitir en la sesión", "Autoriser dans la session", "Разрешить в сессии"]),
    ("Grant for this target in session", ["本工作階段對該目標自動放行", "セッション中は対象を自動許可", "세션 동안 이 대상 자동 허용", "Für dieses Ziel in der Sitzung merken", "Recordar para este objetivo en la sesión", "Autoriser cette cible pour la session", "Запомнить для этой цели в сессии"]),
    ("Pause & return", ["暫停並返回輸入", "一時停止して入力へ", "일시 중지 후 입력으로", "Pausieren & zurück", "Pausar y volver", "Mettre en pause", "Пауза и вернуться"]),
    ("Cancel turn and return to prompt", ["暫停目前輪次回到輸入框", "現在のターンを止めて入力へ戻る", "현재 턴을 중단하고 입력창으로 복귀", "Lauf abbrechen und zur Eingabe zurück", "Cancelar turno y volver al prompt", "Arrêter le tour et revenir à la saisie", "Прервать ход и вернуться к вводу"]),
    ("Deny", ["拒絕", "拒否", "거부", "Ablehnen", "Denegar", "Refuser", "Отклонить"]),
    ("Reject this tool call", ["拒絕本次工具執行", "このツール呼び出しを拒否", "이 도구 호출 거부", "Diesen Tool-Aufruf ablehnen", "Rechazar esta llamada", "Rejeter cet appel", "Отклонить вызов"]),
    ("Agent Question", ["助手提問", "アシスタントからの質問", "에이전트 질문", "Rückfrage", "Pregunta del asistente", "Question de l'assistant", "Вопрос ассистента"]),
    ("Select Model", ["選擇模型", "モデルを選択", "모델 선택", "Modell auswählen", "Seleccionar modelo", "Choisir un modèle", "Выбор модели"]),
    ("Reasoning Effort", ["選擇思考強度", "思考強度を選択", "사고 강도 선택", "Denktiefe auswählen", "Intensidad de razonamiento", "Choisir la réflexion", "Глубина мышления"]),
    ("Select Reasoning Effort", ["選擇思考強度", "思考強度を選択", "사고 강도 선택", "Denktiefe auswählen", "Intensidad de razonamiento", "Choisir la réflexion", "Глубина мышления"]),
    ("Select Permission Mode", ["選擇權限模式", "権限モードを選択", "권한 모드 선택", "Berechtigungsmodus wählen", "Seleccionar modo de permisos", "Choisir les permissions", "Режим разрешений"]),
    ("Select Language", ["選擇介面語言", "言語を選択", "언어 선택", "Sprache wählen", "Seleccionar idioma", "Choisir la langue", "Выбор языка"]),
    ("Follow system environment locale", ["自動偵測終端環境語言", "システム環境変数に従う", "시스템 환경 언어 따르기", "Systemsprache aus Umgebung verwenden", "Seguir el idioma del sistema", "Suivre la langue du système", "Использовать язык системы"]),
    ("System Default", ["跟隨系統預設", "システム既定", "시스템 기본값", "Systemstandard", "Predeterminado del sistema", "Par défaut (système)", "Системный"]),
    ("Resume Session", ["恢復歷史工作階段", "セッションを再開", "세션 재개", "Sitzung fortsetzen", "Reanudar sesión", "Reprendre une session", "Возобновить сессию"]),
    ("Select Expert Persona (/delegate <@name> <task> to spawn)", ["選擇專家角色（/delegate <@專家> <任務> 可直接委派）", "エキスパート選択（/delegate <@名前> <タスク> で委任）", "전문가 선택 (/delegate <@이름> <작업> 으로 위임)", "Experten wählen (/delegate <@Name> <Aufgabe>)", "Elegir experto (/delegate <@nombre> <tarea>)", "Choisir un expert (/delegate <@nom> <tâche>)", "Выбор эксперта (/delegate <@имя> <задача>)"]),
    ("automatic", ["自動 (auto)", "自動 (auto)", "자동 (auto)", "Automatisch (auto)", "Automático (auto)", "Automatique (auto)", "Авто (auto)"]),
    ("none", ["關閉 (none)", "オフ (none)", "끔 (none)", "Aus (none)", "Desactivado (none)", "Aucun (none)", "Выкл (none)"]),
    ("low", ["輕度 (low)", "低 (low)", "낮음 (low)", "Niedrig (low)", "Bajo (low)", "Bas (low)", "Низкий (low)"]),
    ("medium", ["中等 (medium)", "中 (medium)", "보통 (medium)", "Mittel (medium)", "Medio (medium)", "Moyen (medium)", "Средний (medium)"]),
    ("high", ["深度 (high)", "高 (high)", "높음 (high)", "Hoch (high)", "Alto (high)", "Élevé (high)", "Высокий (high)"]),
    ("Follow model default", ["跟隨模型預設推理策略", "モデルの既定設定に従う", "모델 기본 추론 따르기", "Modell-Standard verwenden", "Seguir valor por defecto", "Défaut du modèle", "По умолчанию модели"]),
    ("Disable extended reasoning", ["關閉深度思考", "拡張推論を無効化", "확장 추론 비활성화", "Erweitertes Denken aus", "Desactivar razonamiento", "Désactiver la réflexion", "Отключить рассуждения"]),
    ("Fast brief reasoning", ["快速輕量思考", "高速・簡潔な推論", "빠르고 간단한 추론", "Kurzes schnelles Denken", "Razonamiento rápido", "Réflexion rapide", "Быстрые краткие рассуждения"]),
    ("Balanced depth and speed", ["兼顧速度與思考深度", "速度と深さのバランス", "속도와 깊이 균형", "Ausgewogene Tiefe & Tempo", "Equilibrio entre velocidad y profundidad", "Équilibre vitesse et profondeur", "Баланс скорости и глубины"]),
    ("Maximum reasoning budget", ["最大深度推理預算", "最大の推論予算を使用", "최대 추론 예산 사용", "Maximale Denktiefe", "Máximo presupuesto de razonamiento", "Budget maximal de réflexion", "Максимум глубины мышления"]),
    ("workspace_auto", ["工作區自主 (workspace_auto)", "ワークスペース自律 (workspace_auto)", "워크스페이스 자율 (workspace_auto)", "Workspace-Auto (workspace_auto)", "Espacio auto (workspace_auto)", "Espace auto (workspace_auto)", "Авто-рабочая (workspace_auto)"]),
    ("Auto-approve in-workspace edits & sandboxed commands", ["自動放行工作區編輯與沙盒命令，高風險操作需確認", "ワークスペース内編集・サンドボックス実行を自動許可", "워크스페이스 편집 및 샌드박스 명령 자동 승인", "Workspace-Bearbeitungen & Sandbox-Befehle automatisch erlauben", "Autoaprobar ediciones y comandos en sandbox del workspace", "Auto-approuver éditions et commandes sandboxées du workspace", "Авторазрешение правок и песочницы в рабочей области"]),
    ("cautious", ["謹慎模式 (cautious)", "慎重 (cautious)", "신중 (cautious)", "Vorsichtig (cautious)", "Prudente (cautious)", "Prudent (cautious)", "Осторожный (cautious)"]),
    ("allow_all", ["全部允許 (allow_all)", "すべて許可 (allow_all)", "모두 허용 (allow_all)", "Alle zulassen (allow_all)", "Permitir todo (allow_all)", "Tout autoriser (allow_all)", "Разрешить всё (allow_all)"]),
    ("Ask before write/exec/network actions", ["寫檔案/執行命令/聯網操作前需確認", "書込・実行・通信の前に確認", "쓰기/실행/네트워크 전 확인", "Vor Schreib-/Shell-/Netzaktionen fragen", "Confirmar antes de escribir/ejecutar/red", "Demander avant écriture/exec/réseau", "Запрашивать перед записью/запуском/сетью"]),
    ("Auto-approve workspace tools without prompts", ["自動放行工作區工具呼叫（免確認）", "ワークスペース内ツールを自動許可", "워크스페이스 도구 자동 승인", "Workspace-Tools ohne Rückfrage erlauben", "Autoaprobar herramientas del workspace", "Auto-approuver les outils du workspace", "Автоматически разрешать инструменты"]),
    ("Focus", ["目前專注", "フォーカス", "현재 포커스", "Fokus", "Enfoque", "Focus", "Фокус"]),
    ("done", ["完成", "完了", "완료", "fertig", "hecho", "terminé", "готово"]),
    ("Plan step", ["目前計畫", "現在の計画", "현재 계획", "Planschritt", "Paso del plan", "Étape du plan", "Шаг плана"]),
    ("Main Session", ["主工作階段執行中", "メインセッション", "메인 세션", "Hauptsitzung", "Sesión principal", "Session principale", "Основная сессия"]),
    ("ready", ["就緒", "待機中", "대기 중", "bereit", "listo", "prêt", "готов"]),
    ("Agents", ["委派關係", "エージェント", "위임 관계", "Agenten", "Agentes", "Agents", "Агенты"]),
    ("active", ["執行中", "実行中", "실행 중", "aktiv", "activos", "actifs", "активн."]),
    ("coordinating", ["協調中", "調整中", "조율 중", "koordiniert", "coordinando", "coordination", "координация"]),
    ("Main · Nola", ["主工作階段 · Nola", "メイン · Nola", "메인 · Nola", "Haupt · Nola", "Principal · Nola", "Principal · Nola", "Основная · Nola"]),
    ("None yet", ["暫無委派", "まだありません", "아직 없음", "Noch keine", "Ninguno aún", "Aucun pour l'instant", "Пока нет"]),
    ("^J/^P focus · ^X stop · ^B close", ["^J/^P 切換 · ^X 停止 · ^B 收起", "^J/^P 切替 · ^X 停止 · ^B 閉じる", "^J/^P 전환 · ^X 중지 · ^B 닫기", "^J/^P Fokus · ^X Stopp · ^B Zu", "^J/^P foco · ^X parar · ^B cerrar", "^J/^P focus · ^X stop · ^B fermer", "^J/^P фокус · ^X стоп · ^B скрыть"]),
    ("^J/^P · ^X stop · ^B", ["^J/^P · ^X 停 · ^B 關", "^J/^P · ^X 止 · ^B 閉", "^J/^P · ^X 중지 · ^B", "^J/^P · ^X Stopp · ^B", "^J/^P · ^X parar · ^B", "^J/^P · ^X stop · ^B", "^J/^P · ^X стоп · ^B"]),
    ("Reasoning", ["思考過程", "思考プロセス", "사고 과정", "Denkprozess", "Razonamiento", "Réflexion", "Рассуждения"]),
    ("Thought", ["已思考", "思考済み", "사고 완료", "Gedacht", "Pensado", "Réfléchi", "Обдумано"]),
    ("chars", ["字", "文字", "자", "Zeichen", "car.", "car.", "симв."]),
    ("Thinking...", ["思考中...", "思考中...", "생각 중...", "Denkt nach...", "Pensando...", "Réflexion...", "Думаю..."]),
    ("Attached:", ["已附加:", "添付:", "첨부됨:", "Angehängt:", "Adjunto:", "Joint :", "Прикреплено:"]),
    ("steps", ["步", "ステップ", "단계", "Schritte", "pasos", "étapes", "шагов"]),
    ("completed", ["已完成", "完了", "완료됨", "fertig", "completado", "terminé", "завершено"]),
    ("failed", ["失敗", "失敗", "실패", "fehlgeschlagen", "fallido", "échec", "ошибка"]),
    ("stopped", ["已停止", "停止済み", "중지됨", "gestoppt", "detenido", "arrêté", "остановлено"]),
    ("interrupted", ["已中斷", "中断", "중단됨", "unterbrochen", "interrumpido", "interrompu", "прервано"]),
    ("running", ["執行中", "実行中", "실행 중", "läuft", "en curso", "en cours", "выполняется"]),
    ("exited", ["已結束", "終了", "종료됨", "beendet", "finalizado", "terminé", "завершён"]),
    ("Cancelling active turn...", ["正在中斷目前執行輪次...", "現在のターンを中断しています...", "현재 턴을 취소하는 중...", "Aktiver Lauf wird abgebrochen...", "Cancelando turno activo...", "Annulation du tour en cours...", "Отмена текущего хода..."]),
    ("Turn cancelled.", ["目前輪次已中斷。", "ターンを中断しました。", "현재 턴이 취소되었습니다.", "Lauf abgebrochen.", "Turno cancelado.", "Tour annulé.", "Ход отменён."]),
    ("Turn ended without a final reply (a tool call was blocked or declined).", ["本輪未產生最終回覆（工具呼叫被攔截或已取消）。", "最終応答なしで終了しました（ツール実行がブロックまたは拒否されました）。", "최종 응답 없이 종료되었습니다 (도구 호출이 차단되거나 거부됨).", "Lauf ohne Antwort beendet (Tool-Aufruf blockiert oder abgelehnt).", "El turno terminó sin respuesta final (herramienta bloqueada o denegada).", "Tour terminé sans réponse finale (outil bloqué ou refusé).", "Ход завершён без ответа (вызов инструмента заблокирован или отклонён)."]),
    ("Loaded recent messages", ["已載入最近訊息", "最近のメッセージを読み込みました", "최근 메시지 불러옴", "Letzte Nachrichten geladen", "Mensajes recientes cargados", "Messages récents chargés", "Загружены недавние сообщения"]),
    ("Resumed session", ["已恢復工作階段", "セッションを再開しました", "세션 재개됨", "Sitzung fortgesetzt", "Sesión reanudada", "Session reprise", "Сессия возобновлена"]),
    ("No saved sessions to resume.", ["暫無可恢復的歷史工作階段。", "再開できるセッションがありません。", "재개할 저장된 세션이 없습니다.", "Keine gespeicherten Sitzungen.", "No hay sesiones guardadas.", "Aucune session enregistrée.", "Нет сохранённых сессий."]),
    ("Started new session (cleared session grants):", ["已開啟新工作階段（已清空授權）：", "新しいセッションを開始しました：", "새 세션을 시작했습니다:", "Neue Sitzung gestartet:", "Nueva sesión iniciada:", "Nouvelle session démarrée :", "Начата новая сессия:"]),
    ("No sessions recorded yet.", ["暫無歷史工作階段記錄。", "保存されたセッションはありません。", "기록된 세션이 없습니다.", "Noch keine Sitzungen.", "Sin sesiones registradas.", "Aucune session enregistrée.", "Сессий пока нет."]),
    ("A turn is already running. Use /guide <msg> to steer, /model or /thinking to switch live, or Esc/Ctrl+C to cancel.", ["目前已有任務執行中。可用 /guide <訊息> 引導、/model 或 /thinking 即時切換，或按 Esc/Ctrl+C 中斷。", "現在実行中です。/guide で誘導、/model や /thinking でライブ切替、Esc/Ctrl+C で中断できます。", "이미 실행 중입니다. /guide 로 안내하거나 /model, /thinking 으로 전환, Esc/Ctrl+C로 취소하세요.", "Ein Lauf ist aktiv. Nutze /guide, /model, /thinking oder Esc/Ctrl+C zum Abbrechen.", "Hay un turno activo. Usa /guide, /model, /thinking o Esc/Ctrl+C para cancelar.", "Un tour est en cours. Utilisez /guide, /model, /thinking ou Échap/Ctrl+C.", "Ход уже выполняется. Используйте /guide, /model, /thinking или Esc/Ctrl+C."]),
    ("Command unavailable while a turn is running. Live mid-run commands: /model, /thinking, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /plan show, /clear.", ["執行中無法使用該命令。可用即時命令：/model、/thinking、/lang、/guide、/stop、/tasks、/sidebar、/focus、/delegate、/experts、/jobs、/status、/questions、/verbose、/plan show、/clear。", "実行中は使用できません。実行中に使えるコマンド：/model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /status, /clear", "실행 중에는 사용할 수 없는 명령입니다. 사용 가능: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /status, /clear", "Während eines Laufs nicht verfügbar. Live-Befehle: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /status, /clear", "No disponible durante un turno. Comandos en vivo: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /status, /clear", "Indisponible pendant un tour. Commandes à chaud : /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /status, /clear", "Недоступно во время выполнения. Доступны: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /status, /clear"]),
    ("No active subagent focused to stop.", ["目前沒有可停止的執行中子智慧體。", "停止対象の実行中サブエージェントがありません。", "중지할 활성 서브에이전트가 없습니다.", "Kein aktiver Subagent im Fokus.", "No hay subagente activo enfocado.", "Aucun sous-agent actif ciblé.", "Нет активного субагента в фокусе."]),
    ("expanded", ["已展開", "展開", "펼침", "erweitert", "expandido", "développé", "развёрнуто"]),
    ("compact", ["已摺疊", "折りたたみ", "접힘", "kompakt", "compacto", "compact", "свёрнуто"]),
    ("Reasoning & tool detail display", ["思考過程與工具詳情顯示", "思考過程とツール詳細の表示", "사고 과정 및 도구 상세 표시", "Anzeige von Denken & Tool-Details", "Visualización de razonamiento y herramientas", "Affichage de la réflexion et des outils", "Отображение рассуждений и инструментов"]),
    ("Editor closed with empty prompt; nothing sent.", ["外部編輯器未輸入內容，已取消傳送。", "エディタが空で閉じられたため送信しませんでした。", "편집기가 비어 있어 전송하지 않았습니다.", "Editor leer geschlossen; nichts gesendet.", "Editor cerrado vacío; nada enviado.", "Éditeur fermé vide ; rien envoyé.", "Редактор закрыт пустым; ничего не отправлено."]),
    ("No skills discovered.", ["暫未發現可用技能。", "スキルが見つかりません。", "발견된 스킬이 없습니다.", "Keine Skills gefunden.", "No se encontraron habilidades.", "Aucune compétence trouvée.", "Навыки не найдены."]),
    ("on", ["啟用", "オン", "켜짐", "an", "on", "actif", "вкл"]),
    ("off", ["停用", "オフ", "꺼짐", "aus", "off", "inactif", "выкл"]),
    ("No matching tools.", ["沒有符合的工具。", "一致するツールがありません。", "일치하는 도구가 없습니다.", "Keine passenden Tools.", "Sin herramientas coincidentes.", "Aucun outil correspondant.", "Подходящих инструментов нет."]),
    ("Plan Mode", ["計畫模式", "プランモード", "플랜 모드", "Planmodus", "Modo Plan", "Mode Plan", "Режим плана"]),
    ("ON [PLAN]", ["已開啟 [計畫]", "オン [プラン]", "켜짐 [플랜]", "AN [PLAN]", "ACTIVO [PLAN]", "ACTIF [PLAN]", "ВКЛ [ПЛАН]"]),
    ("OFF", ["已關閉", "オフ", "꺼짐", "AUS", "DESACTIVADO", "DÉSACTIVÉ", "ВЫКЛ"]),
    ("ON", ["已開啟", "オン", "켜짐", "AN", "ACTIVO", "ACTIF", "ВКЛ"]),
    ("Plan Mode enabled [PLAN]. Mutating tools are gated until plan approval.", ["計畫模式已開啟。寫入與變更工具將在計畫核准前被攔截。", "プランモードを有効にしました。計画承認まで変更系ツールは制限されます。", "플랜 모드가 활성화되었습니다. 계획 승인 전까지 변경 도구가 제한됩니다.", "Planmodus aktiviert [PLAN]. Ändernde Tools sind bis zur Freigabe gesperrt.", "Modo Plan activado [PLAN]. Las herramientas de escritura quedan bloqueadas.", "Mode Plan activé [PLAN]. Les outils de modification sont bloqués.", "Режим плана включён [ПЛАН]. Изменяющие инструменты заблокированы до утверждения."]),
    ("Plan Mode disabled.", ["計畫模式已關閉。", "プランモードを無効にしました。", "플랜 모드가 비활성화되었습니다.", "Planmodus deaktiviert.", "Modo Plan desactivado.", "Mode Plan désactivé.", "Режим плана отключён."]),
    ("No proposed plan yet.", ["暫無待審批計畫。", "提案された計画はまだありません。", "아직 제안된 계획이 없습니다.", "Noch kein Plan vorgeschlagen.", "Aún no hay plan propuesto.", "Aucun plan proposé.", "План ещё не предложен."]),
    ("Plan", ["計畫", "計画", "계획", "Plan", "Plan", "Plan", "План"]),
    ("\n\nTodos:", ["\n\n待辦清單：", "\n\nタスク：", "\n\n할 일:", "\n\nAufgaben:", "\n\nTareas:", "\n\nTâches :", "\n\nЗадачи:"]),
    ("Usage: /diff [--staged]", ["用法：/diff [--staged]", "使用法：/diff [--staged]", "사용법: /diff [--staged]", "Verwendung: /diff [--staged]", "Uso: /diff [--staged]", "Usage : /diff [--staged]", "Использование: /diff [--staged]"]),
    ("Open a Git working tree to view changes with /diff.", ["請在 Git 工作目錄中開啟 Nola，再用 /diff 查看改動。", "Gitリポジトリ内で Nola を開いて /diff を実行してください。", "Git 저장소에서 Nola를 열어 /diff 로 변경사항을 확인하세요.", "Öffne ein Git-Repository für /diff.", "Abre un repositorio Git para usar /diff.", "Ouvrez un dépôt Git pour utiliser /diff.", "Откройте Git-репозиторий для просмотра /diff."]),
    ("Mission Control sidebar opened (Ctrl+B to toggle, Ctrl+J/P to focus, Ctrl+X to stop).", ["已展開右側任務與委派邊欄（Ctrl+B 開關 · Ctrl+J/P 切換焦點 · Ctrl+X 停止子任務）。", "サイドバーを開きました（Ctrl+B 切替 · Ctrl+J/P フォーカス · Ctrl+X 停止）。", "오른쪽 사이드바를 열었습니다 (Ctrl+B 전환 · Ctrl+J/P 포커스 · Ctrl+X 중지).", "Seitenleiste geöffnet (Ctrl+B ein/aus · Ctrl+J/P Fokus · Ctrl+X Stopp).", "Barra lateral abierta (Ctrl+B alternar · Ctrl+J/P foco · Ctrl+X parar).", "Panneau latéral ouvert (Ctrl+B basculer · Ctrl+J/P focus · Ctrl+X stop).", "Боковая панель открыта (Ctrl+B вкл/выкл · Ctrl+J/P фокус · Ctrl+X стоп)."]),
    ("Mission Control sidebar hidden (Ctrl+B to reopen).", ["已收起右側任務與委派邊欄（Ctrl+B 可隨時重新打開）。", "サイドバーを閉じました（Ctrl+B で再表示）。", "사이드바를 숨겼습니다 (Ctrl+B로 다시 열기).", "Seitenleiste ausgeblendet (Ctrl+B zum Öffnen).", "Barra lateral oculta (Ctrl+B para abrir).", "Panneau latéral masqué (Ctrl+B pour rouvrir).", "Боковая панель скрыта (Ctrl+B чтобы открыть)."]),
    ("Focus set to Main Session (auto-follows active subagents).", ["焦點已切回主工作階段（自動跟隨執行中的子智慧體）。", "フォーカスをメインセッションに戻しました。", "포커스를 메인 세션으로 되돌렸습니다.", "Fokus auf Hauptsitzung gesetzt.", "Foco devuelto a la sesión principal.", "Focus remis sur la session principale.", "Фокус возвращён на основную сессию."]),
    ("Focused subagent:", ["已聚焦子智慧體：", "フォーカス：", "포커스:", "Fokussiert:", "Enfocado:", "Ciblé :", "В фокусе:"]),
    ("Usage: /delegate <@expert_or_role> <task prompt>", ["用法：/delegate <@專家或角色名> <委派任務內容>", "使用法：/delegate <@エキスパート> <タスク>", "사용법: /delegate <@전문가> <작업>", "Verwendung: /delegate <@Experte> <Aufgabe>", "Uso: /delegate <@experto> <tarea>", "Usage : /delegate <@expert> <tâche>", "Использование: /delegate <@эксперт> <задача>"]),
    ("Delegated to", ["已委派給", "委任先", "위임 대상", "Delegiert an", "Delegado a", "Délégué à", "Делегировано"]),
    ("Default Assistant (Nola)", ["預設主助手（Nola）", "既定アシスタント（Nola）", "기본 어시스턴트 (Nola)", "Standard-Assistent (Nola)", "Asistente predeterminado (Nola)", "Assistant par défaut (Nola)", "Основной ассистент (Nola)"]),
    ("Clear active expert persona", ["恢復預設主工作階段助手", "既定アシスタントに戻す", "기본 어시스턴트로 복귀", "Expertenrolle zurücksetzen", "Volver al asistente predeterminado", "Revenir à l'assistant par défaut", "Вернуться к основному ассистенту"]),
    ("all tools", ["全部工具", "全ツール", "모든 도구", "alle Tools", "todas las herramientas", "tous les outils", "все инструменты"]),
    ("Model", ["模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель"]),
    ("Worktree branch", ["Worktree 分支", "Worktreeブランチ", "Worktree 브랜치", "Worktree-Branch", "Rama worktree", "Branche worktree", "Ветка worktree"]),
    ("Prompt", ["任務", "タスク", "작업", "Aufgabe", "Tarea", "Tâche", "Задача"]),
    ("Active tool", ["目前工具", "実行中ツール", "활성 도구", "Aktives Tool", "Herramienta activa", "Outil actif", "Активный инструмент"]),
    ("Error", ["錯誤", "エラー", "오류", "Fehler", "Error", "Erreur", "Ошибка"]),
    ("Output", ["輸出", "出力", "출력", "Ausgabe", "Salida", "Sortie", "Вывод"]),
    ("  └─ (no delegated subagents yet — try /delegate @architect <task>)", ["  └─（暫無委派子智慧體，可嘗試 /delegate @architect <任務>）", "  └─（委任されたサブエージェントはありません — /delegate @architect <タスク>）", "  └─ (위임된 서브에이전트 없음 — /delegate @architect <작업> 시도)", "  └─ (noch keine Subagenten — probiere /delegate @architect <Aufgabe>)", "  └─ (sin subagentes aún — prueba /delegate @architect <tarea>)", "  └─ (aucun sous-agent — essayez /delegate @architect <tâche>)", "  └─ (субагентов пока нет — попробуйте /delegate @architect <задача>)"]),
    ("Background shell jobs", ["背景終端任務", "バックグラウンドジョブ", "백그라운드 셸 작업", "Hintergrund-Jobs", "Trabajos en segundo plano", "Tâches shell", "Фоновые задачи"]),
    ("No active turn running. Usage: /stop <task_id|job_id>", ["目前無執行中任務。用法：/stop <task_id|job_id>", "実行中のターンはありません。使用法：/stop <task_id|job_id>", "실행 중인 턴이 없습니다. 사용법: /stop <task_id|job_id>", "Kein aktiver Lauf. Verwendung: /stop <task_id|job_id>", "Sin turno activo. Uso: /stop <task_id|job_id>", "Aucun tour actif. Usage : /stop <task_id|job_id>", "Нет активного хода. Использование: /stop <task_id|job_id>"]),
    ("Cleared active expert role (back to default assistant).", ["已清除專家角色，恢復預設主助手。", "エキスパート設定を解除しました。", "전문가 역할을 해제했습니다.", "Expertenrolle entfernt (Standard-Assistent aktiv).", "Rol de experto limpiado.", "Rôle d'expert effacé (assistant par défaut).", "Роль эксперта сброшена."]),
    ("Selected expert", ["已選擇專家", "エキスパート選択", "전문가 선택됨", "Experte gewählt", "Experto seleccionado", "Expert sélectionné", "Выбран эксперт"]),
    ("Selected built-in expert", ["已選擇內建專家", "組込エキスパート選択", "기본 전문가 선택됨", "Standard-Experte gewählt", "Experto integrado seleccionado", "Expert intégré sélectionné", "Выбран встроенный эксперт"]),
    ("Queued live guidance into active turn", ["已將即時引導注入目前輪次", "実行中ターンへ指示を追加しました", "실행 중인 턴에 실시간 안내 추가됨", "Live-Hinweis an aktiven Lauf gesendet", "Guía en vivo añadida al turno activo", "Directive ajoutée au tour actif", "Подсказка добавлена в активный ход"]),
    ("No turn currently running — starting turn with your guidance.", ["目前無執行中輪次，將直接傳送該引導訊息。", "実行中ではないためそのまま送信します。", "실행 중인 턴이 없어 바로 전송합니다.", "Kein aktiver Lauf — starte neuen Lauf damit.", "No hay turno activo — iniciando nuevo turno.", "Aucun tour actif — démarrage avec votre message.", "Нет активного хода — запускаю новый с этим текстом."]),
    ("No pending user questions.", ["暫無待回答的提問。", "未回答の質問はありません。", "대기 중인 질문이 없습니다.", "Keine offenen Rückfragen.", "No hay preguntas pendientes.", "Aucune question en attente.", "Нет ожидающих вопросов."]),
    ("No persisted events in current session yet.", ["目前工作階段暫無已持久化事件。", "このセッションに保存済みイベントはありません。", "현재 세션에 저장된 이벤트가 없습니다.", "Noch keine Ereignisse gespeichert.", "Aún no hay eventos guardados.", "Aucun événement enregistré.", "Событий в сессии пока нет."]),
    ("default", ["預設主助手", "既定", "기본", "Standard", "predeterminado", "défaut", "по умолчанию"]),
    ("Context: n/a", ["上下文：暫無資料", "コンテキスト：なし", "컨텍스트: 없음", "Kontext: k. A.", "Contexto: n/d", "Contexte : n/d", "Контекст: н/д"]),
    ("Exported transcript to", ["已匯出對話記錄至", "エクスポート先：", "내보내기 완료:", "Exportiert nach", "Exportado a", "Exporté vers", "Экспортировано в"]),
    ("No pending attachments. Use `/attach <path>` or `@<path>` in a prompt.", ["暫無待傳送附件。可用 `/attach <路徑>` 或 `@<路徑>` 附加檔案。", "添付ファイルはありません。`/attach <パス>` または `@<パス>` で添付できます。", "대기 중인 첨부파일이 없습니다. `/attach <경로>` 또는 `@<경로>` 를 사용하세요.", "Keine Anhänge. Nutze `/attach <Pfad>` oder `@<Pfad>`.", "Sin adjuntos. Usa `/attach <ruta>` o `@<ruta>`.", "Aucune pièce jointe. Utilisez `/attach <chemin>` ou `@<chemin>`.", "Нет вложений. Используйте `/attach <путь>` или `@<путь>`."]),
    ("Pending attachments:", ["待傳送附件：", "添付予定ファイル：", "대기 중인 첨부파일:", "Anhänge:", "Adjuntos pendientes:", "Pièces jointes :", "Вложения:"]),
    ("Attached", ["已附加", "添付済み", "첨부됨", "Angehängt", "Adjuntado", "Joint", "Прикреплено"]),
    ("Pasted clipboard image", ["已貼上剪貼簿圖片", "クリップボード画像を添付", "클립보드 이미지 붙여넣음", "Bild eingefügt", "Imagen pegada", "Image collée", "Изображение вставлено"]),
    ("No agent rooms found.", ["暫無多智慧體協作房間。", "AgentRoomが見つかりません。", "에이전트 룸이 없습니다.", "Keine AgentRooms gefunden.", "Sin AgentRooms.", "Aucun AgentRoom.", "Комнаты AgentRoom не найдены."]),
    ("No memories saved yet.", ["暫無已儲存的記憶。", "保存されたメモリはありません。", "저장된 메모리가 없습니다.", "Noch keine Erinnerungen.", "Sin memorias guardadas.", "Aucune mémoire enregistrée.", "Записей памяти пока нет."]),
    ("Saved Memory v2 record", ["已儲存記憶", "メモリを保存しました", "메모리 저장됨", "Erinnerung gespeichert", "Memoria guardada", "Mémoire enregistrée", "Память сохранена"]),
    ("No MCP servers configured.", ["暫未設定 MCP 服務。", "MCPサーバーは未設定です。", "구성된 MCP 서버가 없습니다.", "Keine MCP-Server konfiguriert.", "Sin servidores MCP.", "Aucun serveur MCP configuré.", "Серверы MCP не настроены."]),
    ("No discovered MCP tools matched.", ["未符合已發現的 MCP 工具。", "一致するMCPツールがありません。", "일치하는 MCP 도구가 없습니다.", "Keine MCP-Tools gefunden.", "Sin herramientas MCP.", "Aucun outil MCP trouvé.", "Инструменты MCP не найдены."]),
    ("No goals found. Create one with `/goal create <title> | <objective>`.", ["暫無自主目標，可用 `/goal create <標題> | <目標>` 建立。", "目標がありません。`/goal create <タイトル> | <目的>` で作成できます。", "목표가 없습니다. `/goal create <제목> | <목표>` 로 생성하세요.", "Keine Ziele. Erstelle eins mit `/goal create <Titel> | <Ziel>`.", "Sin objetivos. Crea uno con `/goal create <título> | <objetivo>`.", "Aucun objectif. Créez-en un avec `/goal create <titre> | <objectif>`.", "Целей нет. Создайте через `/goal create <название> | <цель>`."]),
    ("No data sources registered. Use `/sources add <name> <dir|file> <path>`.", ["暫未註冊資料來源，可用 `/sources add <名稱> <dir|file> <路徑>` 新增。", "データソース未登録です。`/sources add <名前> <dir|file> <パス>` で追加できます。", "등록된 데이터 소스가 없습니다. `/sources add <이름> <dir|file> <경로>` 로 추가하세요.", "Keine Datenquellen. Nutze `/sources add <Name> <dir|file> <Pfad>`.", "Sin fuentes de datos. Usa `/sources add <nombre> <dir|file> <ruta>`.", "Aucune source enregistrée. Utilisez `/sources add <nom> <dir|file> <chemin>`.", "Источники данных не добавлены. Используйте `/sources add <имя> <dir|file> <путь>`."]),
    ("Nola v2 Interactive TUI", ["Nola v2 互動式終端", "Nola v2 対話型TUI", "Nola v2 대화형 TUI", "Nola v2 Interaktive TUI", "Nola v2 TUI interactiva", "Nola v2 TUI interactive", "Интерактивная TUI Nola v2"]),
    ("Usage: /guide <steering message>", ["用法：/guide <即時引導內容>", "使用法：/guide <指示>", "사용법: /guide <메시지>", "Verwendung: /guide <Nachricht>", "Uso: /guide <mensaje>", "Usage : /guide <message>", "Использование: /guide <сообщение>"]),
    ("Usage: /export <output-path.txt|.md>", ["用法：/export <匯出路徑.txt|.md>", "使用法：/export <出力先.txt|.md>", "사용법: /export <경로.txt|.md>", "Verwendung: /export <Pfad.txt|.md>", "Uso: /export <ruta.txt|.md>", "Usage : /export <chemin.txt|.md>", "Использование: /export <файл.txt|.md>"]),
    ("Usage: /room <room-id> [@recipient] <message>", ["用法：/room <房間ID> [@接收者] <訊息>", "使用法：/room <ID> [@宛先] <メッセージ>", "사용법: /room <방ID> [@수신자] <메시지>", "Verwendung: /room <ID> [@Empfänger] <Text>", "Uso: /room <id> [@destinatario] <msg>", "Usage : /room <id> [@dest] <msg>", "Использование: /room <id> [@кому] <текст>"]),
    ("Usage: /memory search <query>", ["用法：/memory search <關鍵字>", "使用法：/memory search <クエリ>", "사용법: /memory search <검색어>", "Verwendung: /memory search <Abfrage>", "Uso: /memory search <consulta>", "Usage : /memory search <requête>", "Использование: /memory search <запрос>"]),
    ("Usage: /memory save <title> | <content>", ["用法：/memory save <標題> | <內容>", "使用法：/memory save <題名> | <内容>", "사용법: /memory save <제목> | <내용>", "Verwendung: /memory save <Titel> | <Inhalt>", "Uso: /memory save <título> | <contenido>", "Usage : /memory save <titre> | <contenu>", "Использование: /memory save <заголовок> | <текст>"]),
    ("Usage: /memory [list|search <query>|save <title> | <content>]", ["用法：/memory [list|search <關鍵字>|save <標題> | <內容>]", "使用法：/memory [list|search|save]", "사용법: /memory [list|search|save]", "Verwendung: /memory [list|search|save]", "Uso: /memory [list|search|save]", "Usage : /memory [list|search|save]", "Использование: /memory [list|search|save]"]),
    ("Usage: /mcp auth <server-id>", ["用法：/mcp auth <服務ID>", "使用法：/mcp auth <サーバーID>", "사용법: /mcp auth <서버ID>", "Verwendung: /mcp auth <Server-ID>", "Uso: /mcp auth <id-servidor>", "Usage : /mcp auth <id-serveur>", "Использование: /mcp auth <id-сервера>"]),
    ("Usage: /goal create <title> | <objective>", ["用法：/goal create <標題> | <目標>", "使用法：/goal create <題名> | <目的>", "사용법: /goal create <제목> | <목표>", "Verwendung: /goal create <Titel> | <Ziel>", "Uso: /goal create <título> | <objetivo>", "Usage : /goal create <titre> | <objectif>", "Использование: /goal create <название> | <цель>"]),
    ("edit error", ["編輯器錯誤", "エディタエラー", "편집기 오류", "Editor-Fehler", "Error del editor", "Erreur d'éditeur", "Ошибка редактора"]),
    ("sessions error", ["工作階段列表錯誤", "セッション取得エラー", "세션 목록 오류", "Sitzungsfehler", "Error de sesiones", "Erreur de sessions", "Ошибка списка сессий"]),
    ("compact error", ["壓縮上下文失敗", "圧縮エラー", "압축 오류", "Komprimierungsfehler", "Error al compactar", "Erreur de compactage", "Ошибка сжатия"]),
    ("checkpoint error", ["建立檢查點失敗", "チェックポイントエラー", "체크포인트 오류", "Prüfpunkt-Fehler", "Error de punto de control", "Erreur de point de contrôle", "Ошибка точки восстановления"]),
    ("undo error", ["復原失敗", "元に戻すエラー", "실행 취소 오류", "Rückgängig-Fehler", "Error al deshacer", "Erreur d'annulation", "Ошибка отмены"]),
    ("redo error", ["重做失敗", "やり直しエラー", "다시 실행 오류", "Wiederholen-Fehler", "Error al rehacer", "Erreur de rétablissement", "Ошибка повтора"]),
    ("plan error", ["計畫模式錯誤", "プランエラー", "플랜 오류", "Plan-Fehler", "Error de plan", "Erreur de plan", "Ошибка плана"]),
    ("plan approve error", ["核准計畫失敗", "計画承認エラー", "계획 승인 오류", "Plan-Freigabefehler", "Error al aprobar plan", "Erreur d'approbation", "Ошибка утверждения плана"]),
    ("stop error", ["停止任務失敗", "停止エラー", "중지 오류", "Stopp-Fehler", "Error al detener", "Erreur d'arrêt", "Ошибка остановки"]),
    ("goal list error", ["取得目標列表失敗", "目標一覧エラー", "목표 목록 오류", "Ziel-Fehler", "Error al listar objetivos", "Erreur d'objectifs", "Ошибка списка целей"]),
    ("mcp list error", ["取得 MCP 列表失敗", "MCP一覧エラー", "MCP 목록 오류", "MCP-Fehler", "Error de MCP", "Erreur MCP", "Ошибка MCP"]),
    ("memory list error", ["讀取記憶失敗", "メモリ取得エラー", "메모리 조회 오류", "Speicher-Fehler", "Error de memoria", "Erreur mémoire", "Ошибка памяти"]),
    ("memory search error", ["檢索記憶失敗", "メモリ検索エラー", "메모리 검색 오류", "Speichersuche-Fehler", "Error al buscar memoria", "Erreur recherche mémoire", "Ошибка поиска памяти"]),
    ("memory save error", ["儲存記憶失敗", "メモリ保存エラー", "메모리 저장 오류", "Speichern fehlgeschlagen", "Error al guardar memoria", "Erreur sauvegarde mémoire", "Ошибка сохранения памяти"]),
    ("history error", ["讀取歷史事件失敗", "履歴エラー", "기록 오류", "Verlaufsfehler", "Error de historial", "Erreur d'historique", "Ошибка истории"]),
    ("export error", ["匯出失敗", "エクスポートエラー", "내보내기 오류", "Export-Fehler", "Error al exportar", "Erreur d'export", "Ошибка экспорта"]),
    ("attach error", ["附加檔案失敗", "添付エラー", "첨부 오류", "Anhang-Fehler", "Error al adjuntar", "Erreur de pièce jointe", "Ошибка вложения"]),
    ("paste error", ["貼上失敗", "貼り付けエラー", "붙여넣기 오류", "Einfüge-Fehler", "Error al pegar", "Erreur de collage", "Ошибка вставки"]),
    ("room list error", ["取得協作房間失敗", "ルーム一覧エラー", "룸 목록 오류", "Raum-Fehler", "Error de salas", "Erreur de salons", "Ошибка списка комнат"]),
    // Previously missing .t() keys
    ("Usage: /mouse [on|off]", ["用法：/mouse [on|off]", "使用法：/mouse [on|off]", "사용법: /mouse [on|off]", "Verwendung: /mouse [on|off]", "Uso: /mouse [on|off]", "Usage : /mouse [on|off]", "Использование: /mouse [on|off]"]),
    ("clipboard copy failed", ["複製到剪貼簿失敗", "クリップボードへのコピーに失敗", "클립보드 복사 실패", "Kopieren in Zwischenablage fehlgeschlagen", "Error al copiar al portapapeles", "Échec de la copie dans le presse-papiers", "Ошибка копирования в буфер обмена"]),
    ("Waiting for task", ["正在等待任務", "タスクを待機中", "작업 대기 중", "Warte auf Aufgabe", "Esperando tarea", "En attente de la tâche", "Ожидание задачи"]),
    ("Allow all in session", ["本工作階段全部自動放行", "このセッションですべて許可", "이 세션에서 모두 허용", "Alle in Sitzung erlauben", "Permitir todo en la sesión", "Tout autoriser dans la session", "Разрешить всё в сессии"]),
    ("Switch this session to allow_all (no more prompts)", ["將本工作階段切至全部允許模式（不再重複彈窗）", "このセッションを allow_all に切替（以降の承認省略）", "이 세션을 allow_all 모드로 전환 (추가 확인 없음)", "Sitzung auf allow_all umstellen (keine Rückfragen mehr)", "Cambiar esta sesión a allow_all (sin más avisos)", "Passer cette session en allow_all (sans autre demande)", "Переключить сессию в allow_all (без подтверждений)"]),
    ("A compaction is already running in the background.", ["背景上下文壓縮已在執行中。", "バックグラウンドでコンテキスト圧縮を実行中です。", "백그라운드에서 컨텍스트 압축이 이미 실행 중입니다.", "Eine Komprimierung läuft bereits im Hintergrund.", "Ya hay una compactación en curso en segundo plano.", "Une compaction est déjà en cours en arrière-plan.", "Сжатие контекста уже выполняется в фоне."]),
    ("Context compaction is still running; wait for it to finish before sending.", ["上下文壓縮仍在執行，請等待完成後再傳送訊息。", "コンテキスト圧縮の完了を待ってから送信してください。", "컨텍스트 압축이 진행 중입니다. 완료 후 전송하세요.", "Kontextkomprimierung läuft noch; bitte vor dem Senden abwarten.", "La compactación sigue en curso; espera a que termine antes de enviar.", "La compaction est en cours ; attendez la fin avant d'envoyer.", "Сжатие контекста ещё идёт; дождитесь завершения перед отправкой."]),
    ("Mouse capture enabled (wheel scrolling active; run `/mouse off` for native terminal text selection).", ["已開啟滑鼠擷取（支援滾輪捲動；需要終端原生選取複製時可執行 `/mouse off`）。", "マウス捕捉を有効にしました（ホイールスクロール可；テキスト選択は `/mouse off`）。", "마우스 캡처 활성화 (휠 스크롤 사용 가능; 기본 텍스트 선택은 `/mouse off`).", "Maus-Erfassung aktiviert (Mausrad aktiv; `/mouse off` für native Textauswahl).", "Captura de ratón activada (rueda activa; usa `/mouse off` para seleccionar texto).", "Capture souris activée (molette active ; `/mouse off` pour sélectionner du texte).", "Захват мыши включён (прокрутка колесом; `/mouse off` для выделения текста)."]),
    ("Mouse capture disabled — native terminal text selection & copy is now active. Run `/mouse on` to re-enable wheel scrolling.", ["已關閉滑鼠擷取 — 現在可直接使用終端原生拖曳選取並複製文字。執行 `/mouse on` 可恢復滾輪捲動。", "マウス捕捉を無効にしました — 通常のテキスト選択・コピーが可能です。`/mouse on` で復帰。", "마우스 캡처 비활성화 — 기본 텍스트 선택 및 복사가 가능합니다. `/mouse on` 으로 재활성화.", "Maus-Erfassung deaktiviert — native Textauswahl aktiv. `/mouse on` reaktiviert Scrollen.", "Captura de ratón desactivada — selección nativa activa. Usa `/mouse on` para reactivar.", "Capture souris désactivée — sélection native active. `/mouse on` pour réactiver.", "Захват мыши отключён — доступно обычное выделение. `/mouse on` для прокрутки."]),
    ("No assistant reply available to copy yet.", ["目前暫無可複製的助手回覆。", "コピーできるアシスタントの回答はまだありません。", "복사할 어시스턴트 응답이 아직 없습니다.", "Noch keine Antwort zum Kopieren vorhanden.", "Aún no hay respuesta del asistente para copiar.", "Aucune réponse de l'assistant à copier pour l'instant.", "Пока нет ответа ассистента для копирования."]),
    ("No previous session found for this workspace; started a new session.", ["目前工作區暫無可恢復的歷史工作階段，已開啟新工作階段。", "このワークスペースに再開可能な履歴がないため、新しいセッションを開始しました。", "이 워크스페이스에 이전 세션이 없어 새 세션을 시작했습니다.", "Keine frühere Sitzung für diesen Workspace gefunden; neue Sitzung gestartet.", "No se encontró una sesión anterior; se inició una nueva sesión.", "Aucune session précédente trouvée ; nouvelle session démarrée.", "Предыдущая сессия для рабочей области не найдена; начата новая."]),
    ("Command unavailable while a turn is running. Live mid-run commands: /model, /thinking, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear.", ["執行中無法使用該命令。可用即時命令：/model、/thinking、/lang、/guide、/stop、/tasks、/sidebar、/focus、/delegate、/experts、/jobs、/status、/questions、/verbose、/mouse、/copy、/plan show、/clear。", "実行中は使用できません。実行中コマンド：/model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear", "실행 중에는 사용할 수 없는 명령입니다. 실행 중 명령: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear", "Während eines Laufs nicht verfügbar. Live-Befehle: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear", "No disponible durante un turno. Comandos en vivo: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear", "Indisponible pendant un tour. Commandes à chaud : /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear", "Недоступно во время хода. Доступны: /model, /thinking, /lang, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear"]),
    ("Type option number or answer · Enter Submit · PgUp/PgDn Scroll · Esc Cancel", ["輸入選項編號或內容 · Enter 提交 · PgUp/PgDn 捲動 · Esc 取消", "番号または回答を入力 · Enter 送信 · PgUp/PgDn スクロール · Esc キャンセル", "번호 또는 답변 입력 · Enter 제출 · PgUp/PgDn 스크롤 · Esc 취소", "Nummer/Antwort eingeben · Enter Senden · Bild↑/↓ Scrollen · Esc", "Número o respuesta · Enter Enviar · RePág/AvPág Desplazar · Esc", "Option ou réponse · Entrée Envoyer · PgPréc/PgSuiv Défiler · Échap", "Номер или ответ · Enter Отправить · PgUp/PgDn Прокрутка · Esc"]),
    ("↑↓ Select · Enter Confirm · PgUp/PgDn Scroll · 1/2/3/n shortcuts", ["↑↓ 選擇 · Enter 確認 · PgUp/PgDn 捲動 · 1/2/3/n 快捷回應", "↑↓ 選択 · Enter 決定 · PgUp/PgDn スクロール · 1/2/3/n ショートカット", "↑↓ 선택 · Enter 확인 · PgUp/PgDn 스크롤 · 1/2/3/n 단축키", "↑↓ Wählen · Enter Bestätigen · Bild↑/↓ Scrollen · 1/2/3/n", "↑↓ Elegir · Enter Confirmar · RePág/AvPág Desplazar · 1/2/3/n", "↑↓ Choisir · Entrée Valider · PgPréc/PgSuiv Défiler · 1/2/3/n", "↑↓ Выбор · Enter Подтвердить · PgUp/PgDn Прокрутка · 1/2/3/n"]),
    ("↑↓ Select · Enter Confirm · PgUp/PgDn Scroll · 1/y 2/a 3/r/Esc 4/n 5/s", ["↑↓ 選擇 · Enter 確認 · PgUp/PgDn 捲動 · 快捷鍵 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 選択 · Enter 決定 · PgUp/PgDn スクロール · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 선택 · Enter 확인 · PgUp/PgDn 스크롤 · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Wählen · Enter Bestätigen · Bild↑/↓ Scrollen · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Elegir · Enter Confirmar · RePág/AvPág Desplazar · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Choisir · Entrée Valider · PgPréc/PgSuiv Défiler · 1/y 2/a 3/r/Échap 4/n 5/s", "↑↓ Выбор · Enter Подтвердить · PgUp/PgDn Прокрутка · 1/y 2/a 3/r/Esc 4/n 5/s"]),
    ("⠋ Compacting context in the background… (you can keep working; the result will be reported here)", ["⠋ 正在背景壓縮上下文…（可繼續工作，完成後會在此回報結果）", "⠋ バックグラウンドでコンテキストを圧縮中…（作業を続けられます）", "⠋ 백그라운드에서 컨텍스트를 압축하는 중… (계속 작업할 수 있습니다)", "⠋ Kontext wird im Hintergrund komprimiert… (Sie können weiterarbeiten)", "⠋ Compactando el contexto en segundo plano… (puedes seguir trabajando)", "⠋ Compaction du contexte en arrière-plan… (vous pouvez continuer)", "⠋ Сжатие контекста в фоне… (можно продолжать работу)"]),
    // Additional TUI command & fallback strings
    ("Usage: /worktree create <path> [branch]", ["用法：/worktree create <路徑> [分支]", "使用法：/worktree create <パス> [ブランチ]", "사용법: /worktree create <경로> [브랜치]", "Verwendung: /worktree create <Pfad> [Branch]", "Uso: /worktree create <ruta> [rama]", "Usage : /worktree create <chemin> [branche]", "Использование: /worktree create <путь> [ветка]"]),
    ("Usage: /worktree remove <path>", ["用法：/worktree remove <路徑>", "使用法：/worktree remove <パス>", "사용법: /worktree remove <경로>", "Verwendung: /worktree remove <Pfad>", "Uso: /worktree remove <ruta>", "Usage : /worktree remove <chemin>", "Использование: /worktree remove <путь>"]),
    ("Usage: /worktree integrate <path> [merge|cherry_pick]", ["用法：/worktree integrate <路徑> [merge|cherry_pick]", "使用法：/worktree integrate <パス> [merge|cherry_pick]", "사용법: /worktree integrate <경로> [merge|cherry_pick]", "Verwendung: /worktree integrate <Pfad> [merge|cherry_pick]", "Uso: /worktree integrate <ruta> [merge|cherry_pick]", "Usage : /worktree integrate <chemin> [merge|cherry_pick]", "Использование: /worktree integrate <путь> [merge|cherry_pick]"]),
    ("Goal title and objective must not be empty.", ["目標標題與內容不能為空。", "目標のタイトルと内容は空にできません。", "목표 제목과 내용은 비어 있을 수 없습니다.", "Zieltitel und Zielsetzung dürfen nicht leer sein.", "El título y el objetivo no pueden estar vacíos.", "Le titre et l'objectif ne doivent pas être vides.", "Название и описание цели не могут быть пустыми."]),
    ("Usage: /goal status <goal-id>", ["用法：/goal status <目標ID>", "使用法：/goal status <目標ID>", "사용법: /goal status <목표ID>", "Verwendung: /goal status <Ziel-ID>", "Uso: /goal status <id-objetivo>", "Usage : /goal status <id-objectif>", "Использование: /goal status <id-цели>"]),
    ("Usage: /goal pause <goal-id>", ["用法：/goal pause <目標ID>", "使用法：/goal pause <目標ID>", "사용법: /goal pause <목표ID>", "Verwendung: /goal pause <Ziel-ID>", "Uso: /goal pause <id-objetivo>", "Usage : /goal pause <id-objectif>", "Использование: /goal pause <id-цели>"]),
    ("Usage: /goal cancel <goal-id>", ["用法：/goal cancel <目標ID>", "使用法：/goal cancel <目標ID>", "사용법: /goal cancel <목표ID>", "Verwendung: /goal cancel <Ziel-ID>", "Uso: /goal cancel <id-objetivo>", "Usage : /goal cancel <id-objectif>", "Использование: /goal cancel <id-цели>"]),
    ("Usage: /goal run <goal-id>", ["用法：/goal run <目標ID>", "使用法：/goal run <目標ID>", "사용법: /goal run <목표ID>", "Verwendung: /goal run <Ziel-ID>", "Uso: /goal run <id-objetivo>", "Usage : /goal run <id-objectif>", "Использование: /goal run <id-цели>"]),
    ("Usage: /goal [list|create <title> | <objective>|run <id>|pause <id>|cancel <id>|status <id>]", ["用法：/goal [list|create <標題> | <目標>|run <id>|pause <id>|cancel <id>|status <id>]", "使用法：/goal [list|create <題名> | <目的>|run <id>|pause <id>|cancel <id>|status <id>]", "사용법: /goal [list|create <제목> | <목표>|run <id>|pause <id>|cancel <id>|status <id>]", "Verwendung: /goal [list|create <Titel> | <Ziel>|run <id>|pause <id>|cancel <id>|status <id>]", "Uso: /goal [list|create <título> | <objetivo>|run <id>|pause <id>|cancel <id>|status <id>]", "Usage : /goal [list|create <titre> | <objectif>|run <id>|pause <id>|cancel <id>|status <id>]", "Использование: /goal [list|create <название> | <цель>|run <id>|pause <id>|cancel <id>|status <id>]"]),
    ("Usage: /sources add <name> <dir|file|url> <location>", ["用法：/sources add <名稱> <dir|file|url> <位置>", "使用法：/sources add <名前> <dir|file|url> <場所>", "사용법: /sources add <이름> <dir|file|url> <위치>", "Verwendung: /sources add <Name> <dir|file|url> <Ort>", "Uso: /sources add <nombre> <dir|file|url> <ubicación>", "Usage : /sources add <nom> <dir|file|url> <emplacement>", "Использование: /sources add <имя> <dir|file|url> <путь>"]),
    ("Usage: /sources index <source-id>", ["用法：/sources index <來源ID>", "使用法：/sources index <ソースID>", "사용법: /sources index <소스ID>", "Verwendung: /sources index <Quellen-ID>", "Uso: /sources index <id-fuente>", "Usage : /sources index <id-source>", "Использование: /sources index <id-источника>"]),
    ("Usage: /sources search <query>", ["用法：/sources search <關鍵字>", "使用法：/sources search <クエリ>", "사용법: /sources search <검색어>", "Verwendung: /sources search <Abfrage>", "Uso: /sources search <consulta>", "Usage : /sources search <requête>", "Использование: /sources search <запрос>"]),
    ("Usage: /sources [list|add <name> <kind> <location>|index <id>|search <query>]", ["用法：/sources [list|add <名稱> <類型> <位置>|index <id>|search <關鍵字>]", "使用法：/sources [list|add <名前> <種別> <場所>|index <id>|search <クエリ>]", "사용법: /sources [list|add <이름> <유형> <위치>|index <id>|search <검색어>]", "Verwendung: /sources [list|add <Name> <Typ> <Ort>|index <id>|search <Abfrage>]", "Uso: /sources [list|add <nombre> <tipo> <ubicación>|index <id>|search <consulta>]", "Usage : /sources [list|add <nom> <type> <emplacement>|index <id>|search <requête>]", "Использование: /sources [list|add <имя> <тип> <путь>|index <id>|search <запрос>]"]),
    ("Usage: /mcp [list|tools [server-id]|auth <server-id>]", ["用法：/mcp [list|tools [服務ID]|auth <服務ID>]", "使用法：/mcp [list|tools [サーバーID]|auth <サーバーID>]", "사용법: /mcp [list|tools [서버ID]|auth <서버ID>]", "Verwendung: /mcp [list|tools [Server-ID]|auth <Server-ID>]", "Uso: /mcp [list|tools [id-servidor]|auth <id-servidor>]", "Usage : /mcp [list|tools [id-serveur]|auth <id-serveur>]", "Использование: /mcp [list|tools [id-сервера]|auth <id-сервера>]"]),
    ("Active expert: (default assistant)", ["目前專家：（預設主助手）", "現在のエキスパート：（既定アシスタント）", "현재 전문가: (기본 어시스턴트)", "Aktiver Experte: (Standard-Assistent)", "Experto activo: (asistente predeterminado)", "Expert actif : (assistant par défaut)", "Активный эксперт: (основной ассистент)"]),
    ("Built-in roles:", ["內建角色：", "組込ロール：", "기본 역할:", "Integrierte Rollen:", "Roles integrados:", "Rôles intégrés :", "Встроенные роли:"]),
    ("Custom ExpertPeers:", ["自訂專家：", "カスタムエキスパート：", "사용자 지정 전문가:", "Eigene Experten:", "Expertos personalizados:", "Experts personnalisés :", "Пользовательские эксперты:"]),
    ("(clean)\n", ["（乾淨）\n", "（変更なし）\n", "(변경 없음)\n", "(sauber)\n", "(limpio)\n", "(propre)\n", "(чисто)\n"]),
    ("(no diff)", ["（無差異）", "（差分なし）", "(차이 없음)", "(kein Diff)", "(sin cambios)", "(aucune différence)", "(нет различий)"]),
    ("(none)", ["（無）", "（なし）", "(없음)", "(keine)", "(ninguno)", "(aucun)", "(нет)"]),
    ("Summary", ["摘要", "概要", "요약", "Zusammenfassung", "Resumen", "Résumé", "Сводка"]),
    ("Return", ["返回", "戻る", "돌아가기", "Zurück", "Volver", "Retour", "Назад"]),
    ("[retrying response stream]", ["[正在重試回應串流]", "[応答ストリームを再試行中]", "[응답 스트림 재시도 중]", "[Antwort-Stream wird erneut versucht]", "[reintentando flujo de respuesta]", "[nouvelle tentative du flux de réponse]", "[повторная попытка потока ответа]"]),
    ("[reasoning]", ["[思考過程]", "[思考]", "[추론]", "[Denkprozess]", "[razonamiento]", "[réflexion]", "[рассуждения]"]),
    ("Resuming session", ["正在恢復工作階段", "セッションを再開中", "세션 재개 중", "Sitzung wird fortgesetzt", "Reanudando sesión", "Reprise de la session", "Возобновление сессии"]),
    ("Active expert", ["目前專家", "現在のエキスパート", "현재 전문가", "Aktiver Experte", "Experto activo", "Expert actif", "Активный эксперт"]),
    ("goal create error", ["建立目標失敗", "目標作成エラー", "목표 생성 오류", "Ziel-Erstellungsfehler", "Error al crear objetivo", "Erreur de création d'objectif", "Ошибка создания цели"]),
    ("goal status error", ["取得目標狀態失敗", "目標状態エラー", "목표 상태 오류", "Ziel-Statusfehler", "Error de estado de objetivo", "Erreur d'état d'objectif", "Ошибка статуса цели"]),
    ("goal pause error", ["暫停目標失敗", "目標一時停止エラー", "목표 일시 중지 오류", "Ziel-Pausefehler", "Error al pausar objetivo", "Erreur de mise en pause", "Ошибка паузы цели"]),
    ("goal cancel error", ["取消目標失敗", "目標キャンセルエラー", "목표 취소 오류", "Ziel-Abbruchfehler", "Error al cancelar objetivo", "Erreur d'annulation", "Ошибка отмены цели"]),
    ("goal run error", ["執行目標失敗", "目標実行エラー", "목표 실행 오류", "Ziel-Ausführungsfehler", "Error al ejecutar objetivo", "Erreur d'exécution", "Ошибка запуска цели"]),
    ("sources list error", ["取得資料來源列表失敗", "ソース一覧エラー", "소스 목록 오류", "Quellen-Listenfehler", "Error al listar fuentes", "Erreur de liste des sources", "Ошибка списка источников"]),
    ("sources add error", ["新增資料來源失敗", "ソース追加エラー", "소스 추가 오류", "Quellen-Hinzufügefehler", "Error al añadir fuente", "Erreur d'ajout de source", "Ошибка добавления источника"]),
    ("sources index error", ["索引資料來源失敗", "ソース索引エラー", "소스 인덱싱 오류", "Quellen-Indexfehler", "Error al indexar fuente", "Erreur d'indexation", "Ошибка индексации источника"]),
    ("sources search error", ["檢索資料來源失敗", "ソース検索エラー", "소스 검색 오류", "Quellen-Suchfehler", "Error al buscar fuentes", "Erreur de recherche", "Ошибка поиска источников"]),
    ("mcp auth error", ["MCP 授權失敗", "MCP認証エラー", "MCP 인증 오류", "MCP-Auth-Fehler", "Error de autenticación MCP", "Erreur d'authentification MCP", "Ошибка авторизации MCP"]),
    ("failed to open vault", ["開啟金庫失敗", "Vaultを開けません", "Vault 열기 실패", "Vault konnte nicht geöffnet werden", "Error al abrir el almacén", "Impossible d'ouvrir le coffre", "Не удалось открыть хранилище"]),
    ("MCP OAuth failed", ["MCP OAuth 授權失敗", "MCP OAuth認証に失敗", "MCP OAuth 인증 실패", "MCP OAuth fehlgeschlagen", "Error de OAuth MCP", "Échec OAuth MCP", "Ошибка MCP OAuth"]),
];

fn lookup_catalog(en: &str, locale: TuiLocale) -> Option<&'static str> {
    let idx = (locale as usize).checked_sub(2)?;
    CATALOG.iter().find(|(k, _)| *k == en).map(|(_, row)| row[idx])
}

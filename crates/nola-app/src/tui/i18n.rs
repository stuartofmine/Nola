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

    pub(crate) fn code(self) -> &'static str { LOCALE_CODES[self as usize] }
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
        // Asking macOS starts a program, so ask once.
        #[cfg(target_os = "macos")]
        {
            static SYSTEM: std::sync::OnceLock<Option<TuiLocale>> = std::sync::OnceLock::new();
            if let Some(locale) = SYSTEM.get_or_init(Self::system_language) { return *locale; }
        }
        Self::En
    }

    #[cfg(target_os = "macos")]
    fn system_language() -> Option<Self> {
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
                            return Some(loc);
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
                    return Some(loc);
                }
            }
        }
        None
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

    pub(crate) fn first_run_model_setup_guide(self) -> &'static str {
        self.pick([
            "No model is configured yet. Get started in 30 seconds:\n  • Interactive CLI setup:   nola config  (or: nola config edit)\n  • Auto-import local keys:  nola model import\n  • Visual browser setup:    nola web",
            "当前尚未配置任何模型，30 秒即可完成初始化：\n  • 终端交互式配置向导： nola config（或 nola config edit）\n  • 自动导入本机密钥：   nola model import\n  • 浏览器可视化配置：   nola web",
            "目前尚未設定任何模型，30 秒即可完成初始化：\n  • 終端互動式設定精靈： nola config（或 nola config edit）\n  • 自動匯入本機金鑰：   nola model import\n  • 瀏覽器視覺化設定：   nola web",
            "モデルがまだ設定されていません。次のいずれかで 30 秒で開始できます：\n  • 対話型セットアップ：     nola config（または nola config edit）\n  • ローカルキー自動取込：   nola model import\n  • ブラウザ画面で設定：     nola web",
            "아직 설정된 모델이 없습니다. 30초 만에 시작해 보세요:\n  • 대화형 설정 마법사:      nola config (또는 nola config edit)\n  • 로컬 키 자동 가져오기:   nola model import\n  • 웹 브라우저에서 설정:    nola web",
            "Noch kein Modell konfiguriert. In 30 Sekunden startklar:\n  • Interaktiver Assistent:  nola config (oder nola config edit)\n  • Lokale Schlüssel laden:  nola model import\n  • Im Browser einrichten:   nola web",
            "Aún no hay ningún modelo configurado. Empieza en 30 segundos:\n  • Asistente interactivo:   nola config (o nola config edit)\n  • Importar claves locales: nola model import\n  • Configurar en navegador: nola web",
            "Aucun modèle n’est encore configuré. Démarrez en 30 secondes :\n  • Assistant interactif :   nola config (ou nola config edit)\n  • Importer clés locales :  nola model import\n  • Interface navigateur :   nola web",
            "Модель ещё не настроена. Начните работу за 30 секунд:\n  • Интерактивный мастер:    nola config (или nola config edit)\n  • Импорт локальных ключей: nola model import\n  • Настройка в браузере:    nola web",
        ])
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

    pub(crate) fn model_error_or_onboarding(self, has_any_connections: bool) -> &'static str {
        if has_any_connections {
            self.unavailable_model()
        } else {
            self.first_run_model_setup_guide()
        }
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
        const MINIMAL: [&str; 9] = ["minimal", "极低", "極低", "最小", "최소", "minimal", "mínimo", "minimal", "мин"];
        const XHIGH: [&str; 9] = ["extra high", "极高", "極高", "非常に高", "매우 높음", "sehr hoch", "muy alto", "très haut", "оч. выс"];
        const MAX: [&str; 9] = ["maximum", "最高", "最高", "最大", "최대", "maximal", "máximo", "maximum", "макс"];
        const ULTRA: [&str; 9] = ["ultra", "超高", "超高", "ウルトラ", "울트라", "ultra", "ultra", "ultra", "ультра"];
        const CUSTOM: [&str; 9] = ["custom", "自定义", "自訂", "カスタム", "사용자 지정", "benutzerdef.", "pers.", "perso", "свой"];
        self.pick(match effort.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("" | "auto" | "automatic" | "default") => AUTO,
            Some("none" | "off") => NONE,
            Some("low") => LOW,
            Some("medium") => MED,
            Some("high") => HIGH,
            Some("minimal") => MINIMAL,
            Some("xhigh") => XHIGH,
            Some("max") => MAX,
            Some("ultra") => ULTRA,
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
        use nola_modules::command_lists::{COMPLETED, FAILED, INTERRUPTED, RUNNING, STOPPED};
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
        if count == 1 {
            return self.pick(["1 tool", "1 个工具", "1 個工具", "1 個のツール", "도구 1개", "1 Werkzeug", "1 herramienta", "1 outil", "1 инстр."]).into();
        }
        self.fmt([
            "{0} tools", "{0} 个工具", "{0} 個工具", "{0} 個のツール",
            "도구 {0}개", "{0} Werkzeuge", "{0} herramientas", "{0} outils", "{0} инстр.",
        ], &[("{0}", &c)])
    }

    pub(crate) fn tool_label(self, name: &str) -> &str {
        static CATALOG: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../../../../shared/localization/tool-names.json"))
                .expect("valid shared tool catalog")
        });
        // Agents spell their tools differently: `WebFetch`, `web-fetch`.
        let key = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        let canonical = CATALOG["aliases"][&key].as_str().unwrap_or(&key);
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
            ("workspace_auto profile requires approval for desktop control via computer", "", false, [
                "工作区自主模式下桌面控制（computer）需要确认", "工作區自主模式下桌面控制（computer）需要確認",
                "ワークスペース自律モードではデスクトップ操作（computer）に承認が必要です", "워크스페이스 자율 모드에서는 데스크톱 제어(computer)에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert die Desktop-Steuerung (computer) eine Genehmigung", "El modo workspace_auto requiere aprobación para el control de escritorio (computer)",
                "Le mode workspace_auto nécessite une approbation pour le contrôle du bureau (computer)", "В режиме workspace_auto управление рабочим столом (computer) требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for desktop control via computer_use", "", false, [
                "工作区自主模式下桌面控制（computer_use）需要确认", "工作區自主模式下桌面控制（computer_use）需要確認",
                "ワークスペース自律モードではデスクトップ操作（computer_use）に承認が必要です", "워크스페이스 자율 모드에서는 데스크톱 제어(computer_use)에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert die Desktop-Steuerung (computer_use) eine Genehmigung", "El modo workspace_auto requiere aprobación para el control de escritorio (computer_use)",
                "Le mode workspace_auto nécessite une approbation pour le contrôle du bureau (computer_use)", "В режиме workspace_auto управление рабочим столом (computer_use) требует подтверждения",
            ]),
            ("workspace_auto profile requires approval for browser upload_file", "", false, [
                "工作区自主模式下浏览器上传本地文件（upload_file）需要确认", "工作區自主模式下瀏覽器上傳本機檔案（upload_file）需要確認",
                "ワークスペース自律モードではブラウザでのファイルアップロード（upload_file）に承認が必要です", "워크스페이스 자율 모드에서는 브라우저 파일 업로드(upload_file)에 승인이 필요합니다",
                "Im Modus workspace_auto erfordert der Datei-Upload im Browser (upload_file) eine Genehmigung", "El modo workspace_auto requiere aprobación para subir archivos en el navegador (upload_file)",
                "Le mode workspace_auto nécessite une approbation pour le téléversement de fichier (upload_file)", "В режиме workspace_auto загрузка файлов в браузере (upload_file) требует подтверждения",
            ]),
            ("reading another conversation requires confirmation", "", false, [
                "读取其他会话的历史记录需要确认", "讀取其他對話的歷史記錄需要確認",
                "他の会話履歴の読み取りには確認が必要です", "다른 대화 기록을 읽으려면 확인이 필요합니다",
                "Das Lesen eines anderen Gesprächs erfordert eine Bestätigung", "Leer otra conversación requiere confirmación",
                "La lecture d’une autre conversation nécessite une confirmation", "Чтение другого диалога требует подтверждения",
            ]),
            ("command requested execution outside workspace sandbox", "", false, [
                "命令请求在工作区沙盒外执行，需要确认", "命令請求在工作區沙盒外執行，需要確認",
                "ワークスペースサンドボックス外でのコマンド実行に確認が必要です", "워크스페이스 샌드박스 외부에서 명령을 실행하려면 확인이 필요합니다",
                "Befehl soll außerhalb der Workspace-Sandbox ausgeführt werden", "El comando solicitó ejecutarse fuera del sandbox del espacio de trabajo",
                "La commande demande une exécution hors du bac à sable de l’espace de travail", "Команда запрашивает выполнение вне песочницы рабочей папки",
            ]),
            ("sensitive file read requires confirmation: ", "", false, [
                "读取敏感文件需要确认：{0}", "讀取敏感檔案需要確認：{0}",
                "機密ファイルの読み取りには確認が必要です：{0}", "민감한 파일 읽기에 확인이 필요합니다: {0}",
                "Lesen sensibler Dateien erfordert Bestätigung: {0}", "La lectura de archivo sensible requiere confirmación: {0}",
                "La lecture d’un fichier sensible nécessite une confirmation : {0}", "Чтение конфиденциального файла требует подтверждения: {0}",
            ]),
            ("sensitive file access requires confirmation: ", "", false, [
                "访问敏感文件需要确认：{0}", "存取敏感檔案需要確認：{0}",
                "機密ファイルへのアクセスには確認が必要です：{0}", "민감한 파일 접근에 확인이 필요합니다: {0}",
                "Zugriff auf sensible Dateien erfordert Bestätigung: {0}", "El acceso a archivo sensible requiere confirmación: {0}",
                "L’accès à un fichier sensible nécessite une confirmation : {0}", "Доступ к конфиденциальному файлу требует подтверждения: {0}",
            ]),
            ("outbound external send via '", "' requires confirmation", true, [
                "通过「{0}」对外发送消息需要确认", "透過「{0}」對外傳送訊息需要確認",
                "「{0}」による外部送信には確認が必要です", "'{0}'을(를) 통한 외부 전송에는 확인이 필요합니다",
                "Externes Senden über „{0}“ erfordert Bestätigung", "El envío externo mediante «{0}» requiere confirmación",
                "L’envoi externe via « {0} » nécessite une confirmation", "Внешняя отправка через «{0}» требует подтверждения",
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

    pub(super) fn exit_hint(self) -> &'static str {
        self.pick([
            "Press Ctrl+C again to exit", "再按一次 Ctrl+C 退出", "再按一次 Ctrl+C 離開", "もう一度 Ctrl+C で終了", "Ctrl+C를 다시 누르면 종료",
            "Strg+C erneut drücken zum Beenden", "Pulsa Ctrl+C otra vez para salir", "Appuyez encore sur Ctrl+C pour quitter", "Нажмите Ctrl+C ещё раз для выхода",
        ])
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
        const SHORTCUTS: [(&str, [&str; 9]); 8] = [
            ("/model", ["switch model", "切换模型", "切換模型", "モデル切替", "모델 전환", "Modell wechseln", "cambiar modelo", "changer de modèle", "сменить модель"]),
            ("/experts", ["choose expert", "选择专家角色", "選擇專家角色", "エキスパート選択", "전문가 선택", "Experten wählen", "elegir experto", "choisir un expert", "выбрать эксперта"]),
            ("/delegate", ["spawn subagent", "委派子智能体", "委派子智慧體", "サブエージェント起動", "서브에이전트 위임", "Subagent starten", "delegar subagente", "déléguer un sous-agent", "запустить субагента"]),
            ("Ctrl+B", ["toggle agents panel", "开关委派侧边栏", "開關委派側邊欄", "委任サイドバー切替", "위임 사이드바 전환", "Seitenleiste ein/aus", "panel de agentes", "panneau d'agents", "панель агентов"]),
            ("Ctrl+R", ["search history", "搜索历史消息", "搜尋歷史訊息", "履歴を検索", "이전 메시지 검색", "Verlauf durchsuchen", "buscar en el historial", "chercher dans l’historique", "поиск по истории"]),
            ("!cmd", ["run a command", "直接运行命令", "直接執行命令", "コマンドを実行", "명령 실행", "Befehl ausführen", "ejecutar un comando", "lancer une commande", "выполнить команду"]),
            ("/lang", ["switch language", "切换界面语言", "切換介面語言", "言語を切替", "언어 전환", "Sprache wechseln", "cambiar idioma", "changer de langue", "сменить язык"]),
            ("/help", ["all commands", "全部命令", "全部命令", "全コマンド", "전체 명령어", "alle Befehle", "todos los comandos", "toutes les commandes", "все команды"]),
        ];
        if wide {
            (0..SHORTCUTS.len() / 2).map(|row| {
                let (c1, d1) = (SHORTCUTS[row * 2].0, self.pick(SHORTCUTS[row * 2].1));
                let (c2, d2) = (SHORTCUTS[row * 2 + 1].0, self.pick(SHORTCUTS[row * 2 + 1].1));
                let pad = 20usize.saturating_sub(super::str_display_width(d1)).max(2);
                format!(
                    "   \x1b[38;5;250m{c1:<9}\x1b[0m \x1b[38;5;245m{d1}{}\x1b[38;5;250m{c2:<10}\x1b[0m \x1b[38;5;245m{d2}\x1b[0m",
                    " ".repeat(pad)
                )
            }).collect()
        } else {
            SHORTCUTS[..4].iter().map(|(c, rows)| {
                let d = self.pick(*rows);
                format!("   \x1b[38;5;250m{c:<10}\x1b[0m \x1b[38;5;245m{d}\x1b[0m")
            }).collect()
        }
    }

    /// The model that an external agent takes when nobody chose one.
    pub(super) fn own_default(self) -> &'static str {
        self.pick(["default", "默认", "預設", "既定", "기본값", "Standard", "predeterminado", "par défaut", "по умолчанию"])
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
            "Session '{0}' not found. Run /resume to list them.",
            "未找到会话 '{0}'，可输入 /resume 查看列表。",
            "找不到工作階段 '{0}'，可輸入 /resume 查看列表。",
            "セッション '{0}' が見つかりません。/resume で一覧を表示できます。",
            "세션 '{0}'을(를) 찾을 수 없습니다. /resume 로 목록을 확인하세요.",
            "Sitzung '{0}' nicht gefunden. /resume listet Sitzungen auf.",
            "Sesión '{0}' no encontrada. Usa /resume para ver la lista.",
            "Session '{0}' introuvable. Utilisez /resume pour la liste.",
            "Сессия '{0}' не найдена. Список: /resume.",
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
    ("Type to filter…", ["輸入關鍵字過濾…", "キーワードで絞り込み…", "필터링할 키워드 입력…", "Zum Filtern tippen…", "Escribe para filtrar…", "Tapez pour filtrer…", "Введите для фильтрации…"]),
    ("Type option number or answer...", ["輸入選項編號或回答...", "番号または回答を入力...", "옵션 번호 또는 답변 입력...", "Nummer oder Antwort eingeben...", "Escribe el número o respuesta...", "Numéro d'option ou réponse...", "Введите номер варианта или ответ..."]),
    ("↑↓ Select · Tab Complete · Enter Run · Esc Dismiss", ["↑↓ 選擇 · Tab 補全 · Enter 執行 · Esc 收起", "↑↓ 選択 · Tab 補完 · Enter 実行 · Esc 閉じる", "↑↓ 선택 · Tab 완성 · Enter 실행 · Esc 닫기", "↑↓ Wählen · Tab Ergänzen · Enter Ausführen · Esc", "↑↓ Elegir · Tab Completar · Enter Ejecutar · Esc", "↑↓ Choisir · Tab Compléter · Entrée Lancer · Échap", "↑↓ Выбор · Tab Дополнить · Enter Выполнить · Esc"]),
    ("↑↓ Model · ←→ Thinking · Type to filter · Enter Next · Esc Cancel", ["↑↓ 選擇模型 · ←→ 切換思考強度 · 輸入過濾 · Enter 下一步 · Esc 取消", "↑↓ モデル · ←→ 思考強度 · 絞り込み · Enter 次へ · Esc キャンセル", "↑↓ 모델 · ←→ 사고 강도 · 필터 입력 · Enter 다음 · Esc 취소", "↑↓ Modell · ←→ Denken · Filtern · Enter Weiter · Esc", "↑↓ Modelo · ←→ Pensar · Filtrar · Enter Siguiente · Esc", "↑↓ Modèle · ←→ Réflexion · Filtrer · Entrée Suivant · Échap", "↑↓ Модель · ←→ Мышление · Фильтр · Enter Далее · Esc"]),
    ("↑↓ Select · Type to filter · Enter Run · Esc Close", ["↑↓ 選擇 · 輸入過濾 · Enter 執行 · Esc 關閉", "↑↓ 選択 · 絞り込み入力 · Enter 実行 · Esc 閉じる", "↑↓ 선택 · 필터 입력 · Enter 실행 · Esc 닫기", "↑↓ Auswählen · Filtern · Enter Ausführen · Esc Schließen", "↑↓ Elegir · Filtrar · Enter Ejecutar · Esc Cerrar", "↑↓ Choisir · Filtrer · Entrée Lancer · Échap Fermer", "↑↓ Выбор · Фильтр · Enter Выполнить · Esc Закрыть"]),
    ("↑↓ Select · Type to filter · Enter Confirm · Esc Cancel", ["↑↓ 選擇 · 輸入關鍵字過濾 · Enter 確認切換 · Esc 取消", "↑↓ 選択 · 絞り込み入力 · Enter 決定 · Esc キャンセル", "↑↓ 선택 · 필터 입력 · Enter 확인 · Esc 취소", "↑↓ Auswählen · Filtern · Enter Bestätigen · Esc Abbrechen", "↑↓ Elegir · Filtrar · Enter Confirmar · Esc Cancelar", "↑↓ Choisir · Filtrer · Entrée Valider · Échap Annuler", "↑↓ Выбор · Фильтр · Enter Подтвердить · Esc Отмена"]),
    ("No matching items", ["沒有符合項目", "一致する項目がありません", "일치하는 항목 없음", "Keine Treffer", "Sin coincidencias", "Aucun élément correspondant", "Совпадений не найдено"]),
    ("Permission Approval", ["權限審批", "権限の承認", "권한 승인", "Berechtigungsanfrage", "Aprobación de permisos", "Approbation de permission", "Подтверждение доступа"]),
    ("Tool", ["工具", "ツール", "도구", "Werkzeug", "Herramienta", "Outil", "Инструмент"]),
    ("Target", ["目標", "対象", "대상", "Ziel", "Objetivo", "Cible", "Цель"]),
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
    ("Select Expert Persona (/delegate <@name> <task> to spawn)", ["選擇專家角色（/delegate <@專家> <任務> 可直接委派）", "エキスパート選択（/delegate <@名前> <タスク> で委任）", "전문가 선택 (/delegate <@이름> <작업> 으로 위임)", "Experten wählen (/delegate <@Name> <Aufgabe>)", "Elegir experto (/delegate <@nombre> <tarea>)", "Choisir un expert (/delegate <@nom> <tâche>)", "Выбор эксперта (/delegate <@имя> <задача>)"]),
    ("automatic", ["自動 (auto)", "自動 (auto)", "자동 (auto)", "Automatisch (auto)", "Automático (auto)", "Automatique (auto)", "Авто (auto)"]),
    ("none", ["關閉 (none)", "オフ (none)", "끔 (none)", "Aus (none)", "Desactivado (none)", "Aucun (none)", "Выкл (none)"]),
    ("low", ["輕度 (low)", "低 (low)", "낮음 (low)", "Niedrig (low)", "Bajo (low)", "Bas (low)", "Низкий (low)"]),
    ("medium", ["中等 (medium)", "中 (medium)", "보통 (medium)", "Mittel (medium)", "Medio (medium)", "Moyen (medium)", "Средний (medium)"]),
    ("high", ["深度 (high)", "高 (high)", "높음 (high)", "Hoch (high)", "Alto (high)", "Élevé (high)", "Высокий (high)"]),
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
    ("Turn cancelled.", ["目前輪次已中斷。", "ターンを中断しました。", "현재 턴이 취소되었습니다.", "Lauf abgebrochen.", "Turno cancelado.", "Tour annulé.", "Ход отменён."]),
    ("Turn ended without a final reply (a tool call was blocked or declined).", ["本輪未產生最終回覆（工具呼叫被攔截或已取消）。", "最終応答なしで終了しました（ツール実行がブロックまたは拒否されました）。", "최종 응답 없이 종료되었습니다 (도구 호출이 차단되거나 거부됨).", "Lauf ohne Antwort beendet (Tool-Aufruf blockiert oder abgelehnt).", "El turno terminó sin respuesta final (herramienta bloqueada o denegada).", "Tour terminé sans réponse finale (outil bloqué ou refusé).", "Ход завершён без ответа (вызов инструмента заблокирован или отклонён)."]),
    ("Loaded recent messages", ["已載入最近訊息", "最近のメッセージを読み込みました", "최근 메시지 불러옴", "Letzte Nachrichten geladen", "Mensajes recientes cargados", "Messages récents chargés", "Загружены недавние сообщения"]),
    ("Resumed session", ["已恢復工作階段", "セッションを再開しました", "세션 재개됨", "Sitzung fortgesetzt", "Sesión reanudada", "Session reprise", "Сессия возобновлена"]),
    ("No saved sessions to resume.", ["暫無可恢復的歷史工作階段。", "再開できるセッションがありません。", "재개할 저장된 세션이 없습니다.", "Keine gespeicherten Sitzungen.", "No hay sesiones guardadas.", "Aucune session enregistrée.", "Нет сохранённых сессий."]),
    ("Started new session (cleared session grants):", ["已開啟新工作階段（已清空授權）：", "新しいセッションを開始しました：", "새 세션을 시작했습니다:", "Neue Sitzung gestartet:", "Nueva sesión iniciada:", "Nouvelle session démarrée :", "Начата новая сессия:"]),
    ("No sessions recorded yet.", ["暫無歷史工作階段記錄。", "保存されたセッションはありません。", "기록된 세션이 없습니다.", "Noch keine Sitzungen.", "Sin sesiones registradas.", "Aucune session enregistrée.", "Сессий пока нет."]),
    ("A turn is already running. Use /guide <msg> to steer, /model or /thinking to switch live, or Esc/Ctrl+C to cancel.", ["目前已有任務執行中。可用 /guide <訊息> 引導、/model 或 /thinking 即時切換，或按 Esc/Ctrl+C 中斷。", "現在実行中です。/guide で誘導、/model や /thinking でライブ切替、Esc/Ctrl+C で中断できます。", "이미 실행 중입니다. /guide 로 안내하거나 /model, /thinking 으로 전환, Esc/Ctrl+C로 취소하세요.", "Ein Lauf ist aktiv. Nutze /guide, /model, /thinking oder Esc/Ctrl+C zum Abbrechen.", "Hay un turno activo. Usa /guide, /model, /thinking o Esc/Ctrl+C para cancelar.", "Un tour est en cours. Utilisez /guide, /model, /thinking ou Échap/Ctrl+C.", "Ход уже выполняется. Используйте /guide, /model, /thinking или Esc/Ctrl+C."]),
    ("No active subagent focused to stop.", ["目前沒有可停止的執行中子智慧體。", "停止対象の実行中サブエージェントがありません。", "중지할 활성 서브에이전트가 없습니다.", "Kein aktiver Subagent im Fokus.", "No hay subagente activo enfocado.", "Aucun sous-agent actif ciblé.", "Нет активного субагента в фокусе."]),
    ("expanded", ["已展開", "展開", "펼침", "erweitert", "expandido", "développé", "развёрнуто"]),
    ("compact", ["已摺疊", "折りたたみ", "접힘", "kompakt", "compacto", "compact", "свёрнуто"]),
    ("Reasoning & tool detail display", ["思考過程與工具詳情顯示", "思考過程とツール詳細の表示", "사고 과정 및 도구 상세 표시", "Anzeige von Denken & Tool-Details", "Visualización de razonamiento y herramientas", "Affichage de la réflexion et des outils", "Отображение рассуждений и инструментов"]),
    ("on", ["啟用", "オン", "켜짐", "an", "on", "actif", "вкл"]),
    ("off", ["停用", "オフ", "꺼짐", "aus", "off", "inactif", "выкл"]),
    ("Plan Mode", ["計畫模式", "プランモード", "플랜 모드", "Planmodus", "Modo Plan", "Mode Plan", "Режим плана"]),
    ("ON [PLAN]", ["已開啟 [計畫]", "オン [プラン]", "켜짐 [플랜]", "AN [PLAN]", "ACTIVO [PLAN]", "ACTIF [PLAN]", "ВКЛ [ПЛАН]"]),
    ("OFF", ["已關閉", "オフ", "꺼짐", "AUS", "DESACTIVADO", "DÉSACTIVÉ", "ВЫКЛ"]),
    ("Plan Mode enabled [PLAN]. Mutating tools are gated until plan approval.", ["計畫模式已開啟。寫入與變更工具將在計畫核准前被攔截。", "プランモードを有効にしました。計画承認まで変更系ツールは制限されます。", "플랜 모드가 활성화되었습니다. 계획 승인 전까지 변경 도구가 제한됩니다.", "Planmodus aktiviert [PLAN]. Ändernde Tools sind bis zur Freigabe gesperrt.", "Modo Plan activado [PLAN]. Las herramientas de escritura quedan bloqueadas.", "Mode Plan activé [PLAN]. Les outils de modification sont bloqués.", "Режим плана включён [ПЛАН]. Изменяющие инструменты заблокированы до утверждения."]),
    ("Plan Mode disabled.", ["計畫模式已關閉。", "プランモードを無効にしました。", "플랜 모드가 비활성화되었습니다.", "Planmodus deaktiviert.", "Modo Plan desactivado.", "Mode Plan désactivé.", "Режим плана отключён."]),
    ("Plan", ["計畫", "計画", "계획", "Plan", "Plan", "Plan", "План"]),
    ("Mission Control sidebar opened (Ctrl+B to toggle, Ctrl+J/P to focus, Ctrl+X to stop).", ["已展開右側任務與委派邊欄（Ctrl+B 開關 · Ctrl+J/P 切換焦點 · Ctrl+X 停止子任務）。", "サイドバーを開きました（Ctrl+B 切替 · Ctrl+J/P フォーカス · Ctrl+X 停止）。", "오른쪽 사이드바를 열었습니다 (Ctrl+B 전환 · Ctrl+J/P 포커스 · Ctrl+X 중지).", "Seitenleiste geöffnet (Ctrl+B ein/aus · Ctrl+J/P Fokus · Ctrl+X Stopp).", "Barra lateral abierta (Ctrl+B alternar · Ctrl+J/P foco · Ctrl+X parar).", "Panneau latéral ouvert (Ctrl+B basculer · Ctrl+J/P focus · Ctrl+X stop).", "Боковая панель открыта (Ctrl+B вкл/выкл · Ctrl+J/P фокус · Ctrl+X стоп)."]),
    ("Mission Control sidebar hidden (Ctrl+B to reopen).", ["已收起右側任務與委派邊欄（Ctrl+B 可隨時重新打開）。", "サイドバーを閉じました（Ctrl+B で再表示）。", "사이드바를 숨겼습니다 (Ctrl+B로 다시 열기).", "Seitenleiste ausgeblendet (Ctrl+B zum Öffnen).", "Barra lateral oculta (Ctrl+B para abrir).", "Panneau latéral masqué (Ctrl+B pour rouvrir).", "Боковая панель скрыта (Ctrl+B чтобы открыть)."]),
    ("Focus set to Main Session (auto-follows active subagents).", ["焦點已切回主工作階段（自動跟隨執行中的子智慧體）。", "フォーカスをメインセッションに戻しました。", "포커스를 메인 세션으로 되돌렸습니다.", "Fokus auf Hauptsitzung gesetzt.", "Foco devuelto a la sesión principal.", "Focus remis sur la session principale.", "Фокус возвращён на основную сессию."]),
    ("Focused subagent:", ["已聚焦子智慧體：", "フォーカス：", "포커스:", "Fokussiert:", "Enfocado:", "Ciblé :", "В фокусе:"]),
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
    ("No turn currently running — starting turn with your guidance.", ["目前無執行中輪次，將直接傳送該引導訊息。", "実行中ではないためそのまま送信します。", "실행 중인 턴이 없어 바로 전송합니다.", "Kein aktiver Lauf — starte neuen Lauf damit.", "No hay turno activo — iniciando nuevo turno.", "Aucun tour actif — démarrage avec votre message.", "Нет активного хода — запускаю новый с этим текстом."]),
    ("No pending user questions.", ["暫無待回答的提問。", "未回答の質問はありません。", "대기 중인 질문이 없습니다.", "Keine offenen Rückfragen.", "No hay preguntas pendientes.", "Aucune question en attente.", "Нет ожидающих вопросов."]),
    ("default", ["預設主助手", "既定", "기본", "Standard", "predeterminado", "défaut", "по умолчанию"]),
    ("Context: n/a", ["上下文：暫無資料", "コンテキスト：なし", "컨텍스트: 없음", "Kontext: k. A.", "Contexto: n/d", "Contexte : n/d", "Контекст: н/д"]),
    ("Exported transcript to", ["已匯出對話記錄至", "エクスポート先：", "내보내기 완료:", "Exportiert nach", "Exportado a", "Exporté vers", "Экспортировано в"]),
    ("No pending attachments. Use `/attach <path>` or `@<path>` in a prompt.", ["暫無待傳送附件。可用 `/attach <路徑>` 或 `@<路徑>` 附加檔案。", "添付ファイルはありません。`/attach <パス>` または `@<パス>` で添付できます。", "대기 중인 첨부파일이 없습니다. `/attach <경로>` 또는 `@<경로>` 를 사용하세요.", "Keine Anhänge. Nutze `/attach <Pfad>` oder `@<Pfad>`.", "Sin adjuntos. Usa `/attach <ruta>` o `@<ruta>`.", "Aucune pièce jointe. Utilisez `/attach <chemin>` ou `@<chemin>`.", "Нет вложений. Используйте `/attach <путь>` или `@<путь>`."]),
    ("Pending attachments:", ["待傳送附件：", "添付予定ファイル：", "대기 중인 첨부파일:", "Anhänge:", "Adjuntos pendientes:", "Pièces jointes :", "Вложения:"]),
    ("Attached", ["已附加", "添付済み", "첨부됨", "Angehängt", "Adjuntado", "Joint", "Прикреплено"]),
    ("Pasted clipboard image", ["已貼上剪貼簿圖片", "クリップボード画像を添付", "클립보드 이미지 붙여넣음", "Bild eingefügt", "Imagen pegada", "Image collée", "Изображение вставлено"]),
    ("Nola v2 Interactive TUI", ["Nola v2 互動式終端", "Nola v2 対話型TUI", "Nola v2 대화형 TUI", "Nola v2 Interaktive TUI", "Nola v2 TUI interactiva", "Nola v2 TUI interactive", "Интерактивная TUI Nola v2"]),
    ("Usage: /export <output-path.txt|.md>", ["用法：/export <匯出路徑.txt|.md>", "使用法：/export <出力先.txt|.md>", "사용법: /export <경로.txt|.md>", "Verwendung: /export <Pfad.txt|.md>", "Uso: /export <ruta.txt|.md>", "Usage : /export <chemin.txt|.md>", "Использование: /export <файл.txt|.md>"]),
    ("compact error", ["壓縮上下文失敗", "圧縮エラー", "압축 오류", "Komprimierungsfehler", "Error al compactar", "Erreur de compactage", "Ошибка сжатия"]),
    ("undo error", ["復原失敗", "元に戻すエラー", "실행 취소 오류", "Rückgängig-Fehler", "Error al deshacer", "Erreur d'annulation", "Ошибка отмены"]),
    ("redo error", ["重做失敗", "やり直しエラー", "다시 실행 오류", "Wiederholen-Fehler", "Error al rehacer", "Erreur de rétablissement", "Ошибка повтора"]),
    ("plan error", ["計畫模式錯誤", "プランエラー", "플랜 오류", "Plan-Fehler", "Error de plan", "Erreur de plan", "Ошибка плана"]),
    ("stop error", ["停止任務失敗", "停止エラー", "중지 오류", "Stopp-Fehler", "Error al detener", "Erreur d'arrêt", "Ошибка остановки"]),
    ("goal list error", ["取得目標列表失敗", "目標一覧エラー", "목표 목록 오류", "Ziel-Fehler", "Error al listar objetivos", "Erreur d'objectifs", "Ошибка списка целей"]),
    ("export error", ["匯出失敗", "エクスポートエラー", "내보내기 오류", "Export-Fehler", "Error al exportar", "Erreur d'export", "Ошибка экспорта"]),
    ("attach error", ["附加檔案失敗", "添付エラー", "첨부 오류", "Anhang-Fehler", "Error al adjuntar", "Erreur de pièce jointe", "Ошибка вложения"]),
    ("paste error", ["貼上失敗", "貼り付けエラー", "붙여넣기 오류", "Einfüge-Fehler", "Error al pegar", "Erreur de collage", "Ошибка вставки"]),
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
    ("Type option number or answer · Enter Submit · PgUp/PgDn Scroll · Esc Cancel", ["輸入選項編號或內容 · Enter 提交 · PgUp/PgDn 捲動 · Esc 取消", "番号または回答を入力 · Enter 送信 · PgUp/PgDn スクロール · Esc キャンセル", "번호 또는 답변 입력 · Enter 제출 · PgUp/PgDn 스크롤 · Esc 취소", "Nummer/Antwort eingeben · Enter Senden · Bild↑/↓ Scrollen · Esc", "Número o respuesta · Enter Enviar · RePág/AvPág Desplazar · Esc", "Option ou réponse · Entrée Envoyer · PgPréc/PgSuiv Défiler · Échap", "Номер или ответ · Enter Отправить · PgUp/PgDn Прокрутка · Esc"]),
    ("↑↓ Select · Enter Confirm · 1/y 2/a 3/r/Esc 4/n 5/s", ["↑↓ 選擇 · Enter 確認 · 快捷鍵 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 選択 · Enter 決定 · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 선택 · Enter 확인 · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Wählen · Enter Bestätigen · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Elegir · Enter Confirmar · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Choisir · Entrée Valider · 1/y 2/a 3/r/Échap 4/n 5/s", "↑↓ Выбор · Enter Подтвердить · 1/y 2/a 3/r/Esc 4/n 5/s"]),
    ("⠋ Compacting context in the background… (you can keep working; the result will be reported here)", ["⠋ 正在背景壓縮上下文…（可繼續工作，完成後會在此回報結果）", "⠋ バックグラウンドでコンテキストを圧縮中…（作業を続けられます）", "⠋ 백그라운드에서 컨텍스트를 압축하는 중… (계속 작업할 수 있습니다)", "⠋ Kontext wird im Hintergrund komprimiert… (Sie können weiterarbeiten)", "⠋ Compactando el contexto en segundo plano… (puedes seguir trabajando)", "⠋ Compaction du contexte en arrière-plan… (vous pouvez continuer)", "⠋ Сжатие контекста в фоне… (можно продолжать работу)"]),
    // Additional TUI command & fallback strings
    ("Active expert: (default assistant)", ["目前專家：（預設主助手）", "現在のエキスパート：（既定アシスタント）", "현재 전문가: (기본 어시스턴트)", "Aktiver Experte: (Standard-Assistent)", "Experto activo: (asistente predeterminado)", "Expert actif : (assistant par défaut)", "Активный эксперт: (основной ассистент)"]),
    ("Built-in roles:", ["內建角色：", "組込ロール：", "기본 역할:", "Integrierte Rollen:", "Roles integrados:", "Rôles intégrés :", "Встроенные роли:"]),
    ("Custom ExpertPeers:", ["自訂專家：", "カスタムエキスパート：", "사용자 지정 전문가:", "Eigene Experten:", "Expertos personalizados:", "Experts personnalisés :", "Пользовательские эксперты:"]),
    ("Return", ["返回", "戻る", "돌아가기", "Zurück", "Volver", "Retour", "Назад"]),
    ("[retrying response stream]", ["[正在重試回應串流]", "[応答ストリームを再試行中]", "[응답 스트림 재시도 중]", "[Antwort-Stream wird erneut versucht]", "[reintentando flujo de respuesta]", "[nouvelle tentative du flux de réponse]", "[повторная попытка потока ответа]"]),
    ("[reasoning]", ["[思考過程]", "[思考]", "[추론]", "[Denkprozess]", "[razonamiento]", "[réflexion]", "[рассуждения]"]),
    ("Resuming session", ["正在恢復工作階段", "セッションを再開中", "세션 재개 중", "Sitzung wird fortgesetzt", "Reanudando sesión", "Reprise de la session", "Возобновление сессии"]),
    ("Active expert", ["目前專家", "現在のエキスパート", "현재 전문가", "Aktiver Experte", "Experto activo", "Expert actif", "Активный эксперт"]),
    ("goal create error", ["建立目標失敗", "目標作成エラー", "목표 생성 오류", "Ziel-Erstellungsfehler", "Error al crear objetivo", "Erreur de création d'objectif", "Ошибка создания цели"]),
    ("goal status error", ["取得目標狀態失敗", "目標状態エラー", "목표 상태 오류", "Ziel-Statusfehler", "Error de estado de objetivo", "Erreur d'état d'objectif", "Ошибка статуса цели"]),
    ("sources add error", ["新增資料來源失敗", "ソース追加エラー", "소스 추가 오류", "Quellen-Hinzufügefehler", "Error al añadir fuente", "Erreur d'ajout de source", "Ошибка добавления источника"]),
    ("sources index error", ["索引資料來源失敗", "ソース索引エラー", "소스 인덱싱 오류", "Quellen-Indexfehler", "Error al indexar fuente", "Erreur d'indexation", "Ошибка индексации источника"]),
    ("sources search error", ["檢索資料來源失敗", "ソース検索エラー", "소스 검색 오류", "Quellen-Suchfehler", "Error al buscar fuentes", "Erreur de recherche", "Ошибка поиска источников"]),
    ("mcp auth error", ["MCP 授權失敗", "MCP認証エラー", "MCP 인증 오류", "MCP-Auth-Fehler", "Error de autenticación MCP", "Erreur d'authentification MCP", "Ошибка авторизации MCP"]),
    ("failed to open vault", ["開啟金庫失敗", "Vaultを開けません", "Vault 열기 실패", "Vault konnte nicht geöffnet werden", "Error al abrir el almacén", "Impossible d'ouvrir le coffre", "Не удалось открыть хранилище"]),
    ("MCP OAuth failed", ["MCP OAuth 授權失敗", "MCP OAuth認証に失敗", "MCP OAuth 인증 실패", "MCP OAuth fehlgeschlagen", "Error de OAuth MCP", "Échec OAuth MCP", "Ошибка MCP OAuth"]),
    ("here", ["此目錄", "ここ", "현재 폴더", "hier", "aquí", "ici", "здесь"]),
    ("(no messages yet)", ["（尚無訊息）", "（メッセージはまだありません）", "(아직 메시지 없음)", "(noch keine Nachrichten)", "(aún sin mensajes)", "(aucun message)", "(сообщений пока нет)"]),
    ("+ New Session", ["+ 新對話", "+ 新しい会話", "+ 새 대화", "+ Neues Gespräch", "+ Nueva conversación", "+ Nouvelle conversation", "+ Новый диалог"]),
    ("Start a fresh conversation", ["開始全新的對話", "新しい会話を始める", "새 대화를 시작합니다", "Ein neues Gespräch beginnen", "Empezar una conversación nueva", "Commencer une nouvelle conversation", "Начать новый диалог"]),
    ("Start a new isolated conversation in the current workspace.", ["在目前的工作區開始一段全新的獨立對話。", "現在のワークスペースで独立した新しい会話を始めます。", "현재 작업 공간에서 독립된 새 대화를 시작합니다.", "Beginnt ein neues, eigenständiges Gespräch im aktuellen Arbeitsbereich.", "Empieza una conversación nueva e independiente en el espacio de trabajo actual.", "Commence une nouvelle conversation indépendante dans l'espace de travail actuel.", "Начинает новый отдельный диалог в текущей рабочей папке."]),
    ("Sessions (Ctrl+O)", ["對話清單 (Ctrl+O)", "会話一覧 (Ctrl+O)", "대화 목록 (Ctrl+O)", "Gespräche (Ctrl+O)", "Conversaciones (Ctrl+O)", "Conversations (Ctrl+O)", "Диалоги (Ctrl+O)"]),
    ("Turn running: browse & copy IDs now; switch once finished.", ["回覆進行中：可瀏覽和複製 ID，結束後再切換。", "応答中：一覧と ID のコピーはできます。切り替えは完了後にできます。", "응답 중: 목록 보기와 ID 복사는 가능하며, 끝난 뒤 전환할 수 있습니다.", "Antwort läuft: Ansehen und IDs kopieren geht jetzt, Wechseln danach.", "Respuesta en curso: puedes ver y copiar ID; podrás cambiar al terminar.", "Réponse en cours : consultez et copiez les ID, changez une fois terminé.", "Идёт ответ: можно смотреть и копировать ID, переключение — после завершения."]),
    ("Context compaction panicked unexpectedly.", ["壓縮上下文意外中斷。", "コンテキストの圧縮が予期せず中断しました。", "컨텍스트 압축이 예기치 않게 중단되었습니다.", "Das Verdichten des Kontexts ist unerwartet abgebrochen.", "La compactación del contexto se interrumpió de forma inesperada.", "Le compactage du contexte s'est interrompu de façon inattendue.", "Сжатие контекста неожиданно прервалось."]),
    ("Ask another side question, or press Ctrl+P to promote…", ["繼續臨時提問，或按 Ctrl+P 轉為正式對話…", "続けて質問するか、Ctrl+P で会話に変換…", "추가 질문을 입력하거나 Ctrl+P 로 대화로 전환…", "Weitere Zwischenfrage oder Ctrl+P für ein eigenes Gespräch…", "Otra pregunta aparte, o Ctrl+P para convertirla en conversación…", "Autre question en aparté, ou Ctrl+P pour en faire une conversation…", "Ещё вопрос или Ctrl+P, чтобы сделать из него диалог…"]),
    ("Type a side question and press Enter…", ["輸入臨時問題後按 Enter…", "質問を入力して Enter…", "질문을 입력하고 Enter…", "Zwischenfrage eingeben und Enter drücken…", "Escribe una pregunta aparte y pulsa Enter…", "Saisissez une question en aparté puis Entrée…", "Введите вопрос и нажмите Enter…"]),
    ("/btw · Side Question · Not saved to chat", ["/btw · 臨時提問 · 不寫入對話", "/btw · 別件の質問 · 会話には残りません", "/btw · 별도 질문 · 대화에 저장되지 않음", "/btw · Zwischenfrage · Nicht im Gespräch gespeichert", "/btw · Pregunta aparte · No se guarda en el chat", "/btw · Question en aparté · Non enregistrée", "/btw · Отдельный вопрос · Не сохраняется в диалоге"]),
    ("Copied", ["已複製", "コピーしました", "복사됨", "Kopiert", "Copiado", "Copié", "Скопировано"]),
    ("Q: ", ["問：", "質問：", "질문: ", "F: ", "P: ", "Q : ", "В: "]),
    ("Answering with current conversation context…", ["正在根據目前對話回答…", "現在の会話をもとに回答中…", "현재 대화를 바탕으로 답변 중…", "Antwortet anhand des aktuellen Gesprächs…", "Respondiendo con el contexto de esta conversación…", "Réponse à partir de la conversation en cours…", "Отвечаю с учётом текущего диалога…"]),
    ("PgUp/PgDn scroll", ["PgUp/PgDn 捲動", "PgUp/PgDn スクロール", "PgUp/PgDn 스크롤", "PgUp/PgDn blättern", "PgUp/PgDn desplazar", "PgUp/PgDn défiler", "PgUp/PgDn прокрутка"]),
    ("Answering (main chat unaffected) · Esc Cancel", ["正在回答（不影響主對話）· Esc 取消", "回答中（元の会話には影響しません）· Esc 中止", "답변 중 (기존 대화에 영향 없음) · Esc 취소", "Antwortet (Gespräch bleibt unberührt) · Esc Abbrechen", "Respondiendo (no afecta al chat) · Esc Cancelar", "Réponse en cours (sans effet sur la conversation) · Esc Annuler", "Отвечаю (диалог не меняется) · Esc Отмена"]),
    ("Enter Ask another · Ctrl+P Promote to chat · Ctrl+Y Copy · PgUp/PgDn Scroll · Esc Close", ["Enter 繼續提問 · Ctrl+P 轉為對話 · Ctrl+Y 複製 · PgUp/PgDn 捲動 · Esc 關閉", "Enter 続けて質問 · Ctrl+P 会話に変換 · Ctrl+Y コピー · PgUp/PgDn スクロール · Esc 閉じる", "Enter 추가 질문 · Ctrl+P 대화로 전환 · Ctrl+Y 복사 · PgUp/PgDn 스크롤 · Esc 닫기", "Enter Weitere Frage · Ctrl+P Als Gespräch · Ctrl+Y Kopieren · PgUp/PgDn Blättern · Esc Schließen", "Enter Otra pregunta · Ctrl+P Pasar a chat · Ctrl+Y Copiar · PgUp/PgDn Desplazar · Esc Cerrar", "Entrée Autre question · Ctrl+P En conversation · Ctrl+Y Copier · PgUp/PgDn Défiler · Esc Fermer", "Enter Ещё вопрос · Ctrl+P В диалог · Ctrl+Y Копировать · PgUp/PgDn Прокрутка · Esc Закрыть"]),
    ("Enter Retry · Esc Close", ["Enter 重試 · Esc 關閉", "Enter 再試行 · Esc 閉じる", "Enter 다시 시도 · Esc 닫기", "Enter Erneut · Esc Schließen", "Enter Reintentar · Esc Cerrar", "Entrée Réessayer · Esc Fermer", "Enter Повторить · Esc Закрыть"]),
    ("Enter Ask · Esc Close", ["Enter 提問 · Esc 關閉", "Enter 質問 · Esc 閉じる", "Enter 질문 · Esc 닫기", "Enter Fragen · Esc Schließen", "Enter Preguntar · Esc Cerrar", "Entrée Demander · Esc Fermer", "Enter Спросить · Esc Закрыть"]),
    ("Confirm delete session? Press Ctrl+D again to permanently delete, or any other key to cancel.", ["確定刪除此對話？再按一次 Ctrl+D 永久刪除，按其他鍵取消。", "この会話を削除しますか？もう一度 Ctrl+D で完全に削除、他のキーで取り消します。", "이 대화를 삭제할까요? Ctrl+D 를 한 번 더 누르면 영구 삭제되며, 다른 키를 누르면 취소됩니다.", "Gespräch löschen? Ctrl+D erneut löscht es endgültig, jede andere Taste bricht ab.", "¿Eliminar la conversación? Pulsa Ctrl+D otra vez para eliminarla del todo, u otra tecla para cancelar.", "Supprimer la conversation ? Ctrl+D à nouveau pour supprimer définitivement, une autre touche pour annuler.", "Удалить диалог? Ctrl+D ещё раз — удалить навсегда, другая клавиша — отмена."]),
    ("↑↓ Browse · Type to filter · Ctrl+Y Copy ID · Esc Close", ["↑↓ 瀏覽 · 輸入篩選 · Ctrl+Y 複製 ID · Esc 關閉", "↑↓ 閲覧 · 入力で絞り込み · Ctrl+Y ID コピー · Esc 閉じる", "↑↓ 탐색 · 입력하여 필터 · Ctrl+Y ID 복사 · Esc 닫기", "↑↓ Ansehen · Tippen filtert · Ctrl+Y ID kopieren · Esc Schließen", "↑↓ Ver · Escribe para filtrar · Ctrl+Y Copiar ID · Esc Cerrar", "↑↓ Parcourir · Saisir pour filtrer · Ctrl+Y Copier l'ID · Esc Fermer", "↑↓ Просмотр · Ввод — фильтр · Ctrl+Y Копировать ID · Esc Закрыть"]),
    ("↑↓ Select · Type to filter · Enter Switch · Ctrl+Y Copy ID · Ctrl+D Delete · Esc Cancel", ["↑↓ 選擇 · 輸入篩選 · Enter 切換 · Ctrl+Y 複製 ID · Ctrl+D 刪除 · Esc 取消", "↑↓ 選択 · 入力で絞り込み · Enter 切替 · Ctrl+Y ID コピー · Ctrl+D 削除 · Esc 取消", "↑↓ 선택 · 입력하여 필터 · Enter 전환 · Ctrl+Y ID 복사 · Ctrl+D 삭제 · Esc 취소", "↑↓ Wählen · Tippen filtert · Enter Wechseln · Ctrl+Y ID kopieren · Ctrl+D Löschen · Esc Abbrechen", "↑↓ Elegir · Escribe para filtrar · Enter Cambiar · Ctrl+Y Copiar ID · Ctrl+D Eliminar · Esc Cancelar", "↑↓ Choisir · Saisir pour filtrer · Entrée Ouvrir · Ctrl+Y Copier l'ID · Ctrl+D Supprimer · Esc Annuler", "↑↓ Выбор · Ввод — фильтр · Enter Открыть · Ctrl+Y Копировать ID · Ctrl+D Удалить · Esc Отмена"]),
    ("Promoted /btw side question to formal conversation", ["已將臨時提問轉為正式對話", "質問を通常の会話に変換しました", "별도 질문을 대화로 전환했습니다", "Zwischenfrage ist jetzt ein eigenes Gespräch", "La pregunta aparte es ahora una conversación", "La question en aparté est devenue une conversation", "Вопрос стал отдельным диалогом"]),
    ("Created formal conversation", ["已建立正式對話", "会話を作成しました", "대화를 만들었습니다", "Gespräch erstellt", "Conversación creada", "Conversation créée", "Диалог создан"]),
    ("(current turn is still running; press Ctrl+O once finished)", ["（目前回覆仍在進行，結束後按 Ctrl+O 切換）", "（応答中です。完了後に Ctrl+O で切り替えられます）", "(응답이 진행 중입니다. 끝나면 Ctrl+O 를 누르세요)", "(Die Antwort läuft noch; danach Ctrl+O drücken)", "(la respuesta sigue en curso; pulsa Ctrl+O al terminar)", "(réponse en cours ; appuyez sur Ctrl+O une fois terminé)", "(ответ ещё идёт; затем нажмите Ctrl+O)"]),
    ("Copied session ID", ["已複製對話 ID", "会話 ID をコピーしました", "대화 ID 를 복사했습니다", "Gesprächs-ID kopiert", "ID de la conversación copiado", "ID de la conversation copié", "ID диалога скопирован"]),
    ("Cannot delete a session while a turn is running.", ["回覆進行中，無法刪除對話。", "応答中は会話を削除できません。", "응답 중에는 대화를 삭제할 수 없습니다.", "Während einer Antwort lässt sich kein Gespräch löschen.", "No se puede eliminar una conversación mientras hay una respuesta en curso.", "Impossible de supprimer une conversation pendant une réponse.", "Нельзя удалить диалог, пока идёт ответ."]),
    ("Deleted session", ["已刪除對話", "会話を削除しました", "대화를 삭제했습니다", "Gespräch gelöscht", "Conversación eliminada", "Conversation supprimée", "Диалог удалён"]),
    ("Cannot switch sessions while a turn is running. Press Esc to stop the turn first.", ["回覆進行中，無法切換對話。請等待結束或先按 Esc 停止。", "応答中は会話を切り替えられません。先に Esc で停止してください。", "응답 중에는 대화를 전환할 수 없습니다. 먼저 Esc 로 중지하세요.", "Während einer Antwort ist kein Wechsel möglich. Erst mit Esc stoppen.", "No se puede cambiar de conversación mientras hay una respuesta en curso. Pulsa Esc para detenerla.", "Impossible de changer de conversation pendant une réponse. Appuyez d'abord sur Esc.", "Нельзя сменить диалог, пока идёт ответ. Сначала нажмите Esc."]),
    ("just now", ["剛剛", "たった今", "방금", "gerade eben", "ahora mismo", "à l'instant", "только что"]),
    ("yesterday", ["昨天", "昨日", "어제", "gestern", "ayer", "hier", "вчера"]),
    ("Running", ["執行中", "実行中", "실행 중", "läuft", "en curso", "en cours", "выполняется"]),
    ("Ask about this chat without interrupting the task or polluting history. After Nola answers, press Ctrl+P to promote into a formal conversation.", ["不打斷目前工作，也不寫入對話，隨時提問。Nola 回答後，按 Ctrl+P 可轉為正式對話。", "作業を止めず、会話にも残さずに質問できます。回答後に Ctrl+P を押すと会話に変換できます。", "작업을 멈추거나 대화에 남기지 않고 질문하세요. 답변 후 Ctrl+P 로 대화로 전환할 수 있습니다.", "Frag etwas zum Gespräch, ohne die Arbeit zu unterbrechen oder den Verlauf zu füllen. Danach macht Ctrl+P daraus ein eigenes Gespräch.", "Pregunta sobre este chat sin interrumpir la tarea ni llenar el historial. Tras la respuesta, Ctrl+P lo convierte en una conversación.", "Posez une question sans interrompre la tâche ni charger l'historique. Après la réponse, Ctrl+P en fait une conversation.", "Задайте вопрос, не прерывая работу и не засоряя историю. После ответа Ctrl+P превратит его в диалог."]),
];

fn lookup_catalog(en: &str, locale: TuiLocale) -> Option<&'static str> {
    let idx = (locale as usize).checked_sub(2)?;
    CATALOG.iter().find(|(k, _)| *k == en).map(|(_, row)| row[idx])
}

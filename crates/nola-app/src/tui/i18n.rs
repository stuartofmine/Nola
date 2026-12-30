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
    PtBr = 9,
    Ar = 10,
    It = 11,
    Hi = 12,
    Id = 13,
}

const LOCALE_CODES: [&str; 14] = [
    "en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru",
    "pt-BR", "ar", "it", "hi", "id",
];
const LOCALE_NAMES: [&str; 14] = [
    "English", "简体中文", "繁體中文", "日本語", "한국어", "Deutsch", "Español", "Français", "Русский",
    "Português (Brasil)", "العربية", "Italiano", "हिन्दी", "Bahasa Indonesia",
];

impl TuiLocale {
    pub(super) const ALL: [TuiLocale; 14] = [
        Self::En, Self::ZhHans, Self::ZhHant, Self::Ja, Self::Ko,
        Self::De, Self::Es, Self::Fr, Self::Ru,
        Self::PtBr, Self::Ar, Self::It, Self::Hi, Self::Id,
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
            "pt" | "pt-br" | "pt-pt" | "portuguese" => Some(Self::PtBr),
            "ar" | "ar-sa" | "ar-eg" | "ar-ae" | "arabic" => Some(Self::Ar),
            "it" | "it-it" | "it-ch" | "italian" => Some(Self::It),
            "hi" | "hi-in" | "hindi" => Some(Self::Hi),
            "id" | "id-id" | "in" | "in-id" | "indonesian" => Some(Self::Id),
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
            s if s.starts_with("pt-") => Some(Self::PtBr),
            s if s.starts_with("ar-") => Some(Self::Ar),
            s if s.starts_with("it-") => Some(Self::It),
            s if s.starts_with("hi-") => Some(Self::Hi),
            s if s.starts_with("id-") || s.starts_with("in-") => Some(Self::Id),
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

    pub(crate) fn pick<'a>(self, rows: [&'a str; 14]) -> &'a str {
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
            "Модель ещё не настроена. Начните работу за 30 секунд:\n  • Интерактивный мастер:    nola config (или nola config edit)\n  • Импорт локальных ключей: nola model import\n  • Настройка в браузере:    nola web", "Nenhum modelo configurado ainda. Comece em 30 segundos:\n  • Configuração interativa CLI: nola config (ou: nola config edit)\n  • Importar chaves locais:      nola model import\n  • Configuração no navegador:   nola web", "لم يتم إعداد أي نموذج بعد. ابدأ خلال 30 ثانية:\n  • الإعداد التفاعلي عبر CLI:  nola config (أو: nola config edit)\n  • استيراد المفاتيح المحلية:  nola model import\n  • الإعداد عبر المتصفح:       nola web", "Nessun modello configurato. Inizia in 30 secondi:\n  • Configurazione CLI guidata: nola config (o: nola config edit)\n  • Importa chiavi locali:      nola model import\n  • Configurazione da browser:  nola web", "अभी तक कोई मॉडल कॉन्फ़िगर नहीं है। 30 सेकंड में शुरू करें:\n  • इंटरैक्टिव CLI सेटअप:     nola config (या: nola config edit)\n  • लोकल कुंजियाँ ऑटो-इम्पोर्ट: nola model import\n  • ब्राउज़र में विज़ुअल सेटअप: nola web", "Belum ada model yang dikonfigurasi. Mulai dalam 30 detik:\n  • Pengaturan CLI interaktif: nola config (atau: nola config edit)\n  • Impor kunci lokal otomatis: nola model import\n  • Pengaturan visual browser: nola web",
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
            "Выбранная модель или подключение недоступны. Выберите другую модель.", "O modelo ou a conexão selecionada está indisponível. Escolha outro modelo.", "النموذج أو الاتصال المحدد غير متاح. اختر نموذجًا آخر.", "Il modello o la connessione selezionata non è disponibile. Scegli un altro modello.", "चयनित मॉडल या कनेक्शन उपलब्ध नहीं है। दूसरा मॉडल चुनें।", "Model atau koneksi yang dipilih tidak tersedia. Pilih model lain.",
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
                "Очередь приостановлена ({n}). /now отправит только первое сообщение.", "Fila pausada ({n}). /now envia apenas a primeira mensagem.", "قائمة الانتظار متوقفة مؤقتًا ({n}). يرسل /now الرسالة الأولى فقط.", "Coda in pausa ({n}). /now invia solo il primo messaggio.", "कतार रुकी है ({n})। /now केवल पहला संदेश भेजता है।", "Antrean dijeda ({n}). /now hanya mengirim pesan pertama.",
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
                "В очереди ({n}). /now прервёт ответ и отправит первое сообщение.", "Na fila ({n}). /now interrompe a resposta e envia a primeira mensagem.", "في الانتظار ({n}). يقطع /now الرد ويرسل الرسالة الأولى.", "In coda ({n}). /now interrompe la risposta e invia il primo messaggio.", "कतार में ({n})। /now उत्तर रोककर पहला संदेश भेजता है।", "Dalam antrean ({n}). /now menghentikan balasan dan mengirim pesan pertama.",
            ]
        };
        self.fmt(rows, &[("{n}", &count.to_string())])
    }

    pub(super) fn interrupt_and_send(self) -> &'static str {
        self.pick([
            "Interrupting the reply to send this message…", "正在中断回复并发送这条消息…", "正在中斷回覆並傳送這則訊息…",
            "応答を中断してこのメッセージを送信します…", "답변을 중단하고 이 메시지를 보내는 중…",
            "Die Antwort wird unterbrochen, um diese Nachricht zu senden…", "Interrumpiendo la respuesta para enviar este mensaje…",
            "Interruption de la réponse pour envoyer ce message…", "Прерываю ответ для отправки сообщения…", "Interrompendo a resposta para enviar esta mensagem…", "جارٍ مقاطعة الرد لإرسال هذه الرسالة…", "Interruzione della risposta per inviare questo messaggio…", "यह संदेश भेजने के लिए उत्तर रोका जा रहा है…", "Menghentikan balasan untuk mengirim pesan ini…",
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
                "Верните чат с другого устройства, чтобы продолжить здесь.", "Devolva este chat no outro dispositivo para continuar aqui.", "أعد هذه المحادثة من الجهاز الآخر للمتابعة هنا.", "Restituisci questa chat dall'altro dispositivo per continuare qui.", "यहाँ जारी रखने के लिए दूसरे डिवाइस से यह चैट वापस सौंपें।", "Kembalikan obrolan ini dari perangkat lain untuk melanjutkan di sini.",
            ],
            "conversation_busy" | "revision_conflict" => [
                "The chat is changing. Wait for the current task to finish and try again.",
                "会话正在更新，请等当前任务结束后重试。", "對話正在更新，請等目前的工作結束後再試。",
                "会話を更新中です。タスクの完了後にもう一度お試しください。", "대화가 업데이트 중입니다. 현재 작업이 끝난 후 다시 시도하세요.",
                "Der Chat wird aktualisiert. Versuche es nach der aktuellen Aufgabe erneut.",
                "El chat se está actualizando. Vuelve a intentarlo al terminar la tarea.",
                "La discussion est en cours de mise à jour. Réessayez une fois la tâche terminée.",
                "Чат обновляется. Повторите попытку после завершения задачи.", "O chat está mudando. Aguarde a tarefa atual terminar e tente novamente.", "المحادثة قيد التحديث. انتظر انتهاء المهمة الحالية وحاول مرة أخرى.", "La chat è in aggiornamento. Attendi la fine dell'attività corrente e riprova.", "चैट अपडेट हो रही है। वर्तमान कार्य समाप्त होने की प्रतीक्षा करें और फिर प्रयास करें।", "Obrolan sedang berubah. Tunggu tugas saat ini selesai lalu coba lagi.",
            ],
            _ => [
                "Couldn’t read the chat. Reopen it and try again.",
                "无法读取会话，请重新打开后重试。", "無法讀取對話，請重新開啟後再試。",
                "会話を読み込めません。開き直してお試しください。", "대화를 읽을 수 없습니다. 다시 열고 시도하세요.",
                "Der Chat konnte nicht geladen werden. Öffne ihn erneut.",
                "No se pudo leer el chat. Ábrelo de nuevo e inténtalo otra vez.",
                "Impossible de lire la discussion. Rouvrez-la et réessayez.",
                "Не удалось прочитать чат. Откройте его заново и повторите попытку.", "Não foi possível ler o chat. Reabra-o e tente novamente.", "تعذّرت قراءة المحادثة. أعد فتحها وحاول مرة أخرى.", "Impossibile leggere la chat. Riaprila e riprova.", "चैट पढ़ी नहीं जा सकी। इसे फिर से खोलें और प्रयास करें।", "Tidak dapat membaca obrolan. Buka kembali dan coba lagi.",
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
                "Очередь пуста. Для отправки нового сообщения введите /now <текст>.", "Nenhuma mensagem na fila. Use /now <texto> para enviar uma nova mensagem.", "لا توجد رسائل في قائمة الانتظار. استخدم /now <text> لإرسال رسالة جديدة.", "Nessun messaggio in coda. Usa /now <testo> per inviare un nuovo messaggio.", "कतार में कोई संदेश नहीं है। नया संदेश भेजने के लिए /now <text> उपयोग करें।", "Tidak ada pesan dalam antrean. Gunakan /now <teks> untuk mengirim pesan baru.",
            ],
            "queue_full" => [
                "Queue full. Your draft is still in the editor.", "队列已满，草稿已留在输入框。", "佇列已滿，草稿已留在輸入欄。",
                "待ち行列がいっぱいです。下書きは入力欄に残っています。", "대기열이 가득 찼습니다. 초안은 입력란에 남아 있습니다.",
                "Die Warteschlange ist voll. Dein Entwurf bleibt im Eingabefeld.", "La cola está llena. El borrador sigue en el editor.",
                "File pleine. Votre brouillon reste dans le champ de saisie.", "Очередь заполнена. Черновик остался в поле ввода.", "Fila cheia. Seu rascunho ainda está no editor.", "قائمة الانتظار ممتلئة. ما زالت مسودتك في المحرر.", "Coda piena. La tua bozza è ancora nell'editor.", "कतार भरी है। आपका ड्राफ्ट अभी भी एडिटर में है।", "Antrean penuh. Draf Anda masih ada di editor.",
            ],
            _ => [
                "The turn or queue changed. Nothing was sent. Check the queue and try again.",
                "当前回复或队列已变化，消息未发送。请检查队列后重试。", "目前回覆或佇列已變更，訊息未傳送。請檢查佇列後再試。",
                "応答または送信待ちの内容が変わりました。未送信です。キューを確認して再試行してください。",
                "답변이나 대기열이 변경되어 보내지 않았습니다. 대기열을 확인하고 다시 시도하세요.",
                "Antwort oder Warteschlange geändert. Nichts gesendet. Prüfe die Warteschlange und versuche es erneut.",
                "Cambió la respuesta o la cola. No se envió nada. Revisa la cola e inténtalo de nuevo.",
                "La réponse ou la file a changé. Rien n’a été envoyé. Vérifiez la file et réessayez.",
                "Ответ или очередь изменились. Сообщение не отправлено. Проверьте очередь и повторите попытку.", "O turno ou a fila mudou. Nada foi enviado. Verifique a fila e tente novamente.", "تغيّر الدور أو قائمة الانتظار. لم يُرسل شيء. تحقّق من القائمة وحاول مرة أخرى.", "Il turno o la coda è cambiata. Nulla è stato inviato. Controlla la coda e riprova.", "टर्न या कतार बदल गई। कुछ भी नहीं भेजा गया। कतार जांचें और फिर प्रयास करें।", "Giliran atau antrean berubah. Tidak ada yang dikirim. Periksa antrean dan coba lagi.",
            ],
        })
    }

    pub(crate) fn fmt(self, templates: [&str; 14], args: &[(&str, &str)]) -> String {
        let mut out = templates[self as usize].to_string();
        for (k, v) in args {
            out = out.replace(k, v);
        }
        out
    }

    pub(super) fn effort_label(self, effort: Option<&str>) -> &'static str {
        const AUTO: [&str; 14] = ["auto", "自动", "自動", "自動", "자동", "auto", "auto", "auto", "авто", "auto", "تلقائي", "auto", "स्वतः", "otomatis"];
        const NONE: [&str; 14] = ["none", "关", "關", "オフ", "끔", "aus", "no", "non", "выкл", "nenhum", "لا شيء", "nessuno", "कोई नहीं", "tidak ada"];
        const LOW: [&str; 14] = ["low", "低", "低", "低", "낮음", "niedrig", "bajo", "bas", "низк", "baixo", "منخفض", "basso", "कम", "rendah"];
        const MED: [&str; 14] = ["medium", "中", "中", "中", "보통", "mittel", "medio", "moyen", "сред", "médio", "متوسط", "medio", "मध्यम", "sedang"];
        const HIGH: [&str; 14] = ["high", "高", "高", "高", "높음", "hoch", "alto", "haut", "выс", "alto", "مرتفع", "alto", "उच्च", "tinggi"];
        const MINIMAL: [&str; 14] = ["minimal", "极低", "極低", "最小", "최소", "minimal", "mínimo", "minimal", "мин", "mínimo", "أدنى", "minimo", "न्यूनतम", "minimal"];
        const XHIGH: [&str; 14] = ["extra high", "极高", "極高", "非常に高", "매우 높음", "sehr hoch", "muy alto", "très haut", "оч. выс", "muito alto", "مرتفع جدًا", "molto alto", "अत्यधिक उच्च", "sangat tinggi"];
        const MAX: [&str; 14] = ["maximum", "最高", "最高", "最大", "최대", "maximal", "máximo", "maximum", "макс", "máximo", "أقصى", "massimo", "अधिकतम", "maksimum"];
        const ULTRA: [&str; 14] = ["ultra", "超高", "超高", "ウルトラ", "울트라", "ultra", "ultra", "ultra", "ультра", "ultra", "فائق", "ultra", "अल्ट्रा", "ultra"];
        const CUSTOM: [&str; 14] = ["custom", "自定义", "自訂", "カスタム", "사용자 지정", "benutzerdef.", "pers.", "perso", "свой", "personalizado", "مخصص", "personalizzato", "कस्टम", "kustom"];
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

    /// Permission words are the same on every client.
    pub(super) fn permission_word(self, key: &str) -> &'static str {
        static CATALOG: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../../../../shared/localization/permissions.json"))
                .expect("valid shared permission words")
        });
        CATALOG[self.code()][format!("securityPolicy.{key}")].as_str().unwrap_or_default()
    }

    pub(super) fn permission_label(self, profile: PermissionProfile) -> &'static str {
        self.permission_word(&format!("mode.{}", profile.as_canonical_str()))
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
            " · 전문가 {0}명", " · {0} Experten", " · {0} expertos", " · {0} experts", " · {0} эксперт(ов)", " · {0} especialistas", " · {0} خبراء", " · {0} esperti", " · {0} विशेषज्ञ", " · {0} pakar",
        ], &[("{0}", &c)])
    }

    pub(super) fn format_tools_count(self, count: usize) -> String {
        let c = count.to_string();
        if count == 1 {
            return self.pick(["1 tool", "1 个工具", "1 個工具", "1 個のツール", "도구 1개", "1 Werkzeug", "1 herramienta", "1 outil", "1 инстр.", "1 ferramenta", "أداة واحدة", "1 strumento", "1 टूल", "1 alat"]).into();
        }
        self.fmt([
            "{0} tools", "{0} 个工具", "{0} 個工具", "{0} 個のツール",
            "도구 {0}개", "{0} Werkzeuge", "{0} herramientas", "{0} outils", "{0} инстр.", "{0} ferramentas", "{0} أدوات", "{0} strumenti", "{0} टूल", "{0} alat",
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

    pub(super) fn tool_result_unavailable(self) -> &'static str {
        self.pick([
            "Result unavailable", "结果不可用", "結果無法取得", "結果を取得できません", "결과를 확인할 수 없음",
            "Ergebnis nicht verfügbar", "Resultado no disponible", "Résultat indisponible", "Результат недоступен", "Resultado indisponível", "النتيجة غير متوفرة", "Risultato non disponibile", "परिणाम उपलब्ध नहीं", "Hasil tidak tersedia",
        ])
    }

    pub(super) fn completed_tool_calls(self, count: usize) -> String {
        format!("{count} {}", self.pick([
            "tool calls completed", "次工具调用已完成", "次工具呼叫已完成",
            "件のツール呼び出しが完了", "건의 도구 호출 완료", "Werkzeugaufrufe abgeschlossen",
            "llamadas a herramientas completadas", "appels d’outils terminés", "вызовов инструментов завершено", "chamadas de ferramenta concluídas", "استدعاءات أدوات مكتملة", "chiamate strumento completate", "टूल कॉल पूर्ण", "panggilan alat selesai",
        ]))
    }

    pub(super) fn exit_hint(self) -> &'static str {
        self.pick([
            "Press Ctrl+C again to exit", "再按一次 Ctrl+C 退出", "再按一次 Ctrl+C 離開", "もう一度 Ctrl+C で終了", "Ctrl+C를 다시 누르면 종료",
            "Strg+C erneut drücken zum Beenden", "Pulsa Ctrl+C otra vez para salir", "Appuyez encore sur Ctrl+C pour quitter", "Нажмите Ctrl+C ещё раз для выхода", "Pressione Ctrl+C novamente para sair", "اضغط Ctrl+C مرة أخرى للخروج", "Premi di nuovo Ctrl+C per uscire", "बाहर निकलने के लिए फिर से Ctrl+C दबाएँ", "Tekan Ctrl+C lagi untuk keluar",
        ])
    }

    pub(super) fn format_scrollback_pill(self, lines: usize) -> String {
        let n = lines.to_string();
        self.fmt([
            " ↑ {0} lines above · PgDn/End to follow ", " ↑ 向上 {0} 行 · PgDn/End 回到底部 ",
            " ↑ 向上 {0} 行 · PgDn/End 回到底部 ", " ↑ {0} 行上 · PgDn/End で最新へ ",
            " ↑ 위로 {0}줄 · PgDn/End로 맨 아래로 ", " ↑ {0} Zeilen oben · Bild↓/Ende zum Folgen ",
            " ↑ {0} líneas arriba · AvPág/Fin para seguir ", " ↑ {0} lignes au-dessus · PgSuiv/Fin pour suivre ",
            " ↑ {0} строк выше · PgDn/End вниз ", " ↑ {0} linhas acima · PgDn/End para acompanhar ", " ↑ {0} سطرًا لأعلى · PgDn/End للمتابعة ", " ↑ {0} righe sopra · PgDn/End per seguire ", " ↑ {0} पंक्तियाँ ऊपर · नीचे जाने के लिए PgDn/End ", " ↑ {0} baris di atas · PgDn/End untuk mengikuti ",
        ], &[("{0}", &n)])
    }

    pub(super) fn format_welcome_shortcuts(self, wide: bool) -> Vec<String> {
        const SHORTCUTS: [(&str, [&str; 14]); 8] = [
            ("/model", ["switch model", "切换模型", "切換模型", "モデル切替", "모델 전환", "Modell wechseln", "cambiar modelo", "changer de modèle", "сменить модель", "trocar modelo", "تبديل النموذج", "cambia modello", "मॉडल बदलें", "ganti model"]),
            ("/experts", ["choose expert", "选择专家角色", "選擇專家角色", "エキスパート選択", "전문가 선택", "Experten wählen", "elegir experto", "choisir un expert", "выбрать эксперта", "escolher especialista", "اختيار خبير", "scegli esperto", "विशेषज्ञ चुनें", "pilih pakar"]),
            ("/delegate", ["spawn subagent", "委派子智能体", "委派子智慧體", "サブエージェント起動", "서브에이전트 위임", "Subagent starten", "delegar subagente", "déléguer un sous-agent", "запустить субагента", "iniciar subagente", "تشغيل وكيل فرعي", "avvia subagente", "सब-एजेंट चलाएँ", "jalankan subagen"]),
            ("Ctrl+B", ["toggle agents panel", "开关委派侧边栏", "開關委派側邊欄", "委任サイドバー切替", "위임 사이드바 전환", "Seitenleiste ein/aus", "panel de agentes", "panneau d'agents", "панель агентов", "alternar painel de agentes", "تبديل لوحة الوكلاء", "pannello agenti", "एजेंट पैनल टॉगल करें", "panel agen"]),
            ("Ctrl+R", ["search history", "搜索历史消息", "搜尋歷史訊息", "履歴を検索", "이전 메시지 검색", "Verlauf durchsuchen", "buscar en el historial", "chercher dans l’historique", "поиск по истории", "buscar histórico", "بحث في السجل", "cerca cronologia", "इतिहास खोजें", "cari riwayat"]),
            ("!cmd", ["run a command", "直接运行命令", "直接執行命令", "コマンドを実行", "명령 실행", "Befehl ausführen", "ejecutar un comando", "lancer une commande", "выполнить команду", "executar comando", "تشغيل أمر", "esegui comando", "कमांड चलाएँ", "jalankan perintah"]),
            ("/lang", ["switch language", "切换界面语言", "切換介面語言", "言語を切替", "언어 전환", "Sprache wechseln", "cambiar idioma", "changer de langue", "сменить язык", "trocar idioma", "تبديل اللغة", "cambia lingua", "भाषा बदलें", "ganti bahasa"]),
            ("/help", ["all commands", "全部命令", "全部命令", "全コマンド", "전체 명령어", "alle Befehle", "todos los comandos", "toutes les commandes", "все команды", "todos os comandos", "جميع الأوامر", "tutti i comandi", "सभी कमांड", "semua perintah"]),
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
        self.pick(["default", "默认", "預設", "既定", "기본값", "Standard", "predeterminado", "par défaut", "по умолчанию", "padrão", "افتراضي", "predefinito", "डिफ़ॉल्ट", "default"])
    }

    pub(super) fn format_switched_model(self, conn: &str, model: &str, effort: Option<&str>, running: bool) -> String {
        let eff = self.effort_label(effort);
        let tpl = if running {
            [
                "Next message will use {0}:{1} (reasoning: {2})", "下一条消息将使用 {0}:{1}（思考强度：{2}）",
                "下一則訊息將使用 {0}:{1}（思考強度：{2}）", "次のメッセージでは {0}:{1} を使用します（思考強度：{2}）",
                "다음 메시지부터 {0}:{1} 모델을 사용합니다 (추론 강도: {2})", "Nächste Nachricht mit {0}:{1} (Denktiefe: {2})",
                "El próximo mensaje usará {0}:{1} (razonamiento: {2})", "Le prochain message utilisera {0}:{1} (réflexion : {2})",
                "Следующее сообщение будет использовать {0}:{1} (глубина рассуждения: {2})", "A próxima mensagem usará {0}:{1} (raciocínio: {2})", "ستستخدم الرسالة التالية {0}:{1} (الاستدلال: {2})", "Il prossimo messaggio userà {0}:{1} (ragionamento: {2})", "अगला संदेश {0}:{1} उपयोग करेगा (तर्क: {2})", "Pesan berikutnya akan menggunakan {0}:{1} (penalaran: {2})",
            ]
        } else {
            [
                "Switched active model to {0}:{1} (think:{2})", "已切换当前模型为 {0}:{1}（思考:{2}）",
                "已切換目前模型為 {0}:{1}（思考:{2}）", "アクティブモデルを {0}:{1} に切り替えました（思考:{2}）",
                "활성 모델을 {0}:{1}(으)로 전환했습니다 (사고:{2})", "Aktives Modell auf {0}:{1} umgestellt (Denken:{2})",
                "Modelo activo cambiado a {0}:{1} (razonamiento:{2})", "Modèle actif changé vers {0}:{1} (réflexion:{2})",
                "Активная модель переключена на {0}:{1} (мышление:{2})", "Modelo ativo alterado para {0}:{1} (raciocínio:{2})", "تم تبديل النموذج النشط إلى {0}:{1} (التفكير:{2})", "Modello attivo cambiato in {0}:{1} (pensiero:{2})", "सक्रिय मॉडल {0}:{1} पर बदला गया (सोच:{2})", "Model aktif dialihkan ke {0}:{1} (berpikir:{2})",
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
                "Глубина рассуждения для следующего сообщения: {0}", "Esforço de raciocínio para a próxima mensagem: {0}", "جهد الاستدلال للرسالة التالية: {0}", "Intensità di ragionamento per il prossimo messaggio: {0}", "अगले संदेश के लिए तर्क प्रयास: {0}", "Tingkat penalaran untuk pesan berikutnya: {0}",
            ]
        } else {
            [
                "Switched reasoning effort to '{0}'", "已切换思考强度为「{0}」",
                "已切換思考強度為「{0}」", "思考強度を「{0}」に切り替えました",
                "사고 강도를 '{0}'(으)로 전환했습니다", "Denktiefe auf „{0}“ umgestellt",
                "Intensidad de razonamiento cambiada a «{0}»", "Intensité de réflexion réglée sur « {0} »",
                "Глубина мышления изменена на «{0}»", "Esforço de raciocínio alterado para '{0}'", "تم تغيير جهد الاستدلال إلى '{0}'", "Intensità di ragionamento impostata su '{0}'", "तर्क प्रयास '{0}' पर बदला गया", "Tingkat penalaran diubah ke '{0}'",
            ]
        };
        self.fmt(tpl, &[("{0}", eff)])
    }

    pub(super) fn format_switched_permission(self, profile: PermissionProfile) -> String {
        let lbl = self.permission_label(profile);
        self.fmt([
            "Permission mode is now '{0}'", "已切换权限模式为「{0}」",
            "已切換權限模式為「{0}」", "権限モードを「{0}」に切り替えました",
            "권한 모드를 '{0}'(으)로 전환했습니다", "Berechtigungsmodus auf „{0}“ umgestellt",
            "Modo de permisos cambiado a «{0}»", "Mode de permissions changé sur « {0} »",
            "Режим разрешений переключён на «{0}»", "O modo de permissão agora é '{0}'", "وضع الأذونات الآن هو '{0}'", "La modalità permessi ora è '{0}'", "अनुमति मोड अब '{0}' है", "Mode izin sekarang '{0}'",
        ], &[("{0}", lbl)])
    }

    pub(super) fn format_switched_lang(self, target: TuiLocale, reset_system: bool) -> String {
        let tpl = if reset_system {
            [
                "Language reset to system default: {0} ({1})", "已恢复跟随系统语言：{0} ({1})",
                "已恢復跟隨系統語言：{0} ({1})", "システム言語にリセットしました：{0} ({1})",
                "시스템 기본 언어로 재설정했습니다: {0} ({1})", "Sprache auf Systemstandard zurückgesetzt: {0} ({1})",
                "Idioma restablecido al del sistema: {0} ({1})", "Langue réinitialisée sur le système : {0} ({1})",
                "Язык сброшен на системный: {0} ({1})", "Idioma redefinido para o padrão do sistema: {0} ({1})", "تمت إعادة تعيين اللغة إلى الافتراضي للنظام: {0} ({1})", "Lingua ripristinata al valore di sistema: {0} ({1})", "भाषा सिस्टम डिफ़ॉल्ट पर रीसेट हुई: {0} ({1})", "Bahasa diatur ulang ke default sistem: {0} ({1})",
            ]
        } else {
            [
                "Switched UI language to {0} ({1})", "已切换界面语言为 {0} ({1})",
                "已切換介面語言為 {0} ({1})", "UI言語を {0} ({1}) に切り替えました",
                "UI 언어를 {0} ({1})(으)로 전환했습니다", "Sprache auf {0} ({1}) umgestellt",
                "Idioma cambiado a {0} ({1})", "Langue de l'interface changée vers {0} ({1})",
                "Язык интерфейса переключён на {0} ({1})", "Idioma da interface alterado para {0} ({1})", "تم تغيير لغة الواجهة إلى {0} ({1})", "Lingua interfaccia cambiata in {0} ({1})", "UI भाषा {0} ({1}) पर बदली गई", "Bahasa UI diubah ke {0} ({1})",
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
            "Пауза перед `{0}` ({1}) — возврат к вводу.", "Pausado antes de `{0}` ({1}) — retornado à entrada.", "توقف مؤقت قبل `{0}` ({1}) — العودة للإدخال.", "In pausa prima di `{0}` ({1}) — ritorno all'input.", "`{0}` ({1}) से पहले रुका — इनपुट पर वापस आया।", "Dijeda sebelum `{0}` ({1}) — kembali ke input.",
        ], &[("{0}", tool), ("{1}", target)])
    }

    pub(super) fn format_denied_tool(self, tool: &str, target: &str) -> String {
        self.fmt([
            "Denied `{0}` ({1}).", "已拒绝 `{0}` ({1})。",
            "已拒絕 `{0}` ({1})。", "`{0}` ({1}) を拒否しました。",
            "`{0}` ({1}) 실행을 거부했습니다.", "`{0}` ({1}) abgelehnt.",
            "Se denegó `{0}` ({1}).", "`{0}` ({1}) refusé.",
            "Отклонено: `{0}` ({1}).", "`{0}` ({1}) negado.", "تم رفض `{0}` ({1}).", "`{0}` ({1}) negato.", "`{0}` ({1}) अस्वीकृत।", "`{0}` ({1}) ditolak.",
        ], &[("{0}", tool), ("{1}", target)])
    }

    pub(super) fn format_compacted_context(self, before: usize, after: usize) -> String {
        let (b, a) = (before.to_string(), after.to_string());
        self.fmt([
            "Compacted context: {0} -> {1} tokens", "已压缩上下文：{0} -> {1} tokens",
            "已壓縮上下文：{0} -> {1} tokens", "コンテキストを圧縮しました：{0} -> {1} tokens",
            "컨텍스트 압축 완료: {0} -> {1} tokens", "Kontext komprimiert: {0} -> {1} Tokens",
            "Contexto compactado: {0} -> {1} tokens", "Contexte compacté : {0} -> {1} tokens",
            "Контекст сжат: {0} -> {1} токенов", "Contexto compactado: {0} -> {1} tokens", "تم ضغط السياق: {0} -> {1} رمز", "Contesto compattato: {0} -> {1} token", "संदर्भ संपीड़ित: {0} -> {1} टोकन", "Konteks dipadatkan: {0} -> {1} token",
        ], &[("{0}", &b), ("{1}", &a)])
    }

    pub(super) fn format_compacted_session(self, before: u64, after: u64, summary: &str) -> String {
        let (b, a) = (before.to_string(), after.to_string());
        self.fmt([
            "Compacted session ({0} -> {1} messages): {2}", "已压缩会话（{0} -> {1} 条消息）：{2}",
            "已壓縮工作階段（{0} -> {1} 則訊息）：{2}", "セッションを圧縮しました（{0} -> {1} 件）：{2}",
            "세션 압축 완료 ({0} -> {1}개 메시지): {2}", "Sitzung komprimiert ({0} -> {1} Nachrichten): {2}",
            "Sesión compactada ({0} -> {1} mensajes): {2}", "Session compactée ({0} -> {1} messages) : {2}",
            "Сессия сжата ({0} -> {1} сообщений): {2}", "Sessão compactada ({0} -> {1} mensagens): {2}", "تم ضغط الجلسة ({0} -> {1} رسالة): {2}", "Sessione compattata ({0} -> {1} messaggi): {2}", "सत्र संपीड़ित ({0} -> {1} संदेश): {2}", "Sesi dipadatkan ({0} -> {1} pesan): {2}",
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
            "Неизвестная команда '{0}'. Введите /help для списка (используйте // для символа '/').", "Comando desconhecido '{0}'. Digite /help para ver os comandos (use // para enviar uma '/' literal).", "أمر غير معروف '{0}'. اكتب /help لعرض الأوامر المتاحة (استخدم // لإرسال '/' حرفية).", "Comando sconosciuto '{0}'. Digita /help per i comandi disponibili (usa // per una '/' letterale).", "अज्ञात स्लैश कमांड '{0}'। उपलब्ध कमांड के लिए /help टाइप करें (शाब्दिक '/' के लिए // उपयोग करें)।", "Perintah garis miring tidak dikenal '{0}'. Ketik /help untuk perintah yang tersedia (gunakan // untuk '/' literal).",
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
            "Сессия '{0}' не найдена. Список: /resume.", "Sessão '{0}' não encontrada. Execute /resume para listá-las.", "لم يتم العثور على الجلسة '{0}'. شغّل /resume لسردها.", "Sessione '{0}' non trovata. Esegui /resume per elencarle.", "सत्र '{0}' नहीं मिला। उन्हें सूचीबद्ध करने के लिए /resume चलाएँ।", "Sesi '{0}' tidak ditemukan. Jalankan /resume untuk melihat daftarnya.",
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
            "Префикс '{0}' подходит к {1} сессиям; введите больше символов.", "O prefixo de sessão '{0}' corresponde a {1} sessões; digite mais caracteres.", "تطابق بادئة الجلسة '{0}' {1} جلسات؛ يُرجى كتابة المزيد من الأحرف.", "Il prefisso di sessione '{0}' corrisponde a {1} sessioni; digita più caratteri.", "सत्र उपसर्ग '{0}' {1} सत्रों से मेल खाता है; कृपया अधिक अक्षर टाइप करें।", "Awalan sesi '{0}' cocok dengan {1} sesi; harap ketik lebih banyak karakter.",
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
            "◆ Основная сессия · {0} ({1} активн. / всего {2} субагентов)", "◆ Sessão principal · {0} ({1} ativos / {2} subagentes no total)", "◆ الجلسة الرئيسية · {0} ({1} نشط / {2} إجمالي الوكلاء الفرعيين)", "◆ Sessione principale · {0} ({1} attivi / {2} subagenti totali)", "◆ मुख्य सत्र · {0} ({1} सक्रिय / {2} कुल सबएजेंट)", "◆ Sesi Utama · {0} ({1} aktif / {2} total subagen)",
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
        let l_sess = self.pick(["Session", "会话", "工作階段", "セッション", "세션", "Sitzung", "Sesión", "Session", "Сессия", "Sessão", "الجلسة", "Sessione", "सत्र", "Sesi"]);
        let l_model = self.pick(["Model", "模型", "模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель", "Modelo", "النموذج", "Modello", "मॉडल", "Model"]);
        let l_think = self.pick(["Thinking", "思考强度", "思考強度", "思考強度", "사고 강도", "Denktiefe", "Razonamiento", "Réflexion", "Мышление", "Raciocínio", "التفكير", "Ragionamento", "सोच रहा है", "Berpikir"]);
        let l_perm = self.permission_word("mode.label");
        let l_plan = self.pick(["Plan Mode", "计划模式", "計畫模式", "プランモード", "플랜 모드", "Planmodus", "Modo Plan", "Mode Plan", "Режим плана", "Modo Plano", "وضع التخطيط", "Modalità Piano", "प्लान मोड", "Mode Rencana"]);
        let l_exp = self.pick(["Expert", "当前专家", "目前專家", "エキスパート", "전문가", "Experte", "Experto", "Expert", "Эксперт", "Especialista", "خبير", "Esperto", "विशेषज्ञ", "Pakar"]);
        let l_state = self.pick(["State", "运行状态", "執行狀態", "状態", "상태", "Status", "Estado", "État", "Состояние", "Estado", "الوضع", "Stato", "अवस्था", "Keadaan"]);
        let l_bg = self.pick(["Tasks/Jobs", "后台任务", "背景任務", "バックグラウンド", "백그라운드", "Aufgaben", "Tareas", "Tâches", "Задачи", "Tarefas/Trabalhos", "المهام/الوظائف", "Attività/Processi", "कार्य/जॉब्स", "Tugas/Pekerjaan"]);
        let l_cp = self.pick(["Checkpoints", "检查点", "檢查點", "チェックポイント", "체크포인트", "Prüfpunkte", "Puntos control", "Points contrôle", "Точки восст.", "Pontos de verificação", "نقاط التحقق", "Checkpoint", "चेकपॉइंट्स", "Titik pemeriksaan"]);
        let l_att = self.pick(["Attachments", "待发送附件", "待傳送附件", "添付ファイル", "첨부파일", "Anhänge", "Adjuntos", "Pièces jointes", "Вложения", "Anexos", "المرفقات", "Allegati", "अनुलग्नक", "Lampiran"]);
        let l_lang = self.pick(["Language", "界面语言", "介面語言", "言語", "언어", "Sprache", "Idioma", "Langue", "Язык", "Idioma", "اللغة", "Lingua", "भाषा", "Bahasa"]);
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
        let ctx_lbl = self.pick(["Context", "上下文", "上下文", "コンテキスト", "컨텍스트", "Kontext", "Contexto", "Contexte", "Контекст", "Contexto", "السياق", "Contesto", "संदर्भ", "Konteks"]);
        let cache_lbl = self.pick(["cache hit", "缓存命中", "快取命中", "キャッシュヒット", "캐시 적중", "Cache-Treffer", "acierto caché", "taux cache", "попадание кэша", "cache hit", "إصابة ذاكرة التخزين المؤقت", "cache hit", "कैश हिट", "cache hit"]);
        let Some(cache_bps) = latest_usage.cache_hit_rate_bps_normalized(excl_cache) else {
            return format!("{ctx_lbl} {pct:.0}% · {used_k:.1}k/{win_k:.0}k · {cache_lbl} —");
        };
        let cache_pct = cache_bps as f64 / 100.0;
        format!("{ctx_lbl} {pct:.0}% · {used_k:.1}k/{win_k:.0}k · {cache_lbl} {cache_pct:.0}%")
    }
}

/// Complete 9-language translation table for every static UI string used across `tui.rs`.
/// Columns: [ZhHant, Ja, Ko, De, Es, Fr, Ru] (En and ZhHans are supplied inline at call sites).
const CATALOG: &[(&str, [&str; 12])] = &[
    ("cache", ["快取", "キャッシュ", "캐시", "Cache", "caché", "cache", "кэш", "cache", "ذاكرة التخزين المؤقت", "cache", "कैश", "cache"]),
    ("ctx", ["上下文", "コンテキスト", "컨텍스트", "Kontext", "ctx", "ctx", "контекст", "ctx", "السياق", "contesto", "संदर्भ", "konteks"]),
    ("think", ["思考", "思考", "사고", "Denken", "pensar", "réflexion", "мысл", "pensar", "تفكير", "pensa", "सोच", "berpikir"]),
    ("agents", ["子代理", "サブ", "에이전트", "Agenten", "agentes", "agents", "агенты", "agentes", "وكلاء", "agenti", "एजेंट", "agen"]),
    ("files", ["附件", "添付", "파일", "Dateien", "archivos", "fichiers", "файлы", "arquivos", "ملفات", "file", "फ़ाइलें", "file"]),
    ("git root", ["倉庫根", "Gitルート", "Git 루트", "Git-Stamm", "raíz git", "racine git", "корень git", "raiz do git", "جذر git", "root git", "git रूट", "root git"]),
    ("  answer› ", ["  回答› ", "  回答› ", "  답변› ", "  Antwort› ", "  resp› ", "  rép› ", "  ответ› ", "  resposta› ", "  إجابة› ", "  risposta› ", "  उत्तर› ", "  jawaban› "]),
    ("  filter› ", ["  篩選› ", "  検索› ", "  필터› ", "  Filter› ", "  filtrar› ", "  filtre› ", "  фильтр› ", "  filtro› ", "  تصفية› ", "  filtro› ", "  फ़िल्टर› ", "  filter› "]),
    ("Ask anything…", ["輸入訊息…", "何でも聞いてください…", "무엇이든 입력하세요…", "Frag etwas…", "Pregunta lo que quieras…", "Posez une question…", "Спросите что угодно…", "Pergunte qualquer coisa…", "اسأل أي شيء…", "Chiedi qualsiasi cosa…", "कुछ भी पूछें…", "Tanyakan apa saja…"]),
    ("Type to filter…", ["輸入關鍵字過濾…", "キーワードで絞り込み…", "필터링할 키워드 입력…", "Zum Filtern tippen…", "Escribe para filtrar…", "Tapez pour filtrer…", "Введите для фильтрации…", "Digite para filtrar…", "اكتب للتصفية…", "Digita per filtrare…", "फ़िल्टर करने के लिए लिखें…", "Ketik untuk memfilter…"]),
    ("Type option number or answer...", ["輸入選項編號或回答...", "番号または回答を入力...", "옵션 번호 또는 답변 입력...", "Nummer oder Antwort eingeben...", "Escribe el número o respuesta...", "Numéro d'option ou réponse...", "Введите номер варианта или ответ...", "Digite o número da opção ou resposta...", "اكتب رقم الخيار أو الإجابة...", "Digita il numero dell'opzione o la risposta...", "विकल्प संख्या या उत्तर लिखें...", "Ketik nomor opsi atau jawaban..."]),
    ("↑↓ Select · Tab Complete · Enter Run · Esc Dismiss", ["↑↓ 選擇 · Tab 補全 · Enter 執行 · Esc 收起", "↑↓ 選択 · Tab 補完 · Enter 実行 · Esc 閉じる", "↑↓ 선택 · Tab 완성 · Enter 실행 · Esc 닫기", "↑↓ Wählen · Tab Ergänzen · Enter Ausführen · Esc", "↑↓ Elegir · Tab Completar · Enter Ejecutar · Esc", "↑↓ Choisir · Tab Compléter · Entrée Lancer · Échap", "↑↓ Выбор · Tab Дополнить · Enter Выполнить · Esc", "↑↓ Selecionar · Tab Completar · Enter Executar · Esc Dispensar", "↑↓ تحديد · Tab إكمال · Enter تشغيل · Esc إخفاء", "↑↓ Seleziona · Tab Completa · Enter Esegui · Esc Chiudi", "↑↓ चुनें · Tab पूर्ण करें · Enter चलाएँ · Esc हटाएँ", "↑↓ Pilih · Tab Lengkapi · Enter Jalankan · Esc Tutup"]),
    ("↑↓ Model · ←→ Thinking · Type to filter · Enter Next · Esc Cancel", ["↑↓ 選擇模型 · ←→ 切換思考強度 · 輸入過濾 · Enter 下一步 · Esc 取消", "↑↓ モデル · ←→ 思考強度 · 絞り込み · Enter 次へ · Esc キャンセル", "↑↓ 모델 · ←→ 사고 강도 · 필터 입력 · Enter 다음 · Esc 취소", "↑↓ Modell · ←→ Denken · Filtern · Enter Weiter · Esc", "↑↓ Modelo · ←→ Pensar · Filtrar · Enter Siguiente · Esc", "↑↓ Modèle · ←→ Réflexion · Filtrer · Entrée Suivant · Échap", "↑↓ Модель · ←→ Мышление · Фильтр · Enter Далее · Esc", "↑↓ Modelo · ←→ Pensamento · Digite para filtrar · Enter Avançar · Esc Cancelar", "↑↓ النموذج · ←→ التفكير · اكتب للتصفية · Enter التالي · Esc إلغاء", "↑↓ Modello · ←→ Ragionamento · Digita per filtrare · Enter Avanti · Esc Annulla", "↑↓ मॉडल · ←→ सोच · फ़िल्टर करने के लिए टाइप करें · Enter अगला · Esc रद्द करें", "↑↓ Model · ←→ Berpikir · Ketik untuk memfilter · Enter Lanjut · Esc Batal"]),
    ("↑↓ Select · Type to filter · Enter Run · Esc Close", ["↑↓ 選擇 · 輸入過濾 · Enter 執行 · Esc 關閉", "↑↓ 選択 · 絞り込み入力 · Enter 実行 · Esc 閉じる", "↑↓ 선택 · 필터 입력 · Enter 실행 · Esc 닫기", "↑↓ Auswählen · Filtern · Enter Ausführen · Esc Schließen", "↑↓ Elegir · Filtrar · Enter Ejecutar · Esc Cerrar", "↑↓ Choisir · Filtrer · Entrée Lancer · Échap Fermer", "↑↓ Выбор · Фильтр · Enter Выполнить · Esc Закрыть", "↑↓ Selecionar · Digite para filtrar · Enter Executar · Esc Fechar", "↑↓ تحديد · اكتب للتصفية · Enter تشغيل · Esc إغلاق", "↑↓ Seleziona · Digita per filtrare · Enter Esegui · Esc Chiudi", "↑↓ चुनें · फ़िल्टर करने के लिए टाइप करें · Enter चलाएँ · Esc बंद करें", "↑↓ Pilih · Ketik untuk memfilter · Enter Jalankan · Esc Tutup"]),
    ("↑↓ Select · Type to filter · Enter Confirm · Esc Cancel", ["↑↓ 選擇 · 輸入關鍵字過濾 · Enter 確認切換 · Esc 取消", "↑↓ 選択 · 絞り込み入力 · Enter 決定 · Esc キャンセル", "↑↓ 선택 · 필터 입력 · Enter 확인 · Esc 취소", "↑↓ Auswählen · Filtern · Enter Bestätigen · Esc Abbrechen", "↑↓ Elegir · Filtrar · Enter Confirmar · Esc Cancelar", "↑↓ Choisir · Filtrer · Entrée Valider · Échap Annuler", "↑↓ Выбор · Фильтр · Enter Подтвердить · Esc Отмена", "↑↓ Selecionar · Digite para filtrar · Enter Confirmar · Esc Cancelar", "↑↓ تحديد · اكتب للتصفية · Enter تأكيد · Esc إلغاء", "↑↓ Seleziona · Digita per filtrare · Enter Conferma · Esc Annulla", "↑↓ चुनें · फ़िल्टर करने के लिए टाइप करें · Enter पुष्टि करें · Esc रद्द करें", "↑↓ Pilih · Ketik untuk memfilter · Enter Konfirmasi · Esc Batal"]),
    ("No matching items", ["沒有符合項目", "一致する項目がありません", "일치하는 항목 없음", "Keine Treffer", "Sin coincidencias", "Aucun élément correspondant", "Совпадений не найдено", "Nenhum item correspondente", "لا توجد عناصر مطابقة", "Nessun elemento corrispondente", "कोई मेल खाने वाला आइटम नहीं", "Tidak ada item yang cocok"]),
    ("Tool", ["工具", "ツール", "도구", "Werkzeug", "Herramienta", "Outil", "Инструмент", "Ferramenta", "أداة", "Strumento", "टूल", "Alat"]),
    ("Target", ["目標", "対象", "대상", "Ziel", "Objetivo", "Cible", "Цель", "Destino", "الهدف", "Destinazione", "लक्ष्य", "Target"]),
    ("Reason", ["原因", "理由", "사유", "Grund", "Motivo", "Raison", "Причина", "Motivo", "السبب", "Motivo", "कारण", "Alasan"]),
    ("Allow once", ["允許一次", "今回のみ許可", "한 번 허용", "Einmal erlauben", "Permitir una vez", "Autoriser une fois", "Разрешить один раз", "Permitir uma vez", "السماح مرة واحدة", "Consenti una volta", "एक बार अनुमति दें", "Izinkan sekali"]),
    ("Run this tool call once", ["僅放行本次工具呼叫", "このツール実行を1回のみ許可", "이 도구 호출을 한 번만 허용", "Diesen Aufruf einmal ausführen", "Ejecutar esta llamada una vez", "Exécuter cet appel une seule fois", "Выполнить этот вызов один раз", "Executar esta chamada de ferramenta uma vez", "تشغيل استدعاء هذه الأداة مرة واحدة", "Esegui questa chiamata allo strumento una volta", "इस टूल कॉल को एक बार चलाएँ", "Jalankan pemanggilan alat ini sekali saja"]),
    ("Allow in session", ["本工作階段始終允許", "このセッションで許可", "세션 동안 허용", "In Sitzung erlauben", "Permitir en la sesión", "Autoriser dans la session", "Разрешить в сессии", "Permitir na sessão", "السماح في الجلسة", "Consenti nella sessione", "सत्र में अनुमति दें", "Izinkan di sesi"]),
    ("Grant for this target in session", ["本工作階段對該目標自動放行", "セッション中は対象を自動許可", "세션 동안 이 대상 자동 허용", "Für dieses Ziel in der Sitzung merken", "Recordar para este objetivo en la sesión", "Autoriser cette cible pour la session", "Запомнить для этой цели в сессии", "Permitir para este destino na sessão", "منح الإذن لهذا الهدف في الجلسة", "Consenti per questa destinazione nella sessione", "इस सत्र में इस लक्ष्य के लिए अनुमति दें", "Izinkan untuk target ini dalam sesi"]),
    ("Pause & return", ["暫停並返回輸入", "一時停止して入力へ", "일시 중지 후 입력으로", "Pausieren & zurück", "Pausar y volver", "Mettre en pause", "Пауза и вернуться", "Pausar e voltar", "إيقاف مؤقت والعودة", "Metti in pausa e torna", "रोकें और लौटें", "Jeda & kembali"]),
    ("Cancel turn and return to prompt", ["暫停目前輪次回到輸入框", "現在のターンを止めて入力へ戻る", "현재 턴을 중단하고 입력창으로 복귀", "Lauf abbrechen und zur Eingabe zurück", "Cancelar turno y volver al prompt", "Arrêter le tour et revenir à la saisie", "Прервать ход и вернуться к вводу", "Cancelar turno e voltar ao prompt", "إلغاء الدور والعودة إلى الموجّه", "Annulla il turno e torna al prompt", "टर्न रद्द करें और प्रॉम्प्ट पर लौटें", "Batalkan giliran dan kembali ke prompt"]),
    ("Deny", ["拒絕", "拒否", "거부", "Ablehnen", "Denegar", "Refuser", "Отклонить", "Negar", "رفض", "Nega", "अस्वीकार करें", "Tolak"]),
    ("Reject this tool call", ["拒絕本次工具執行", "このツール呼び出しを拒否", "이 도구 호출 거부", "Diesen Tool-Aufruf ablehnen", "Rechazar esta llamada", "Rejeter cet appel", "Отклонить вызов", "Rejeitar esta chamada de ferramenta", "رفض استدعاء هذه الأداة", "Rifiuta questa chiamata allo strumento", "इस टूल कॉल को अस्वीकार करें", "Tolak pemanggilan alat ini"]),
    ("Agent Question", ["助手提問", "アシスタントからの質問", "에이전트 질문", "Rückfrage", "Pregunta del asistente", "Question de l'assistant", "Вопрос ассистента", "Pergunta do agente", "سؤال الوكيل", "Domanda dell'agente", "एजेंट का प्रश्न", "Pertanyaan Agen"]),
    ("Select Model", ["選擇模型", "モデルを選択", "모델 선택", "Modell auswählen", "Seleccionar modelo", "Choisir un modèle", "Выбор модели", "Selecionar modelo", "اختر نموذجاً", "Seleziona modello", "मॉडल चुनें", "Pilih Model"]),
    ("Reasoning Effort", ["選擇思考強度", "思考強度を選択", "사고 강도 선택", "Denktiefe auswählen", "Intensidad de razonamiento", "Choisir la réflexion", "Глубина мышления", "Esforço de Raciocínio", "جهد الاستدلال", "Impegno di ragionamento", "तर्क प्रयास", "Tingkat Penalaran"]),
    ("Select Reasoning Effort", ["選擇思考強度", "思考強度を選択", "사고 강도 선택", "Denktiefe auswählen", "Intensidad de razonamiento", "Choisir la réflexion", "Глубина мышления", "Selecionar esforço de raciocínio", "اختر جهد الاستدلال", "Seleziona livello di ragionamento", "रीज़निंग प्रयास चुनें", "Pilih Upaya Penalaran"]),
    ("Select Language", ["選擇介面語言", "言語を選択", "언어 선택", "Sprache wählen", "Seleccionar idioma", "Choisir la langue", "Выбор языка", "Selecionar idioma", "اختر اللغة", "Seleziona lingua", "भाषा चुनें", "Pilih Bahasa"]),
    ("Follow system environment locale", ["自動偵測終端環境語言", "システム環境変数に従う", "시스템 환경 언어 따르기", "Systemsprache aus Umgebung verwenden", "Seguir el idioma del sistema", "Suivre la langue du système", "Использовать язык системы", "Seguir o idioma do ambiente do sistema", "اتباع اللغة المحلية لبيئة النظام", "Segui la lingua dell'ambiente di sistema", "सिस्टम एनवायरनमेंट लोकल का पालन करें", "Ikuti lokal lingkungan sistem"]),
    ("System Default", ["跟隨系統預設", "システム既定", "시스템 기본값", "Systemstandard", "Predeterminado del sistema", "Par défaut (système)", "Системный", "Padrão do sistema", "افتراضي النظام", "Predefinito di sistema", "सिस्टम डिफ़ॉल्ट", "Default Sistem"]),
    ("Select Expert Persona (/delegate <@name> <task> to spawn)", ["選擇專家角色（/delegate <@專家> <任務> 可直接委派）", "エキスパート選択（/delegate <@名前> <タスク> で委任）", "전문가 선택 (/delegate <@이름> <작업> 으로 위임)", "Experten wählen (/delegate <@Name> <Aufgabe>)", "Elegir experto (/delegate <@nombre> <tarea>)", "Choisir un expert (/delegate <@nom> <tâche>)", "Выбор эксперта (/delegate <@имя> <задача>)", "Selecionar persona de especialista (/delegate <@name> <task> para iniciar)", "اختر شخصية الخبير (/delegate <@name> <task> للإنشاء)", "Seleziona persona esperto (/delegate <@name> <task> per avviare)", "विशेषज्ञ पर्सोना चुनें (स्पॉन करने के लिए /delegate <@name> <task>)", "Pilih Persona Ahli (/delegate <@name> <task> untuk memunculkan)"]),
    ("automatic", ["自動 (auto)", "自動 (auto)", "자동 (auto)", "Automatisch (auto)", "Automático (auto)", "Automatique (auto)", "Авто (auto)", "automático", "تلقائي", "automatico", "स्वचालित", "otomatis"]),
    ("none", ["關閉 (none)", "オフ (none)", "끔 (none)", "Aus (none)", "Desactivado (none)", "Aucun (none)", "Выкл (none)", "nenhum", "لا شيء", "nessuno", "कोई नहीं", "tidak ada"]),
    ("low", ["輕度 (low)", "低 (low)", "낮음 (low)", "Niedrig (low)", "Bajo (low)", "Bas (low)", "Низкий (low)", "baixo", "منخفض", "basso", "कम", "rendah"]),
    ("medium", ["中等 (medium)", "中 (medium)", "보통 (medium)", "Mittel (medium)", "Medio (medium)", "Moyen (medium)", "Средний (medium)", "médio", "متوسط", "medio", "मध्यम", "sedang"]),
    ("high", ["深度 (high)", "高 (high)", "높음 (high)", "Hoch (high)", "Alto (high)", "Élevé (high)", "Высокий (high)", "alto", "مرتفع", "alto", "उच्च", "tinggi"]),
    ("Focus", ["目前專注", "フォーカス", "현재 포커스", "Fokus", "Enfoque", "Focus", "Фокус", "Foco", "تركيز", "Focus", "फ़ोकस", "Fokus"]),
    ("done", ["完成", "完了", "완료", "fertig", "hecho", "terminé", "готово", "concluído", "تم", "fatto", "पूर्ण", "selesai"]),
    ("Plan step", ["目前計畫", "現在の計画", "현재 계획", "Planschritt", "Paso del plan", "Étape du plan", "Шаг плана", "Etapa do plano", "خطوة الخطة", "Passaggio del piano", "योजना चरण", "Langkah rencana"]),
    ("Main Session", ["主工作階段執行中", "メインセッション", "메인 세션", "Hauptsitzung", "Sesión principal", "Session principale", "Основная сессия", "Sessão Principal", "الجلسة الرئيسية", "Sessione principale", "मुख्य सत्र", "Sesi Utama"]),
    ("ready", ["就緒", "待機中", "대기 중", "bereit", "listo", "prêt", "готов", "pronto", "جاهز", "pronto", "तैयार", "siap"]),
    ("Agents", ["委派關係", "エージェント", "위임 관계", "Agenten", "Agentes", "Agents", "Агенты", "Agentes", "الوكلاء", "Agenti", "एजेंट", "Agen"]),
    ("active", ["執行中", "実行中", "실행 중", "aktiv", "activos", "actifs", "активн.", "ativo", "نشط", "attivo", "सक्रिय", "aktif"]),
    ("coordinating", ["協調中", "調整中", "조율 중", "koordiniert", "coordinando", "coordination", "координация", "coordenando", "جارٍ التنسيق", "coordinamento in corso", "समन्वय कर रहा है", "mengoordinasikan"]),
    ("Main · Nola", ["主工作階段 · Nola", "メイン · Nola", "메인 · Nola", "Haupt · Nola", "Principal · Nola", "Principal · Nola", "Основная · Nola", "Principal · Nola", "الرئيسية · Nola", "Principale · Nola", "मुख्य · Nola", "Utama · Nola"]),
    ("None yet", ["暫無委派", "まだありません", "아직 없음", "Noch keine", "Ninguno aún", "Aucun pour l'instant", "Пока нет", "Nenhum ainda", "لا شيء بعد", "Nessuno ancora", "अभी तक कोई नहीं", "Belum ada"]),
    ("^J/^P focus · ^X stop · ^B close", ["^J/^P 切換 · ^X 停止 · ^B 收起", "^J/^P 切替 · ^X 停止 · ^B 閉じる", "^J/^P 전환 · ^X 중지 · ^B 닫기", "^J/^P Fokus · ^X Stopp · ^B Zu", "^J/^P foco · ^X parar · ^B cerrar", "^J/^P focus · ^X stop · ^B fermer", "^J/^P фокус · ^X стоп · ^B скрыть", "^J/^P foco · ^X parar · ^B fechar", "^J/^P تركيز · ^X إيقاف · ^B إغلاق", "^J/^P focus · ^X ferma · ^B chiudi", "^J/^P फ़ोकस · ^X रोकें · ^B बंद करें", "^J/^P fokus · ^X hentikan · ^B tutup"]),
    ("^J/^P · ^X stop · ^B", ["^J/^P · ^X 停 · ^B 關", "^J/^P · ^X 止 · ^B 閉", "^J/^P · ^X 중지 · ^B", "^J/^P · ^X Stopp · ^B", "^J/^P · ^X parar · ^B", "^J/^P · ^X stop · ^B", "^J/^P · ^X стоп · ^B", "^J/^P · ^X parar · ^B", "^J/^P · ^X إيقاف · ^B", "^J/^P · ^X ferma · ^B", "^J/^P · ^X रोकें · ^B", "^J/^P · ^X hentikan · ^B"]),
    ("Reasoning", ["思考過程", "思考プロセス", "사고 과정", "Denkprozess", "Razonamiento", "Réflexion", "Рассуждения", "Raciocínio", "الاستدلال", "Ragionamento", "तर्क (Reasoning)", "Penalaran"]),
    ("Thought", ["已思考", "思考済み", "사고 완료", "Gedacht", "Pensado", "Réfléchi", "Обдумано", "Pensamento", "التفكير", "Pensiero", "विचार", "Pemikiran"]),
    ("chars", ["字", "文字", "자", "Zeichen", "car.", "car.", "симв.", "caract.", "أحرف", "car.", "वर्ण", "kar."]),
    ("Thinking...", ["思考中...", "思考中...", "생각 중...", "Denkt nach...", "Pensando...", "Réflexion...", "Думаю...", "Pensando...", "جارٍ التفكير...", "Sto pensando...", "सोच रहा हूँ...", "Sedang berpikir..."]),
    ("Attached:", ["已附加:", "添付:", "첨부됨:", "Angehängt:", "Adjunto:", "Joint :", "Прикреплено:", "Anexado:", "مرفق:", "Allegato:", "संलग्न:", "Terlampir:"]),
    ("steps", ["步", "ステップ", "단계", "Schritte", "pasos", "étapes", "шагов", "passos", "خطوات", "passaggi", "चरण", "langkah"]),
    ("completed", ["已完成", "完了", "완료됨", "fertig", "completado", "terminé", "завершено", "concluído", "مكتمل", "completato", "पूर्ण हुआ", "selesai"]),
    ("failed", ["失敗", "失敗", "실패", "fehlgeschlagen", "fallido", "échec", "ошибка", "falhou", "فشل", "non riuscito", "विफल", "gagal"]),
    ("stopped", ["已停止", "停止済み", "중지됨", "gestoppt", "detenido", "arrêté", "остановлено", "parado", "متوقف", "arrestato", "रुका हुआ", "dihentikan"]),
    ("interrupted", ["已中斷", "中断", "중단됨", "unterbrochen", "interrumpido", "interrompu", "прервано", "interrompido", "مُقاطَع", "interrotto", "बाधित", "terhenti"]),
    ("running", ["執行中", "実行中", "실행 중", "läuft", "en curso", "en cours", "выполняется", "em execução", "قيد التشغيل", "in esecuzione", "चल रहा है", "berjalan"]),
    ("exited", ["已結束", "終了", "종료됨", "beendet", "finalizado", "terminé", "завершён", "encerrado", "خرج", "terminato", "बाहर निकला", "keluar"]),
    ("Turn cancelled.", ["目前輪次已中斷。", "ターンを中断しました。", "현재 턴이 취소되었습니다.", "Lauf abgebrochen.", "Turno cancelado.", "Tour annulé.", "Ход отменён.", "Turno cancelado.", "تم إلغاء الجولة.", "Turno annullato.", "टर्न रद्द किया गया।", "Giliran dibatalkan."]),
    ("Turn ended without a final reply (a tool call was blocked or declined).", ["本輪未產生最終回覆（工具呼叫被攔截或已取消）。", "最終応答なしで終了しました（ツール実行がブロックまたは拒否されました）。", "최종 응답 없이 종료되었습니다 (도구 호출이 차단되거나 거부됨).", "Lauf ohne Antwort beendet (Tool-Aufruf blockiert oder abgelehnt).", "El turno terminó sin respuesta final (herramienta bloqueada o denegada).", "Tour terminé sans réponse finale (outil bloqué ou refusé).", "Ход завершён без ответа (вызов инструмента заблокирован или отклонён).", "O turno terminou sem uma resposta final (uma chamada de ferramenta foi bloqueada ou recusada).", "انتهت الجولة دون رد نهائي (تم حظر استدعاء أداة أو رفضه).", "Il turno è terminato senza una risposta finale (una chiamata a uno strumento è stata bloccata o rifiutata).", "टर्न बिना अंतिम उत्तर के समाप्त हो गया (एक टूल कॉल ब्लॉक या अस्वीकार कर दिया गया था)।", "Giliran berakhir tanpa balasan akhir (pemanggilan alat diblokir atau ditolak)."]),
    ("Loaded recent messages", ["已載入最近訊息", "最近のメッセージを読み込みました", "최근 메시지 불러옴", "Letzte Nachrichten geladen", "Mensajes recientes cargados", "Messages récents chargés", "Загружены недавние сообщения", "Mensagens recentes carregadas", "تم تحميل الرسائل الأخيرة", "Messaggi recenti caricati", "हाल के संदेश लोड हो गए", "Pesan terbaru dimuat"]),
    ("Resumed session", ["已恢復工作階段", "セッションを再開しました", "세션 재개됨", "Sitzung fortgesetzt", "Sesión reanudada", "Session reprise", "Сессия возобновлена", "Sessão retomada", "تم استئناف الجلسة", "Sessione ripresa", "सत्र पुनः आरंभ किया गया", "Sesi dilanjutkan"]),
    ("No saved sessions to resume.", ["暫無可恢復的歷史工作階段。", "再開できるセッションがありません。", "재개할 저장된 세션이 없습니다.", "Keine gespeicherten Sitzungen.", "No hay sesiones guardadas.", "Aucune session enregistrée.", "Нет сохранённых сессий.", "Nenhuma sessão salva para retomar.", "لا توجد جلسات محفوظة للاستئناف.", "Nessuna sessione salvata da riprendere.", "फिर से शुरू करने के लिए कोई सहेजा गया सत्र नहीं है।", "Tidak ada sesi tersimpan untuk dilanjutkan."]),
    ("Started new session (cleared session grants):", ["已開啟新工作階段（已清空授權）：", "新しいセッションを開始しました：", "새 세션을 시작했습니다:", "Neue Sitzung gestartet:", "Nueva sesión iniciada:", "Nouvelle session démarrée :", "Начата новая сессия:", "Nova sessão iniciada (permissões da sessão limpas):", "بدأت جلسة جديدة (تم مسح أذونات الجلسة):", "Nuova sessione avviata (permessi di sessione azzerati):", "नया सत्र शुरू हुआ (सत्र की अनुमतियाँ साफ़ की गईं):", "Sesi baru dimulai (izin sesi dihapus):"]),
    ("No sessions recorded yet.", ["暫無歷史工作階段記錄。", "保存されたセッションはありません。", "기록된 세션이 없습니다.", "Noch keine Sitzungen.", "Sin sesiones registradas.", "Aucune session enregistrée.", "Сессий пока нет.", "Ainda não há sessões registradas.", "لا توجد جلسات مسجلة بعد.", "Ancora nessuna sessione registrata.", "अभी तक कोई सत्र रिकॉर्ड नहीं किया गया है।", "Belum ada sesi yang tercatat."]),
    ("A turn is already running. Use /guide <msg> to steer, /model or /thinking to switch live, or Esc/Ctrl+C to cancel.", ["目前已有任務執行中。可用 /guide <訊息> 引導、/model 或 /thinking 即時切換，或按 Esc/Ctrl+C 中斷。", "現在実行中です。/guide で誘導、/model や /thinking でライブ切替、Esc/Ctrl+C で中断できます。", "이미 실행 중입니다. /guide 로 안내하거나 /model, /thinking 으로 전환, Esc/Ctrl+C로 취소하세요.", "Ein Lauf ist aktiv. Nutze /guide, /model, /thinking oder Esc/Ctrl+C zum Abbrechen.", "Hay un turno activo. Usa /guide, /model, /thinking o Esc/Ctrl+C para cancelar.", "Un tour est en cours. Utilisez /guide, /model, /thinking ou Échap/Ctrl+C.", "Ход уже выполняется. Используйте /guide, /model, /thinking или Esc/Ctrl+C.", "Um turno já está em execução. Use /guide <msg> para direcionar, /model ou /thinking para alternar ao vivo, ou Esc/Ctrl+C para cancelar.", "هناك دور قيد التشغيل بالفعل. استخدم /guide <msg> للتوجيه، أو /model أو /thinking للتبديل المباشر، أو Esc/Ctrl+C للإلغاء.", "Un turno è già in esecuzione. Usa /guide <msg> per orientare, /model o /thinking per cambiare dal vivo, oppure Esc/Ctrl+C per annullare.", "एक टर्न पहले से चल रहा है। दिशा देने के लिए /guide <msg>, लाइव बदलने के लिए /model या /thinking, या रद्द करने के लिए Esc/Ctrl+C का उपयोग करें।", "Satu giliran sudah berjalan. Gunakan /guide <msg> untuk mengarahkan, /model atau /thinking untuk mengganti langsung, atau Esc/Ctrl+C untuk membatalkan."]),
    ("No active subagent focused to stop.", ["目前沒有可停止的執行中子智慧體。", "停止対象の実行中サブエージェントがありません。", "중지할 활성 서브에이전트가 없습니다.", "Kein aktiver Subagent im Fokus.", "No hay subagente activo enfocado.", "Aucun sous-agent actif ciblé.", "Нет активного субагента в фокусе.", "Nenhum subagente ativo em foco para parar.", "لا يوجد وكيل فرعي نشط مُركّز عليه لإيقافه.", "Nessun sottoagente attivo selezionato da interrompere.", "रोकने के लिए कोई सक्रिय सबएजेंट फ़ोकस्ड नहीं है।", "Tidak ada subagen aktif yang difokuskan untuk dihentikan."]),
    ("expanded", ["已展開", "展開", "펼침", "erweitert", "expandido", "développé", "развёрнуто", "expandido", "مُوسَّع", "espanso", "विस्तारित", "diperluas"]),
    ("compact", ["已摺疊", "折りたたみ", "접힘", "kompakt", "compacto", "compact", "свёрнуто", "compactar", "ضغط", "compatta", "कॉम्पैक्ट करें", "padatkan"]),
    ("Reasoning & tool detail display", ["思考過程與工具詳情顯示", "思考過程とツール詳細の表示", "사고 과정 및 도구 상세 표시", "Anzeige von Denken & Tool-Details", "Visualización de razonamiento y herramientas", "Affichage de la réflexion et des outils", "Отображение рассуждений и инструментов", "Exibição de raciocínio e detalhes de ferramentas", "عرض الاستدلال وتفاصيل الأدوات", "Visualizzazione dettagli ragionamento e strumenti", "रीज़निंग और टूल विवरण प्रदर्शन", "Tampilan detail penalaran & alat"]),
    ("on", ["啟用", "オン", "켜짐", "an", "on", "actif", "вкл", "ativado", "مفعّل", "attivo", "चालू", "aktif"]),
    ("off", ["停用", "オフ", "꺼짐", "aus", "off", "inactif", "выкл", "desativado", "متوقف", "disattivato", "बंद", "nonaktif"]),
    ("Plan Mode", ["計畫模式", "プランモード", "플랜 모드", "Planmodus", "Modo Plan", "Mode Plan", "Режим плана", "Modo Plano", "وضع التخطيط", "Modalità Piano", "प्लान मोड", "Mode Rencana"]),
    ("ON [PLAN]", ["已開啟 [計畫]", "オン [プラン]", "켜짐 [플랜]", "AN [PLAN]", "ACTIVO [PLAN]", "ACTIF [PLAN]", "ВКЛ [ПЛАН]", "ATIVADO [PLAN]", "تشغيل [PLAN]", "ATTIVO [PLAN]", "चालू [PLAN]", "AKTIF [PLAN]"]),
    ("OFF", ["已關閉", "オフ", "꺼짐", "AUS", "DESACTIVADO", "DÉSACTIVÉ", "ВЫКЛ", "DESATIVADO", "إيقاف", "DISATTIVO", "बंद", "NONAKTIF"]),
    ("Plan Mode enabled [PLAN]. Mutating tools are gated until plan approval.", ["計畫模式已開啟。寫入與變更工具將在計畫核准前被攔截。", "プランモードを有効にしました。計画承認まで変更系ツールは制限されます。", "플랜 모드가 활성화되었습니다. 계획 승인 전까지 변경 도구가 제한됩니다.", "Planmodus aktiviert [PLAN]. Ändernde Tools sind bis zur Freigabe gesperrt.", "Modo Plan activado [PLAN]. Las herramientas de escritura quedan bloqueadas.", "Mode Plan activé [PLAN]. Les outils de modification sont bloqués.", "Режим плана включён [ПЛАН]. Изменяющие инструменты заблокированы до утверждения.", "Modo Plano ativado [PLAN]. Ferramentas de modificação ficam bloqueadas até a aprovação do plano.", "تم تفعيل وضع الخطة [PLAN]. يتم تقييد أدوات التعديل حتى الموافقة على الخطة.", "Modalità Piano abilitata [PLAN]. Gli strumenti di modifica sono bloccati fino all'approvazione del piano.", "प्लान मोड सक्षम [PLAN]। योजना की स्वीकृति तक बदलाव करने वाले टूल प्रतिबंधित हैं।", "Mode Rencana diaktifkan [PLAN]. Alat pengubah dibatasi hingga rencana disetujui."]),
    ("Plan Mode disabled.", ["計畫模式已關閉。", "プランモードを無効にしました。", "플랜 모드가 비활성화되었습니다.", "Planmodus deaktiviert.", "Modo Plan desactivado.", "Mode Plan désactivé.", "Режим плана отключён.", "Modo Plano desativado.", "تم تعطيل وضع الخطة.", "Modalità Piano disabilitata.", "प्लान मोड अक्षम किया गया।", "Mode Rencana dinonaktifkan."]),
    ("Plan", ["計畫", "計画", "계획", "Plan", "Plan", "Plan", "План", "Plano", "خطة", "Piano", "योजना", "Rencana"]),
    ("Mission Control sidebar opened (Ctrl+B to toggle, Ctrl+J/P to focus, Ctrl+X to stop).", ["已展開右側任務與委派邊欄（Ctrl+B 開關 · Ctrl+J/P 切換焦點 · Ctrl+X 停止子任務）。", "サイドバーを開きました（Ctrl+B 切替 · Ctrl+J/P フォーカス · Ctrl+X 停止）。", "오른쪽 사이드바를 열었습니다 (Ctrl+B 전환 · Ctrl+J/P 포커스 · Ctrl+X 중지).", "Seitenleiste geöffnet (Ctrl+B ein/aus · Ctrl+J/P Fokus · Ctrl+X Stopp).", "Barra lateral abierta (Ctrl+B alternar · Ctrl+J/P foco · Ctrl+X parar).", "Panneau latéral ouvert (Ctrl+B basculer · Ctrl+J/P focus · Ctrl+X stop).", "Боковая панель открыта (Ctrl+B вкл/выкл · Ctrl+J/P фокус · Ctrl+X стоп).", "Barra lateral do Mission Control aberta (Ctrl+B para alternar, Ctrl+J/P para focar, Ctrl+X para parar).", "تم فتح الشريط الجانبي لـ Mission Control (Ctrl+B للتبديل، Ctrl+J/P للتركيز، Ctrl+X للإيقاف).", "Barra laterale Mission Control aperta (Ctrl+B per attivare/disattivare, Ctrl+J/P per focalizzare, Ctrl+X per interrompere).", "Mission Control साइडबार खोला गया (टॉगल करने के लिए Ctrl+B, फ़ोकस के लिए Ctrl+J/P, रोकने के लिए Ctrl+X)।", "Bilah sisi Mission Control dibuka (Ctrl+B untuk beralih, Ctrl+J/P untuk fokus, Ctrl+X untuk berhenti)."]),
    ("Mission Control sidebar hidden (Ctrl+B to reopen).", ["已收起右側任務與委派邊欄（Ctrl+B 可隨時重新打開）。", "サイドバーを閉じました（Ctrl+B で再表示）。", "사이드바를 숨겼습니다 (Ctrl+B로 다시 열기).", "Seitenleiste ausgeblendet (Ctrl+B zum Öffnen).", "Barra lateral oculta (Ctrl+B para abrir).", "Panneau latéral masqué (Ctrl+B pour rouvrir).", "Боковая панель скрыта (Ctrl+B чтобы открыть).", "Barra lateral do Mission Control oculta (Ctrl+B para reabrir).", "تم إخفاء الشريط الجانبي لـ Mission Control (اضغط Ctrl+B لإعادة فتحه).", "Barra laterale Mission Control nascosta (Ctrl+B per riaprirla).", "Mission Control साइडबार छिपाया गया (पुनः खोलने के लिए Ctrl+B दबाएँ)।", "Bilah sisi Mission Control disembunyikan (Ctrl+B untuk membuka kembali)."]),
    ("Focus set to Main Session (auto-follows active subagents).", ["焦點已切回主工作階段（自動跟隨執行中的子智慧體）。", "フォーカスをメインセッションに戻しました。", "포커스를 메인 세션으로 되돌렸습니다.", "Fokus auf Hauptsitzung gesetzt.", "Foco devuelto a la sesión principal.", "Focus remis sur la session principale.", "Фокус возвращён на основную сессию.", "Foco definido para a Sessão Principal (acompanha automaticamente subagentes ativos).", "تم تعيين التركيز على الجلسة الرئيسية (يتبع الوكلاء الفرعيين النشطين تلقائيًا).", "Focus impostato sulla sessione principale (segue automaticamente i subagenti attivi).", "फ़ोकस मुख्य सत्र पर सेट किया गया (सक्रिय सब-एजेंट को स्वतः फॉलो करता है)।", "Fokus diatur ke Sesi Utama (otomatis mengikuti subagen yang aktif)."]),
    ("Focused subagent:", ["已聚焦子智慧體：", "フォーカス：", "포커스:", "Fokussiert:", "Enfocado:", "Ciblé :", "В фокусе:", "Subagente em foco:", "الوكيل الفرعي المركّز عليه:", "Subagente attivo:", "फ़ोकस किया गया सब-एजेंट:", "Subagen yang difokuskan:"]),
    ("Delegated to", ["已委派給", "委任先", "위임 대상", "Delegiert an", "Delegado a", "Délégué à", "Делегировано", "Delegado para", "مفوّض إلى", "Delegato a", "इन्हें सौंपा गया", "Didelegasikan ke"]),
    ("Default Assistant (Nola)", ["預設主助手（Nola）", "既定アシスタント（Nola）", "기본 어시스턴트 (Nola)", "Standard-Assistent (Nola)", "Asistente predeterminado (Nola)", "Assistant par défaut (Nola)", "Основной ассистент (Nola)", "Assistente padrão (Nola)", "المساعد الافتراضي (Nola)", "Assistente predefinito (Nola)", "डिफ़ॉल्ट असिस्टेंट (Nola)", "Asisten Default (Nola)"]),
    ("Clear active expert persona", ["恢復預設主工作階段助手", "既定アシスタントに戻す", "기본 어시스턴트로 복귀", "Expertenrolle zurücksetzen", "Volver al asistente predeterminado", "Revenir à l'assistant par défaut", "Вернуться к основному ассистенту", "Limpar persona de especialista ativa", "مسح شخصية الخبير النشطة", "Cancella il profilo esperto attivo", "सक्रिय विशेषज्ञ व्यक्तित्व साफ़ करें", "Hapus persona pakar aktif"]),
    ("all tools", ["全部工具", "全ツール", "모든 도구", "alle Tools", "todas las herramientas", "tous les outils", "все инструменты", "todas as ferramentas", "كل الأدوات", "tutti gli strumenti", "सभी टूल्स", "semua alat"]),
    ("Model", ["模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель", "Modelo", "النموذج", "Modello", "मॉडल", "Model"]),
    ("Worktree branch", ["Worktree 分支", "Worktreeブランチ", "Worktree 브랜치", "Worktree-Branch", "Rama worktree", "Branche worktree", "Ветка worktree", "Branch do Worktree", "فرع Worktree", "Branch Worktree", "Worktree ब्रांच", "Cabang Worktree"]),
    ("Prompt", ["任務", "タスク", "작업", "Aufgabe", "Tarea", "Tâche", "Задача", "Prompt", "الموجّه", "Prompt", "Prompt", "Prompt"]),
    ("Active tool", ["目前工具", "実行中ツール", "활성 도구", "Aktives Tool", "Herramienta activa", "Outil actif", "Активный инструмент", "Ferramenta ativa", "الأداة النشطة", "Strumento attivo", "सक्रिय टूल", "Alat aktif"]),
    ("Error", ["錯誤", "エラー", "오류", "Fehler", "Error", "Erreur", "Ошибка", "Erro", "خطأ", "Errore", "त्रुटि", "Kesalahan"]),
    ("Output", ["輸出", "出力", "출력", "Ausgabe", "Salida", "Sortie", "Вывод", "Saída", "المخرجات", "Output", "आउटपुट", "Output"]),
    ("  └─ (no delegated subagents yet — try /delegate @architect <task>)", ["  └─（暫無委派子智慧體，可嘗試 /delegate @architect <任務>）", "  └─（委任されたサブエージェントはありません — /delegate @architect <タスク>）", "  └─ (위임된 서브에이전트 없음 — /delegate @architect <작업> 시도)", "  └─ (noch keine Subagenten — probiere /delegate @architect <Aufgabe>)", "  └─ (sin subagentes aún — prueba /delegate @architect <tarea>)", "  └─ (aucun sous-agent — essayez /delegate @architect <tâche>)", "  └─ (субагентов пока нет — попробуйте /delegate @architect <задача>)", "  └─ (ainda não há subagentes delegados — tente /delegate @architect <task>)", "  └─ (لا يوجد وكلاء فرعيون مفوّضون بعد — جرّب /delegate @architect <task>)", "  └─ (nessun sotto-agente delegato ancora — prova /delegate @architect <task>)", "  └─ (अभी कोई डेलिगेट किया गया सब-एजेंट नहीं है — /delegate @architect <task> आज़माएँ)", "  └─ (belum ada subagen yang didelegasikan — coba /delegate @architect <task>)"]),
    ("Background shell jobs", ["背景終端任務", "バックグラウンドジョブ", "백그라운드 셸 작업", "Hintergrund-Jobs", "Trabajos en segundo plano", "Tâches shell", "Фоновые задачи", "Tarefas de shell em segundo plano", "مهام الصدفة في الخلفية", "Processi shell in background", "बैकग्राउंड शेल जॉब्स", "Tugas shell latar belakang"]),
    ("No active turn running. Usage: /stop <task_id|job_id>", ["目前無執行中任務。用法：/stop <task_id|job_id>", "実行中のターンはありません。使用法：/stop <task_id|job_id>", "실행 중인 턴이 없습니다. 사용법: /stop <task_id|job_id>", "Kein aktiver Lauf. Verwendung: /stop <task_id|job_id>", "Sin turno activo. Uso: /stop <task_id|job_id>", "Aucun tour actif. Usage : /stop <task_id|job_id>", "Нет активного хода. Использование: /stop <task_id|job_id>", "Nenhum turno ativo em execução. Uso: /stop <task_id|job_id>", "لا يوجد دور نشط قيد التشغيل. الاستخدام: /stop <task_id|job_id>", "Nessun turno attivo in esecuzione. Uso: /stop <task_id|job_id>", "कोई सक्रिय टर्न नहीं चल रहा है। उपयोग: /stop <task_id|job_id>", "Tidak ada giliran aktif yang berjalan. Penggunaan: /stop <task_id|job_id>"]),
    ("Cleared active expert role (back to default assistant).", ["已清除專家角色，恢復預設主助手。", "エキスパート設定を解除しました。", "전문가 역할을 해제했습니다.", "Expertenrolle entfernt (Standard-Assistent aktiv).", "Rol de experto limpiado.", "Rôle d'expert effacé (assistant par défaut).", "Роль эксперта сброшена.", "Função de especialista ativa limpa (voltando ao assistente padrão).", "تم مسح دور الخبير النشط (العودة إلى المساعد الافتراضي).", "Ruolo esperto attivo rimosso (ripristinato l'assistente predefinito).", "सक्रिय विशेषज्ञ भूमिका साफ़ की गई (डिफ़ॉल्ट सहायक पर वापस)।", "Peran pakar aktif dihapus (kembali ke asisten default)."]),
    ("Selected expert", ["已選擇專家", "エキスパート選択", "전문가 선택됨", "Experte gewählt", "Experto seleccionado", "Expert sélectionné", "Выбран эксперт", "Especialista selecionado", "الخبير المختار", "Esperto selezionato", "चयनित विशेषज्ञ", "Ahli terpilih"]),
    ("No turn currently running — starting turn with your guidance.", ["目前無執行中輪次，將直接傳送該引導訊息。", "実行中ではないためそのまま送信します。", "실행 중인 턴이 없어 바로 전송합니다.", "Kein aktiver Lauf — starte neuen Lauf damit.", "No hay turno activo — iniciando nuevo turno.", "Aucun tour actif — démarrage avec votre message.", "Нет активного хода — запускаю новый с этим текстом.", "Nenhum turno em execução no momento — iniciando turno com sua orientação.", "لا يوجد دور قيد التشغيل حاليًا — جارٍ بدء الدور بتوجيهك.", "Nessun turno attualmente in esecuzione — avvio del turno con le tue indicazioni.", "अभी कोई टर्न नहीं चल रहा है — आपके मार्गदर्शन के साथ टर्न शुरू किया जा रहा है।", "Tidak ada giliran yang sedang berjalan — memulai giliran dengan panduan Anda."]),
    ("No pending user questions.", ["暫無待回答的提問。", "未回答の質問はありません。", "대기 중인 질문이 없습니다.", "Keine offenen Rückfragen.", "No hay preguntas pendientes.", "Aucune question en attente.", "Нет ожидающих вопросов.", "Nenhuma pergunta pendente para o usuário.", "لا توجد أسئلة معلقة للمستخدم.", "Nessuna domanda utente in sospeso.", "कोई लंबित उपयोगकर्ता प्रश्न नहीं है।", "Tidak ada pertanyaan pengguna yang tertunda."]),
    ("default", ["預設主助手", "既定", "기본", "Standard", "predeterminado", "défaut", "по умолчанию", "padrão", "افتراضي", "predefinito", "डिफ़ॉल्ट", "default"]),
    ("Context: n/a", ["上下文：暫無資料", "コンテキスト：なし", "컨텍스트: 없음", "Kontext: k. A.", "Contexto: n/d", "Contexte : n/d", "Контекст: н/д", "Contexto: n/d", "السياق: غير متاح", "Contesto: n/d", "संदर्भ: उपलब्ध नहीं", "Konteks: t/a"]),
    ("Exported transcript to", ["已匯出對話記錄至", "エクスポート先：", "내보내기 완료:", "Exportiert nach", "Exportado a", "Exporté vers", "Экспортировано в", "Transcrição exportada para", "تم تصدير السجل النصي إلى", "Trascrizione esportata in", "ट्रांसक्रिप्ट यहाँ निर्यात किया गया", "Transkrip diekspor ke"]),
    ("No pending attachments. Use `/attach <path>` or `@<path>` in a prompt.", ["暫無待傳送附件。可用 `/attach <路徑>` 或 `@<路徑>` 附加檔案。", "添付ファイルはありません。`/attach <パス>` または `@<パス>` で添付できます。", "대기 중인 첨부파일이 없습니다. `/attach <경로>` 또는 `@<경로>` 를 사용하세요.", "Keine Anhänge. Nutze `/attach <Pfad>` oder `@<Pfad>`.", "Sin adjuntos. Usa `/attach <ruta>` o `@<ruta>`.", "Aucune pièce jointe. Utilisez `/attach <chemin>` ou `@<chemin>`.", "Нет вложений. Используйте `/attach <путь>` или `@<путь>`.", "Nenhum anexo pendente. Use `/attach <path>` ou `@<path>` em um prompt.", "لا توجد مرفقات معلقة. استخدم `/attach <path>` أو `@<path>` في الموجه.", "Nessun allegato in sospeso. Usa `/attach <path>` o `@<path>` nel prompt.", "कोई लंबित अटैचमेंट नहीं है। प्रॉम्प्ट में `/attach <path>` या `@<path>` का उपयोग करें।", "Tidak ada lampiran tertunda. Gunakan `/attach <path>` atau `@<path>` dalam prompt."]),
    ("Pending attachments:", ["待傳送附件：", "添付予定ファイル：", "대기 중인 첨부파일:", "Anhänge:", "Adjuntos pendientes:", "Pièces jointes :", "Вложения:", "Anexos pendentes:", "المرفقات المعلقة:", "Allegati in sospeso:", "लंबित अटैचमेंट:", "Lampiran tertunda:"]),
    ("Attached", ["已附加", "添付済み", "첨부됨", "Angehängt", "Adjuntado", "Joint", "Прикреплено", "Anexado", "مرفق", "Allegato", "संलग्न", "Terlampir"]),
    ("Pasted clipboard image", ["已貼上剪貼簿圖片", "クリップボード画像を添付", "클립보드 이미지 붙여넣음", "Bild eingefügt", "Imagen pegada", "Image collée", "Изображение вставлено", "Imagem da área de transferência colada", "تم لصق صورة من الحافظة", "Immagine degli appunti incollata", "क्लिपबोर्ड छवि पेस्ट की गई", "Gambar papan klip ditempel"]),
    ("Nola v2 Interactive TUI", ["Nola v2 互動式終端", "Nola v2 対話型TUI", "Nola v2 대화형 TUI", "Nola v2 Interaktive TUI", "Nola v2 TUI interactiva", "Nola v2 TUI interactive", "Интерактивная TUI Nola v2", "TUI interativa do Nola v2", "واجهة Nola v2 التفاعلية (TUI)", "TUI interattiva di Nola v2", "Nola v2 इंटरैक्टिव TUI", "TUI Interaktif Nola v2"]),
    ("Usage: /export <output-path.txt|.md>", ["用法：/export <匯出路徑.txt|.md>", "使用法：/export <出力先.txt|.md>", "사용법: /export <경로.txt|.md>", "Verwendung: /export <Pfad.txt|.md>", "Uso: /export <ruta.txt|.md>", "Usage : /export <chemin.txt|.md>", "Использование: /export <файл.txt|.md>", "Uso: /export <output-path.txt|.md>", "الاستخدام: /export <output-path.txt|.md>", "Uso: /export <output-path.txt|.md>", "उपयोग: /export <output-path.txt|.md>", "Penggunaan: /export <output-path.txt|.md>"]),
    ("compact error", ["壓縮上下文失敗", "圧縮エラー", "압축 오류", "Komprimierungsfehler", "Error al compactar", "Erreur de compactage", "Ошибка сжатия", "erro ao compactar", "خطأ في الضغط", "errore di compattazione", "कॉम्पैक्ट त्रुटि", "kesalahan pemadatan"]),
    ("undo error", ["復原失敗", "元に戻すエラー", "실행 취소 오류", "Rückgängig-Fehler", "Error al deshacer", "Erreur d'annulation", "Ошибка отмены", "erro ao desfazer", "خطأ في التراجع", "errore nell'annullamento", "अनडू त्रुटि", "kesalahan membatalkan"]),
    ("redo error", ["重做失敗", "やり直しエラー", "다시 실행 오류", "Wiederholen-Fehler", "Error al rehacer", "Erreur de rétablissement", "Ошибка повтора", "erro ao refazer", "خطأ في الإعادة", "errore nel ripeti", "रीडू त्रुटि", "kesalahan mengulang"]),
    ("plan error", ["計畫模式錯誤", "プランエラー", "플랜 오류", "Plan-Fehler", "Error de plan", "Erreur de plan", "Ошибка плана", "erro no plano", "خطأ في الخطة", "errore del piano", "योजना त्रुटि", "kesalahan rencana"]),
    ("stop error", ["停止任務失敗", "停止エラー", "중지 오류", "Stopp-Fehler", "Error al detener", "Erreur d'arrêt", "Ошибка остановки", "erro ao parar", "خطأ في الإيقاف", "errore durante l'arresto", "रोकने में त्रुटि", "kesalahan menghentikan"]),
    ("goal list error", ["取得目標列表失敗", "目標一覧エラー", "목표 목록 오류", "Ziel-Fehler", "Error al listar objetivos", "Erreur d'objectifs", "Ошибка списка целей", "erro ao listar metas", "خطأ في سرد الأهداف", "errore nell'elenco obiettivi", "लक्ष्य सूचीबद्ध करने में त्रुटि", "kesalahan mencantumkan tujuan"]),
    ("export error", ["匯出失敗", "エクスポートエラー", "내보내기 오류", "Export-Fehler", "Error al exportar", "Erreur d'export", "Ошибка экспорта", "erro ao exportar", "خطأ في التصدير", "errore di esportazione", "निर्यात त्रुटि", "kesalahan ekspor"]),
    ("attach error", ["附加檔案失敗", "添付エラー", "첨부 오류", "Anhang-Fehler", "Error al adjuntar", "Erreur de pièce jointe", "Ошибка вложения", "erro ao anexar", "خطأ في الإرفاق", "errore di collegamento", "अटैच त्रुटि", "kesalahan melampirkan"]),
    ("paste error", ["貼上失敗", "貼り付けエラー", "붙여넣기 오류", "Einfüge-Fehler", "Error al pegar", "Erreur de collage", "Ошибка вставки", "erro ao colar", "خطأ في اللصق", "errore durante l'incolla", "पेस्ट करने में त्रुटि", "kesalahan menempel"]),
    // Previously missing .t() keys
    ("Usage: /mouse [on|off]", ["用法：/mouse [on|off]", "使用法：/mouse [on|off]", "사용법: /mouse [on|off]", "Verwendung: /mouse [on|off]", "Uso: /mouse [on|off]", "Usage : /mouse [on|off]", "Использование: /mouse [on|off]", "Uso: /mouse [on|off]", "الاستخدام: /mouse [on|off]", "Uso: /mouse [on|off]", "उपयोग: /mouse [on|off]", "Penggunaan: /mouse [on|off]"]),
    ("clipboard copy failed", ["複製到剪貼簿失敗", "クリップボードへのコピーに失敗", "클립보드 복사 실패", "Kopieren in Zwischenablage fehlgeschlagen", "Error al copiar al portapapeles", "Échec de la copie dans le presse-papiers", "Ошибка копирования в буфер обмена", "falha ao copiar para a área de transferência", "فشل النسخ إلى الحافظة", "copia negli appunti non riuscita", "क्लिपबोर्ड कॉपी विफल रही", "gagal menyalin ke papan klip"]),
    ("Waiting for task", ["正在等待任務", "タスクを待機中", "작업 대기 중", "Warte auf Aufgabe", "Esperando tarea", "En attente de la tâche", "Ожидание задачи", "Aguardando tarefa", "في انتظار المهمة", "In attesa dell'attività", "कार्य की प्रतीक्षा की जा रही है", "Menunggu tugas"]),
    ("Do not ask again in this conversation", ["這個對話不再詢問", "この会話では今後確認しません", "이 대화에서는 다시 묻지 않습니다", "In diesem Chat nicht mehr fragen", "No volver a preguntar en este chat", "Ne plus demander dans cette conversation", "Больше не спрашивать в этом чате", "Não perguntar novamente nesta conversa", "لا تسأل مجددًا في هذه المحادثة", "Non chiedere più in questa conversazione", "इस बातचीत में दोबारा न पूछें", "Jangan tanya lagi di percakapan ini"]),
    ("Allow all in session", ["本工作階段全部自動放行", "このセッションですべて許可", "이 세션에서 모두 허용", "Alle in Sitzung erlauben", "Permitir todo en la sesión", "Tout autoriser dans la session", "Разрешить всё в сессии", "Permitir tudo na sessão", "السماح للكل في الجلسة", "Consenti tutto nella sessione", "सत्र में सभी को अनुमति दें", "Izinkan semua di sesi"]),
    ("A compaction is already running in the background.", ["背景上下文壓縮已在執行中。", "バックグラウンドでコンテキスト圧縮を実行中です。", "백그라운드에서 컨텍스트 압축이 이미 실행 중입니다.", "Eine Komprimierung läuft bereits im Hintergrund.", "Ya hay una compactación en curso en segundo plano.", "Une compaction est déjà en cours en arrière-plan.", "Сжатие контекста уже выполняется в фоне.", "Uma compactação já está em execução em segundo plano.", "تجري عملية ضغط بالفعل في الخلفية.", "Una compattazione è già in corso in background.", "बैकग्राउंड में पहले से ही एक कॉम्पैक्शन चल रहा है।", "Kompaksi sudah berjalan di latar belakang."]),
    ("Context compaction is still running; wait for it to finish before sending.", ["上下文壓縮仍在執行，請等待完成後再傳送訊息。", "コンテキスト圧縮の完了を待ってから送信してください。", "컨텍스트 압축이 진행 중입니다. 완료 후 전송하세요.", "Kontextkomprimierung läuft noch; bitte vor dem Senden abwarten.", "La compactación sigue en curso; espera a que termine antes de enviar.", "La compaction est en cours ; attendez la fin avant d'envoyer.", "Сжатие контекста ещё идёт; дождитесь завершения перед отправкой.", "A compactação de contexto ainda está em execução; aguarde terminar antes de enviar.", "ضغط السياق لا يزال قيد التشغيل؛ انتظر حتى ينتهي قبل الإرسال.", "La compattazione del contesto è ancora in corso; attendi che termini prima di inviare.", "संदर्भ संकुचन अभी चल रहा है; भेजने से पहले इसके पूरा होने की प्रतीक्षा करें।", "Pemadatan konteks masih berjalan; tunggu hingga selesai sebelum mengirim."]),
    ("Mouse capture enabled (wheel scrolling active; run `/mouse off` for native terminal text selection).", ["已開啟滑鼠擷取（支援滾輪捲動；需要終端原生選取複製時可執行 `/mouse off`）。", "マウス捕捉を有効にしました（ホイールスクロール可；テキスト選択は `/mouse off`）。", "마우스 캡처 활성화 (휠 스크롤 사용 가능; 기본 텍스트 선택은 `/mouse off`).", "Maus-Erfassung aktiviert (Mausrad aktiv; `/mouse off` für native Textauswahl).", "Captura de ratón activada (rueda activa; usa `/mouse off` para seleccionar texto).", "Capture souris activée (molette active ; `/mouse off` pour sélectionner du texte).", "Захват мыши включён (прокрутка колесом; `/mouse off` для выделения текста).", "Captura do mouse ativada (rolagem com a roda ativa; execute `/mouse off` para seleção nativa de texto do terminal).", "تم تفعيل التقاط الماوس (التمرير بالعجلة نشط؛ شغّل `/mouse off` لتحديد النص الأصلي في الطرفية).", "Acquisizione del mouse attivata (scorrimento con rotellina attivo; esegui `/mouse off` per la selezione nativa del testo nel terminale).", "माउस कैप्चर सक्षम है (व्हील स्क्रॉलिंग सक्रिय है; मूल टर्मिनल टेक्स्ट चयन के लिए `/mouse off` चलाएँ)।", "Penangkapan mouse diaktifkan (pengguliran roda aktif; jalankan `/mouse off` untuk pemilihan teks terminal asli)."]),
    ("Mouse capture disabled — native terminal text selection & copy is now active. Run `/mouse on` to re-enable wheel scrolling.", ["已關閉滑鼠擷取 — 現在可直接使用終端原生拖曳選取並複製文字。執行 `/mouse on` 可恢復滾輪捲動。", "マウス捕捉を無効にしました — 通常のテキスト選択・コピーが可能です。`/mouse on` で復帰。", "마우스 캡처 비활성화 — 기본 텍스트 선택 및 복사가 가능합니다. `/mouse on` 으로 재활성화.", "Maus-Erfassung deaktiviert — native Textauswahl aktiv. `/mouse on` reaktiviert Scrollen.", "Captura de ratón desactivada — selección nativa activa. Usa `/mouse on` para reactivar.", "Capture souris désactivée — sélection native active. `/mouse on` pour réactiver.", "Захват мыши отключён — доступно обычное выделение. `/mouse on` для прокрутки.", "Captura do mouse desativada — seleção e cópia nativas de texto do terminal agora estão ativas. Execute `/mouse on` para reativar a rolagem com a roda.", "تم تعطيل التقاط الماوس — تحديد النص والنسخ الأصليان في الطرفية نشطان الآن. شغّل `/mouse on` لإعادة تفعيل التمرير بالعجلة.", "Acquisizione del mouse disattivata — selezione e copia nativa del testo nel terminale ora attive. Esegui `/mouse on` per riabilitare lo scorrimento con la rotellina.", "माउस कैप्चर अक्षम किया गया — मूल टर्मिनल टेक्स्ट चयन और कॉपी अब सक्रिय है। व्हील स्क्रॉलिंग पुनः सक्षम करने के लिए `/mouse on` चलाएँ।", "Penangkapan mouse dinonaktifkan — pemilihan & penyalinan teks terminal asli kini aktif. Jalankan `/mouse on` untuk mengaktifkan kembali pengguliran roda."]),
    ("No assistant reply available to copy yet.", ["目前暫無可複製的助手回覆。", "コピーできるアシスタントの回答はまだありません。", "복사할 어시스턴트 응답이 아직 없습니다.", "Noch keine Antwort zum Kopieren vorhanden.", "Aún no hay respuesta del asistente para copiar.", "Aucune réponse de l'assistant à copier pour l'instant.", "Пока нет ответа ассистента для копирования.", "Nenhuma resposta do assistente disponível para copiar ainda.", "لا يوجد رد من المساعد متاح للنسخ بعد.", "Nessuna risposta dell'assistente ancora disponibile da copiare.", "कॉपी करने के लिए अभी कोई सहायक उत्तर उपलब्ध नहीं है।", "Belum ada balasan asisten yang tersedia untuk disalin."]),
    ("No previous session found for this workspace; started a new session.", ["目前工作區暫無可恢復的歷史工作階段，已開啟新工作階段。", "このワークスペースに再開可能な履歴がないため、新しいセッションを開始しました。", "이 워크스페이스에 이전 세션이 없어 새 세션을 시작했습니다.", "Keine frühere Sitzung für diesen Workspace gefunden; neue Sitzung gestartet.", "No se encontró una sesión anterior; se inició una nueva sesión.", "Aucune session précédente trouvée ; nouvelle session démarrée.", "Предыдущая сессия для рабочей области не найдена; начата новая.", "Nenhuma sessão anterior encontrada para este workspace; uma nova sessão foi iniciada.", "لم يتم العثور على جلسة سابقة لمساحة العمل هذه؛ تم بدء جلسة جديدة.", "Nessuna sessione precedente trovata per questo spazio di lavoro; avviata una nuova sessione.", "इस वर्कस्पेस के लिए कोई पिछला सत्र नहीं मिला; नया सत्र शुरू किया गया।", "Tidak ditemukan sesi sebelumnya untuk ruang kerja ini; sesi baru dimulai."]),
    ("Type option number or answer · Enter Submit · PgUp/PgDn Scroll · Esc Cancel", ["輸入選項編號或內容 · Enter 提交 · PgUp/PgDn 捲動 · Esc 取消", "番号または回答を入力 · Enter 送信 · PgUp/PgDn スクロール · Esc キャンセル", "번호 또는 답변 입력 · Enter 제출 · PgUp/PgDn 스크롤 · Esc 취소", "Nummer/Antwort eingeben · Enter Senden · Bild↑/↓ Scrollen · Esc", "Número o respuesta · Enter Enviar · RePág/AvPág Desplazar · Esc", "Option ou réponse · Entrée Envoyer · PgPréc/PgSuiv Défiler · Échap", "Номер или ответ · Enter Отправить · PgUp/PgDn Прокрутка · Esc", "Digite o número da opção ou resposta · Enter Enviar · PgUp/PgDn Rolar · Esc Cancelar", "اكتب رقم الخيار أو الإجابة · Enter إرسال · PgUp/PgDn تمرير · Esc إلغاء", "Digita il numero dell'opzione o la risposta · Enter Invia · PgUp/PgDn Scorri · Esc Annulla", "विकल्प संख्या या उत्तर लिखें · Enter सबमिट करें · PgUp/PgDn स्क्रॉल करें · Esc रद्द करें", "Ketik nomor opsi atau jawaban · Enter Kirim · PgUp/PgDn Gulir · Esc Batal"]),
    ("↑↓ Select · Enter Confirm · 1/y 2/a 3/r/Esc 4/n 5/s", ["↑↓ 選擇 · Enter 確認 · 快捷鍵 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 選択 · Enter 決定 · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 선택 · Enter 확인 · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Wählen · Enter Bestätigen · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Elegir · Enter Confirmar · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Choisir · Entrée Valider · 1/y 2/a 3/r/Échap 4/n 5/s", "↑↓ Выбор · Enter Подтвердить · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Selecionar · Enter Confirmar · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ تحديد · Enter تأكيد · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Seleziona · Enter Conferma · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ चुनें · Enter पुष्टि करें · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ Pilih · Enter Konfirmasi · 1/y 2/a 3/r/Esc 4/n 5/s"]),
    ("⠋ Compacting context in the background… (you can keep working; the result will be reported here)", ["⠋ 正在背景壓縮上下文…（可繼續工作，完成後會在此回報結果）", "⠋ バックグラウンドでコンテキストを圧縮中…（作業を続けられます）", "⠋ 백그라운드에서 컨텍스트를 압축하는 중… (계속 작업할 수 있습니다)", "⠋ Kontext wird im Hintergrund komprimiert… (Sie können weiterarbeiten)", "⠋ Compactando el contexto en segundo plano… (puedes seguir trabajando)", "⠋ Compaction du contexte en arrière-plan… (vous pouvez continuer)", "⠋ Сжатие контекста в фоне… (можно продолжать работу)", "⠋ Compactando contexto em segundo plano… (você pode continuar trabalhando; o resultado será informado aqui)", "⠋ جارٍ ضغط السياق في الخلفية… (يمكنك مواصلة العمل؛ سيتم الإبلاغ عن النتيجة هنا)", "⠋ Compattazione del contesto in background… (puoi continuare a lavorare; il risultato verrà segnalato qui)", "⠋ बैकग्राउंड में संदर्भ संक्षिप्त हो रहा है… (आप काम जारी रख सकते हैं; परिणाम यहाँ बताया जाएगा)", "⠋ Memadatkan konteks di latar belakang… (Anda dapat tetap bekerja; hasilnya akan dilaporkan di sini)"]),
    // Additional TUI command & fallback strings
    ("Active expert: (default assistant)", ["目前專家：（預設主助手）", "現在のエキスパート：（既定アシスタント）", "현재 전문가: (기본 어시스턴트)", "Aktiver Experte: (Standard-Assistent)", "Experto activo: (asistente predeterminado)", "Expert actif : (assistant par défaut)", "Активный эксперт: (основной ассистент)", "Especialista ativo: (assistente padrão)", "الخبير النشط: (المساعد الافتراضي)", "Esperto attivo: (assistente predefinito)", "सक्रिय विशेषज्ञ: (डिफ़ॉल्ट सहायक)", "Pakar aktif: (asisten default)"]),
    ("Built-in roles:", ["內建角色：", "組込ロール：", "기본 역할:", "Integrierte Rollen:", "Roles integrados:", "Rôles intégrés :", "Встроенные роли:", "Funções integradas:", "الأدوار المدمجة:", "Ruoli integrati:", "बिल्ट-इन भूमिकाएँ:", "Peran bawaan:"]),
    ("Custom ExpertPeers:", ["自訂專家：", "カスタムエキスパート：", "사용자 지정 전문가:", "Eigene Experten:", "Expertos personalizados:", "Experts personnalisés :", "Пользовательские эксперты:", "ExpertPeers personalizados:", "ExpertPeers مخصصة:", "ExpertPeers personalizzati:", "कस्टम ExpertPeers:", "ExpertPeers Kustom:"]),
    ("Return", ["返回", "戻る", "돌아가기", "Zurück", "Volver", "Retour", "Назад", "Voltar", "رجوع", "Torna", "वापस जाएँ", "Kembali"]),
    ("[retrying response stream]", ["[正在重試回應串流]", "[応答ストリームを再試行中]", "[응답 스트림 재시도 중]", "[Antwort-Stream wird erneut versucht]", "[reintentando flujo de respuesta]", "[nouvelle tentative du flux de réponse]", "[повторная попытка потока ответа]", "[tentando novamente o fluxo de resposta]", "[جارٍ إعادة محاولة بث الاستجابة]", "[nuovo tentativo del flusso di risposta]", "[रिस्पॉन्स स्ट्रीम का पुनः प्रयास किया जा रहा है]", "[mencoba ulang aliran respons]"]),
    ("[reasoning]", ["[思考過程]", "[思考]", "[추론]", "[Denkprozess]", "[razonamiento]", "[réflexion]", "[рассуждения]", "[raciocínio]", "[الاستدلال]", "[ragionamento]", "[रीज़निंग]", "[penalaran]"]),
    ("Resuming session", ["正在恢復工作階段", "セッションを再開中", "세션 재개 중", "Sitzung wird fortgesetzt", "Reanudando sesión", "Reprise de la session", "Возобновление сессии", "Retomando sessão", "جارٍ استئناف الجلسة", "Ripresa della sessione in corso", "सत्र पुनः आरंभ हो रहा है", "Melanjutkan sesi"]),
    ("Active expert", ["目前專家", "現在のエキスパート", "현재 전문가", "Aktiver Experte", "Experto activo", "Expert actif", "Активный эксперт", "Especialista ativo", "الخبير النشط", "Esperto attivo", "सक्रिय विशेषज्ञ", "Pakar aktif"]),
    ("goal create error", ["建立目標失敗", "目標作成エラー", "목표 생성 오류", "Ziel-Erstellungsfehler", "Error al crear objetivo", "Erreur de création d'objectif", "Ошибка создания цели", "erro ao criar meta", "خطأ في إنشاء الهدف", "errore di creazione obiettivo", "लक्ष्य बनाने में त्रुटि", "kesalahan membuat tujuan"]),
    ("goal status error", ["取得目標狀態失敗", "目標状態エラー", "목표 상태 오류", "Ziel-Statusfehler", "Error de estado de objetivo", "Erreur d'état d'objectif", "Ошибка статуса цели", "erro de status da meta", "خطأ في حالة الهدف", "errore di stato obiettivo", "लक्ष्य स्थिति त्रुटि", "kesalahan status tujuan"]),
    ("sources add error", ["新增資料來源失敗", "ソース追加エラー", "소스 추가 오류", "Quellen-Hinzufügefehler", "Error al añadir fuente", "Erreur d'ajout de source", "Ошибка добавления источника", "erro ao adicionar fontes", "خطأ في إضافة المصادر", "errore nell'aggiunta delle fonti", "स्रोत जोड़ने में त्रुटि", "kesalahan menambahkan sumber"]),
    ("sources index error", ["索引資料來源失敗", "ソース索引エラー", "소스 인덱싱 오류", "Quellen-Indexfehler", "Error al indexar fuente", "Erreur d'indexation", "Ошибка индексации источника", "erro ao indexar fontes", "خطأ في فهرسة المصادر", "errore nell'indicizzazione delle fonti", "स्रोत इंडेक्स करने में त्रुटि", "kesalahan mengindeks sumber"]),
    ("sources search error", ["檢索資料來源失敗", "ソース検索エラー", "소스 검색 오류", "Quellen-Suchfehler", "Error al buscar fuentes", "Erreur de recherche", "Ошибка поиска источников", "erro ao pesquisar fontes", "خطأ في البحث في المصادر", "errore nella ricerca delle fonti", "स्रोत खोजने में त्रुटि", "kesalahan mencari sumber"]),
    ("mcp auth error", ["MCP 授權失敗", "MCP認証エラー", "MCP 인증 오류", "MCP-Auth-Fehler", "Error de autenticación MCP", "Erreur d'authentification MCP", "Ошибка авторизации MCP", "erro de autenticação MCP", "خطأ في مصادقة MCP", "errore di autenticazione MCP", "MCP प्रमाणीकरण त्रुटि", "kesalahan autentikasi MCP"]),
    ("failed to open vault", ["開啟金庫失敗", "Vaultを開けません", "Vault 열기 실패", "Vault konnte nicht geöffnet werden", "Error al abrir el almacén", "Impossible d'ouvrir le coffre", "Не удалось открыть хранилище", "falha ao abrir o cofre", "فشل فتح المخزن الآمن", "impossibile aprire il vault", "वॉल्ट खोलने में विफल", "gagal membuka brankas"]),
    ("MCP OAuth failed", ["MCP OAuth 授權失敗", "MCP OAuth認証に失敗", "MCP OAuth 인증 실패", "MCP OAuth fehlgeschlagen", "Error de OAuth MCP", "Échec OAuth MCP", "Ошибка MCP OAuth", "Falha no MCP OAuth", "فشل MCP OAuth", "MCP OAuth non riuscito", "MCP OAuth विफल रहा", "MCP OAuth gagal"]),
    ("here", ["此目錄", "ここ", "현재 폴더", "hier", "aquí", "ici", "здесь", "aqui", "هنا", "qui", "यहाँ", "di sini"]),
    ("(no messages yet)", ["（尚無訊息）", "（メッセージはまだありません）", "(아직 메시지 없음)", "(noch keine Nachrichten)", "(aún sin mensajes)", "(aucun message)", "(сообщений пока нет)", "(ainda sem mensagens)", "(لا توجد رسائل بعد)", "(nessun messaggio ancora)", "(अभी कोई संदेश नहीं है)", "(belum ada pesan)"]),
    ("+ New Session", ["+ 新對話", "+ 新しい会話", "+ 새 대화", "+ Neues Gespräch", "+ Nueva conversación", "+ Nouvelle conversation", "+ Новый диалог", "+ Nova sessão", "+ جلسة جديدة", "+ Nuova sessione", "+ नया सत्र", "+ Sesi Baru"]),
    ("Start a fresh conversation", ["開始全新的對話", "新しい会話を始める", "새 대화를 시작합니다", "Ein neues Gespräch beginnen", "Empezar una conversación nueva", "Commencer une nouvelle conversation", "Начать новый диалог", "Iniciar uma nova conversa", "بدء محادثة جديدة تمامًا", "Avvia una nuova conversazione", "नई बातचीत शुरू करें", "Mulai percakapan baru"]),
    ("Start a new isolated conversation in the current workspace.", ["在目前的工作區開始一段全新的獨立對話。", "現在のワークスペースで独立した新しい会話を始めます。", "현재 작업 공간에서 독립된 새 대화를 시작합니다.", "Beginnt ein neues, eigenständiges Gespräch im aktuellen Arbeitsbereich.", "Empieza una conversación nueva e independiente en el espacio de trabajo actual.", "Commence une nouvelle conversation indépendante dans l'espace de travail actuel.", "Начинает новый отдельный диалог в текущей рабочей папке.", "Iniciar uma nova conversa isolada no workspace atual.", "بدء محادثة معزولة جديدة في مساحة العمل الحالية.", "Avvia una nuova conversazione isolata nell'area di lavoro corrente.", "वर्तमान वर्कस्पेस में एक नई अलग बातचीत शुरू करें।", "Mulai percakapan terisolasi baru di ruang kerja saat ini."]),
    ("Sessions (Ctrl+O)", ["對話清單 (Ctrl+O)", "会話一覧 (Ctrl+O)", "대화 목록 (Ctrl+O)", "Gespräche (Ctrl+O)", "Conversaciones (Ctrl+O)", "Conversations (Ctrl+O)", "Диалоги (Ctrl+O)", "Sessões (Ctrl+O)", "الجلسات (Ctrl+O)", "Sessioni (Ctrl+O)", "सत्र (Ctrl+O)", "Sesi (Ctrl+O)"]),
    ("Turn running: browse & copy IDs now; switch once finished.", ["回覆進行中：可瀏覽和複製 ID，結束後再切換。", "応答中：一覧と ID のコピーはできます。切り替えは完了後にできます。", "응답 중: 목록 보기와 ID 복사는 가능하며, 끝난 뒤 전환할 수 있습니다.", "Antwort läuft: Ansehen und IDs kopieren geht jetzt, Wechseln danach.", "Respuesta en curso: puedes ver y copiar ID; podrás cambiar al terminar.", "Réponse en cours : consultez et copiez les ID, changez une fois terminé.", "Идёт ответ: можно смотреть и копировать ID, переключение — после завершения.", "Turno em execução: navegue e copie os IDs agora; troque após concluir.", "الجولة قيد التشغيل: تصفّح المعرّفات وانسخها الآن؛ بدّل عند الانتهاء.", "Turno in corso: sfoglia e copia gli ID ora; cambia al termine.", "टर्न चल रहा है: अभी ID देखें और कॉपी करें; पूरा होने पर स्विच करें।", "Giliran berjalan: telusuri & salin ID sekarang; beralih setelah selesai."]),
    ("Context compaction panicked unexpectedly.", ["壓縮上下文意外中斷。", "コンテキストの圧縮が予期せず中断しました。", "컨텍스트 압축이 예기치 않게 중단되었습니다.", "Das Verdichten des Kontexts ist unerwartet abgebrochen.", "La compactación del contexto se interrumpió de forma inesperada.", "Le compactage du contexte s'est interrompu de façon inattendue.", "Сжатие контекста неожиданно прервалось.", "A compactação de contexto falhou inesperadamente.", "توقف ضغط السياق بشكل غير متوقع بسبب خطأ فادح.", "La compattazione del contesto si è arrestata in modo imprevisto.", "संदर्भ संकुचन अप्रत्याशित रूप से क्रैश हो गया।", "Pemadatan konteks terhenti secara tak terduga."]),
    ("Ask another side question, or press Ctrl+P to promote…", ["繼續臨時提問，或按 Ctrl+P 轉為正式對話…", "続けて質問するか、Ctrl+P で会話に変換…", "추가 질문을 입력하거나 Ctrl+P 로 대화로 전환…", "Weitere Zwischenfrage oder Ctrl+P für ein eigenes Gespräch…", "Otra pregunta aparte, o Ctrl+P para convertirla en conversación…", "Autre question en aparté, ou Ctrl+P pour en faire une conversation…", "Ещё вопрос или Ctrl+P, чтобы сделать из него диалог…", "Faça outra pergunta paralela ou pressione Ctrl+P para promover…", "اطرح سؤالاً جانبيًا آخر، أو اضغط Ctrl+P للترقية…", "Fai un'altra domanda parallela o premi Ctrl+P per promuovere…", "एक और साइड प्रश्न पूछें, या प्रमोट करने के लिए Ctrl+P दबाएँ…", "Ajukan pertanyaan sampingan lain, atau tekan Ctrl+P untuk mempromosikan…"]),
    ("Type a side question and press Enter…", ["輸入臨時問題後按 Enter…", "質問を入力して Enter…", "질문을 입력하고 Enter…", "Zwischenfrage eingeben und Enter drücken…", "Escribe una pregunta aparte y pulsa Enter…", "Saisissez une question en aparté puis Entrée…", "Введите вопрос и нажмите Enter…", "Digite uma pergunta paralela e pressione Enter…", "اكتب سؤالاً جانبيًا واضغط على Enter…", "Scrivi una domanda a margine e premi Enter…", "कोई साइड प्रश्न लिखें और Enter दबाएं…", "Ketik pertanyaan sampingan dan tekan Enter…"]),
    ("/btw · Side Question · Not saved to chat", ["/btw · 臨時提問 · 不寫入對話", "/btw · 別件の質問 · 会話には残りません", "/btw · 별도 질문 · 대화에 저장되지 않음", "/btw · Zwischenfrage · Nicht im Gespräch gespeichert", "/btw · Pregunta aparte · No se guarda en el chat", "/btw · Question en aparté · Non enregistrée", "/btw · Отдельный вопрос · Не сохраняется в диалоге", "/btw · Pergunta paralela · Não salva no chat", "/btw · سؤال جانبي · غير محفوظ في الدردشة", "/btw · Domanda parallela · Non salvata nella chat", "/btw · साइड प्रश्न · चैट में सहेजा नहीं गया", "/btw · Pertanyaan Sampingan · Tidak disimpan ke chat"]),
    ("Copied", ["已複製", "コピーしました", "복사됨", "Kopiert", "Copiado", "Copié", "Скопировано", "Copiado", "تم النسخ", "Copiato", "कॉपी किया गया", "Disalin"]),
    ("Q: ", ["問：", "質問：", "질문: ", "F: ", "P: ", "Q : ", "В: ", "P: ", "س: ", "D: ", "प्र: ", "T: "]),
    ("Answering with current conversation context…", ["正在根據目前對話回答…", "現在の会話をもとに回答中…", "현재 대화를 바탕으로 답변 중…", "Antwortet anhand des aktuellen Gesprächs…", "Respondiendo con el contexto de esta conversación…", "Réponse à partir de la conversation en cours…", "Отвечаю с учётом текущего диалога…", "Respondendo com o contexto atual da conversa…", "جارٍ الرد باستخدام سياق المحادثة الحالي…", "Risposta con il contesto attuale della conversazione…", "वर्तमान वार्तालाप संदर्भ के साथ उत्तर दिया जा रहा है…", "Menjawab dengan konteks percakapan saat ini…"]),
    ("PgUp/PgDn scroll", ["PgUp/PgDn 捲動", "PgUp/PgDn スクロール", "PgUp/PgDn 스크롤", "PgUp/PgDn blättern", "PgUp/PgDn desplazar", "PgUp/PgDn défiler", "PgUp/PgDn прокрутка", "PgUp/PgDn rolar", "PgUp/PgDn للتمرير", "PgUp/PgDn scorri", "PgUp/PgDn स्क्रॉल करें", "PgUp/PgDn gulir"]),
    ("Answering (main chat unaffected) · Esc Cancel", ["正在回答（不影響主對話）· Esc 取消", "回答中（元の会話には影響しません）· Esc 中止", "답변 중 (기존 대화에 영향 없음) · Esc 취소", "Antwortet (Gespräch bleibt unberührt) · Esc Abbrechen", "Respondiendo (no afecta al chat) · Esc Cancelar", "Réponse en cours (sans effet sur la conversation) · Esc Annuler", "Отвечаю (диалог не меняется) · Esc Отмена", "Respondendo (chat principal inalterado) · Esc Cancelar", "جارٍ الرد (الدردشة الرئيسية غير متأثرة) · Esc إلغاء", "Risposta in corso (chat principale invariata) · Esc Annulla", "उत्तर दिया जा रहा है (मुख्य चैट अप्रभावित) · Esc रद्द करें", "Menjawab (chat utama tidak terpengaruh) · Esc Batal"]),
    ("Enter Ask another · Ctrl+P Promote to chat · Ctrl+Y Copy · PgUp/PgDn Scroll · Esc Close", ["Enter 繼續提問 · Ctrl+P 轉為對話 · Ctrl+Y 複製 · PgUp/PgDn 捲動 · Esc 關閉", "Enter 続けて質問 · Ctrl+P 会話に変換 · Ctrl+Y コピー · PgUp/PgDn スクロール · Esc 閉じる", "Enter 추가 질문 · Ctrl+P 대화로 전환 · Ctrl+Y 복사 · PgUp/PgDn 스크롤 · Esc 닫기", "Enter Weitere Frage · Ctrl+P Als Gespräch · Ctrl+Y Kopieren · PgUp/PgDn Blättern · Esc Schließen", "Enter Otra pregunta · Ctrl+P Pasar a chat · Ctrl+Y Copiar · PgUp/PgDn Desplazar · Esc Cerrar", "Entrée Autre question · Ctrl+P En conversation · Ctrl+Y Copier · PgUp/PgDn Défiler · Esc Fermer", "Enter Ещё вопрос · Ctrl+P В диалог · Ctrl+Y Копировать · PgUp/PgDn Прокрутка · Esc Закрыть", "Enter Perguntar outro · Ctrl+P Promover para o chat · Ctrl+Y Copiar · PgUp/PgDn Rolar · Esc Fechar", "Enter اسأل سؤالًا آخر · Ctrl+P ترقية إلى الدردشة · Ctrl+Y نسخ · PgUp/PgDn تمرير · Esc إغلاق", "Enter Chiedi altro · Ctrl+P Promuovi nella chat · Ctrl+Y Copia · PgUp/PgDn Scorri · Esc Chiudi", "Enter दूसरा पूछें · Ctrl+P चैट में भेजें · Ctrl+Y कॉपी करें · PgUp/PgDn स्क्रॉल · Esc बंद करें", "Enter Tanya lagi · Ctrl+P Jadikan chat · Ctrl+Y Salin · PgUp/PgDn Gulir · Esc Tutup"]),
    ("Enter Retry · Esc Close", ["Enter 重試 · Esc 關閉", "Enter 再試行 · Esc 閉じる", "Enter 다시 시도 · Esc 닫기", "Enter Erneut · Esc Schließen", "Enter Reintentar · Esc Cerrar", "Entrée Réessayer · Esc Fermer", "Enter Повторить · Esc Закрыть", "Enter Tentar novamente · Esc Fechar", "Enter إعادة المحاولة · Esc إغلاق", "Enter Riprova · Esc Chiudi", "Enter पुनः प्रयास करें · Esc बंद करें", "Enter Coba lagi · Esc Tutup"]),
    ("Enter Ask · Esc Close", ["Enter 提問 · Esc 關閉", "Enter 質問 · Esc 閉じる", "Enter 질문 · Esc 닫기", "Enter Fragen · Esc Schließen", "Enter Preguntar · Esc Cerrar", "Entrée Demander · Esc Fermer", "Enter Спросить · Esc Закрыть", "Enter Perguntar · Esc Fechar", "Enter اسأل · Esc إغلاق", "Enter Chiedi · Esc Chiudi", "Enter पूछें · Esc बंद करें", "Enter Tanya · Esc Tutup"]),
    ("Confirm delete session? Press Ctrl+D again to permanently delete, or any other key to cancel.", ["確定刪除此對話？再按一次 Ctrl+D 永久刪除，按其他鍵取消。", "この会話を削除しますか？もう一度 Ctrl+D で完全に削除、他のキーで取り消します。", "이 대화를 삭제할까요? Ctrl+D 를 한 번 더 누르면 영구 삭제되며, 다른 키를 누르면 취소됩니다.", "Gespräch löschen? Ctrl+D erneut löscht es endgültig, jede andere Taste bricht ab.", "¿Eliminar la conversación? Pulsa Ctrl+D otra vez para eliminarla del todo, u otra tecla para cancelar.", "Supprimer la conversation ? Ctrl+D à nouveau pour supprimer définitivement, une autre touche pour annuler.", "Удалить диалог? Ctrl+D ещё раз — удалить навсегда, другая клавиша — отмена.", "Confirmar exclusão da sessão? Pressione Ctrl+D novamente para excluir permanentemente ou qualquer outra tecla para cancelar.", "هل تؤكد حذف الجلسة؟ اضغط Ctrl+D مرة أخرى للحذف النهائي، أو أي مفتاح آخر للإلغاء.", "Confermare l'eliminazione della sessione? Premi di nuovo Ctrl+D per eliminare definitivamente, o un altro tasto per annullare.", "सत्र हटाने की पुष्टि करें? स्थायी रूप से हटाने के लिए Ctrl+D फिर दबाएँ, या रद्द करने के लिए कोई अन्य कुंजी दबाएँ।", "Konfirmasi hapus sesi? Tekan Ctrl+D lagi untuk menghapus secara permanen, atau tombol lain untuk membatalkan."]),
    ("↑↓ Browse · Type to filter · Ctrl+Y Copy ID · Esc Close", ["↑↓ 瀏覽 · 輸入篩選 · Ctrl+Y 複製 ID · Esc 關閉", "↑↓ 閲覧 · 入力で絞り込み · Ctrl+Y ID コピー · Esc 閉じる", "↑↓ 탐색 · 입력하여 필터 · Ctrl+Y ID 복사 · Esc 닫기", "↑↓ Ansehen · Tippen filtert · Ctrl+Y ID kopieren · Esc Schließen", "↑↓ Ver · Escribe para filtrar · Ctrl+Y Copiar ID · Esc Cerrar", "↑↓ Parcourir · Saisir pour filtrer · Ctrl+Y Copier l'ID · Esc Fermer", "↑↓ Просмотр · Ввод — фильтр · Ctrl+Y Копировать ID · Esc Закрыть", "↑↓ Navegar · Digite para filtrar · Ctrl+Y Copiar ID · Esc Fechar", "↑↓ تصفّح · اكتب للتصفية · Ctrl+Y نسخ المعرّف · Esc إغلاق", "↑↓ Sfoglia · Digita per filtrare · Ctrl+Y Copia ID · Esc Chiudi", "↑↓ ब्राउज़ करें · फ़िल्टर करने के लिए टाइप करें · Ctrl+Y ID कॉपी करें · Esc बंद करें", "↑↓ Jelajahi · Ketik untuk memfilter · Ctrl+Y Salin ID · Esc Tutup"]),
    ("↑↓ Select · Type to filter · Enter Switch · Ctrl+Y Copy ID · Ctrl+D Delete · Esc Cancel", ["↑↓ 選擇 · 輸入篩選 · Enter 切換 · Ctrl+Y 複製 ID · Ctrl+D 刪除 · Esc 取消", "↑↓ 選択 · 入力で絞り込み · Enter 切替 · Ctrl+Y ID コピー · Ctrl+D 削除 · Esc 取消", "↑↓ 선택 · 입력하여 필터 · Enter 전환 · Ctrl+Y ID 복사 · Ctrl+D 삭제 · Esc 취소", "↑↓ Wählen · Tippen filtert · Enter Wechseln · Ctrl+Y ID kopieren · Ctrl+D Löschen · Esc Abbrechen", "↑↓ Elegir · Escribe para filtrar · Enter Cambiar · Ctrl+Y Copiar ID · Ctrl+D Eliminar · Esc Cancelar", "↑↓ Choisir · Saisir pour filtrer · Entrée Ouvrir · Ctrl+Y Copier l'ID · Ctrl+D Supprimer · Esc Annuler", "↑↓ Выбор · Ввод — фильтр · Enter Открыть · Ctrl+Y Копировать ID · Ctrl+D Удалить · Esc Отмена", "↑↓ Selecionar · Digite para filtrar · Enter Alternar · Ctrl+Y Copiar ID · Ctrl+D Excluir · Esc Cancelar", "↑↓ تحديد · اكتب للتصفية · Enter تبديل · Ctrl+Y نسخ المعرّف · Ctrl+D حذف · Esc إلغاء", "↑↓ Seleziona · Digita per filtrare · Enter Cambia · Ctrl+Y Copia ID · Ctrl+D Elimina · Esc Annulla", "↑↓ चुनें · फ़िल्टर करने के लिए टाइप करें · Enter बदलें · Ctrl+Y ID कॉपी करें · Ctrl+D हटाएँ · Esc रद्द करें", "↑↓ Pilih · Ketik untuk memfilter · Enter Beralih · Ctrl+Y Salin ID · Ctrl+D Hapus · Esc Batal"]),
    ("Promoted /btw side question to formal conversation", ["已將臨時提問轉為正式對話", "質問を通常の会話に変換しました", "별도 질문을 대화로 전환했습니다", "Zwischenfrage ist jetzt ein eigenes Gespräch", "La pregunta aparte es ahora una conversación", "La question en aparté est devenue une conversation", "Вопрос стал отдельным диалогом", "Pergunta paralela /btw promovida a conversa formal", "تمت ترقية السؤال الجانبي /btw إلى محادثة رسمية", "Domanda laterale /btw promossa a conversazione formale", "/btw साइड प्रश्न को औपचारिक वार्तालाप में बदला गया", "Pertanyaan sampingan /btw dinaikkan menjadi percakapan resmi"]),
    ("Created formal conversation", ["已建立正式對話", "会話を作成しました", "대화를 만들었습니다", "Gespräch erstellt", "Conversación creada", "Conversation créée", "Диалог создан", "Conversa formal criada", "تم إنشاء محادثة رسمية", "Conversazione formale creata", "औपचारिक बातचीत बनाई गई", "Percakapan formal dibuat"]),
    ("(current turn is still running; press Ctrl+O once finished)", ["（目前回覆仍在進行，結束後按 Ctrl+O 切換）", "（応答中です。完了後に Ctrl+O で切り替えられます）", "(응답이 진행 중입니다. 끝나면 Ctrl+O 를 누르세요)", "(Die Antwort läuft noch; danach Ctrl+O drücken)", "(la respuesta sigue en curso; pulsa Ctrl+O al terminar)", "(réponse en cours ; appuyez sur Ctrl+O une fois terminé)", "(ответ ещё идёт; затем нажмите Ctrl+O)", "(o turno atual ainda está em execução; pressione Ctrl+O quando terminar)", "(الدور الحالي لا يزال قيد التشغيل؛ اضغط Ctrl+O عند الانتهاء)", "(il turno corrente è ancora in esecuzione; premi Ctrl+O al termine)", "(वर्तमान टर्न अभी चल रहा है; समाप्त होने पर Ctrl+O दबाएँ)", "(giliran saat ini masih berjalan; tekan Ctrl+O setelah selesai)"]),
    ("Copied session ID", ["已複製對話 ID", "会話 ID をコピーしました", "대화 ID 를 복사했습니다", "Gesprächs-ID kopiert", "ID de la conversación copiado", "ID de la conversation copié", "ID диалога скопирован", "ID da sessão copiado", "تم نسخ معرّف الجلسة", "ID sessione copiato", "सत्र ID कॉपी किया गया", "ID sesi disalin"]),
    ("Cannot delete a session while a turn is running.", ["回覆進行中，無法刪除對話。", "応答中は会話を削除できません。", "응답 중에는 대화를 삭제할 수 없습니다.", "Während einer Antwort lässt sich kein Gespräch löschen.", "No se puede eliminar una conversación mientras hay una respuesta en curso.", "Impossible de supprimer une conversation pendant une réponse.", "Нельзя удалить диалог, пока идёт ответ.", "Não é possível excluir uma sessão enquanto um turno está em andamento.", "لا يمكن حذف جلسة أثناء تشغيل دور.", "Impossibile eliminare una sessione mentre è in corso un turno.", "टर्न चलते समय सत्र नहीं हटाया जा सकता।", "Tidak dapat menghapus sesi saat giliran sedang berjalan."]),
    ("Deleted session", ["已刪除對話", "会話を削除しました", "대화를 삭제했습니다", "Gespräch gelöscht", "Conversación eliminada", "Conversation supprimée", "Диалог удалён", "Sessão excluída", "تم حذف الجلسة", "Sessione eliminata", "सत्र हटाया गया", "Sesi dihapus"]),
    ("Cannot switch sessions while a turn is running. Press Esc to stop the turn first.", ["回覆進行中，無法切換對話。請等待結束或先按 Esc 停止。", "応答中は会話を切り替えられません。先に Esc で停止してください。", "응답 중에는 대화를 전환할 수 없습니다. 먼저 Esc 로 중지하세요.", "Während einer Antwort ist kein Wechsel möglich. Erst mit Esc stoppen.", "No se puede cambiar de conversación mientras hay una respuesta en curso. Pulsa Esc para detenerla.", "Impossible de changer de conversation pendant une réponse. Appuyez d'abord sur Esc.", "Нельзя сменить диалог, пока идёт ответ. Сначала нажмите Esc.", "Não é possível alternar de sessão enquanto um turno está em andamento. Pressione Esc para parar o turno primeiro.", "لا يمكن تبديل الجلسات أثناء تشغيل دور. اضغط Esc لإيقاف الدور أولاً.", "Impossibile cambiare sessione mentre è in corso un turno. Premi Esc per interrompere prima il turno.", "टर्न चलते समय सत्र नहीं बदला जा सकता। पहले टर्न रोकने के लिए Esc दबाएँ।", "Tidak dapat beralih sesi saat giliran sedang berjalan. Tekan Esc untuk menghentikan giliran terlebih dahulu."]),
    ("just now", ["剛剛", "たった今", "방금", "gerade eben", "ahora mismo", "à l'instant", "только что", "agora mesmo", "الآن", "proprio ora", "अभी", "baru saja"]),
    ("yesterday", ["昨天", "昨日", "어제", "gestern", "ayer", "hier", "вчера", "ontem", "أمس", "ieri", "कल", "kemarin"]),
    ("Running", ["執行中", "実行中", "실행 중", "läuft", "en curso", "en cours", "выполняется", "Em execução", "قيد التشغيل", "In esecuzione", "चल रहा है", "Berjalan"]),
    ("Ask about this chat without interrupting the task or polluting history. After Nola answers, press Ctrl+P to promote into a formal conversation.", ["不打斷目前工作，也不寫入對話，隨時提問。Nola 回答後，按 Ctrl+P 可轉為正式對話。", "作業を止めず、会話にも残さずに質問できます。回答後に Ctrl+P を押すと会話に変換できます。", "작업을 멈추거나 대화에 남기지 않고 질문하세요. 답변 후 Ctrl+P 로 대화로 전환할 수 있습니다.", "Frag etwas zum Gespräch, ohne die Arbeit zu unterbrechen oder den Verlauf zu füllen. Danach macht Ctrl+P daraus ein eigenes Gespräch.", "Pregunta sobre este chat sin interrumpir la tarea ni llenar el historial. Tras la respuesta, Ctrl+P lo convierte en una conversación.", "Posez une question sans interrompre la tâche ni charger l'historique. Après la réponse, Ctrl+P en fait une conversation.", "Задайте вопрос, не прерывая работу и не засоряя историю. После ответа Ctrl+P превратит его в диалог.", "Pergunte sobre este chat sem interromper a tarefa nem poluir o histórico. Depois que Nola responder, pressione Ctrl+P para promover a uma conversa formal.", "اسأل عن هذه الدردشة دون مقاطعة المهمة أو تلويث السجل. بعد أن يجيب Nola، اضغط Ctrl+P لترقيتها إلى محادثة رسمية.", "Chiedi informazioni su questa chat senza interrompere l'attività o sporcare la cronologia. Dopo la risposta di Nola, premi Ctrl+P per promuoverla a conversazione formale.", "कार्य में बाधा डाले या इतिहास को प्रभावित किए बिना इस चैट के बारे में पूछें। Nola के उत्तर देने के बाद, औपचारिक वार्तालाप में प्रमोट करने के लिए Ctrl+P दबाएँ।", "Tanyakan tentang chat ini tanpa mengganggu tugas atau mengotori riwayat. Setelah Nola menjawab, tekan Ctrl+P untuk menjadikannya percakapan resmi."]),
];

fn lookup_catalog(en: &str, locale: TuiLocale) -> Option<&'static str> {
    let idx = (locale as usize).checked_sub(2)?;
    CATALOG.iter().find(|(k, _)| *k == en).map(|(_, row)| row[idx])
}

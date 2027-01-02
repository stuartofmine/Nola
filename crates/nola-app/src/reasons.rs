// SPDX-License-Identifier: AGPL-3.0-only
//! Why something failed, in the language of the person who reads it. Core writes a
//! reason once, in English, and every client shows what this module makes of it.

use crate::orchestrator::{COPY_IS_GONE, UPSTREAM_STOPPED};
use crate::tui::i18n::TuiLocale;

const NO_MODEL: [&str; 14] = [
    "No model is set up for this conversation.", "这个会话还没有可用的模型。", "這個對話還沒有可用的模型。", "この会話で使えるモデルが設定されていません。", "이 대화에 사용할 모델이 설정되지 않았습니다.",
    "Für diese Unterhaltung ist kein Modell eingerichtet.", "Esta conversación no tiene ningún modelo configurado.", "Aucun modèle n’est configuré pour cette conversation.", "Для этого разговора не настроена модель.",
    "Nenhum modelo está configurado para esta conversa.", "لم يُعَد أي نموذج لهذه المحادثة.", "Nessun modello è configurato per questa conversazione.", "इस बातचीत के लिए कोई मॉडल सेट नहीं है।", "Belum ada model yang disiapkan untuk percakapan ini.",
];

pub(crate) const BUSY: [&str; 14] = [
    "The chat is changing. Wait for the current task to finish and try again.",
    "会话正在更新，请等当前任务结束后重试。", "對話正在更新，請等目前的工作結束後再試。",
    "会話を更新中です。タスクの完了後にもう一度お試しください。", "대화가 업데이트 중입니다. 현재 작업이 끝난 후 다시 시도하세요.",
    "Der Chat wird aktualisiert. Versuche es nach der aktuellen Aufgabe erneut.",
    "El chat se está actualizando. Vuelve a intentarlo al terminar la tarea.",
    "La discussion est en cours de mise à jour. Réessayez une fois la tâche terminée.",
    "Чат обновляется. Повторите попытку после завершения задачи.", "O chat está mudando. Aguarde a tarefa atual terminar e tente novamente.", "المحادثة قيد التحديث. انتظر انتهاء المهمة الحالية وحاول مرة أخرى.", "La chat è in aggiornamento. Attendi la fine dell'attività corrente e riprova.", "चैट अपडेट हो रही है। वर्तमान कार्य समाप्त होने की प्रतीक्षा करें और फिर प्रयास करें।", "Obrolan sedang berubah. Tunggu tugas saat ini selesai lalu coba lagi.",
];

const PAUSED: [&str; 14] = [
    "This Bot is paused. Turn it on to continue the chat.", "这个 Bot 已暂停。启用后即可继续对话。", "這個 Bot 已暫停。啟用後即可繼續對話。",
    "この Bot は一時停止中です。有効にすると会話を続けられます。", "이 Bot은 일시 중지되었습니다. 다시 켜면 대화를 계속할 수 있습니다.",
    "Dieser Bot ist pausiert. Aktiviere ihn, um weiterzuchatten.", "Este Bot está en pausa. Actívalo para seguir con el chat.",
    "Ce Bot est en pause. Activez-le pour poursuivre la discussion.", "Этот бот приостановлен. Включите его, чтобы продолжить чат.",
    "Este Bot está pausado. Ative-o para continuar a conversa.", "هذا الـ Bot متوقف مؤقتًا. فعّله لمتابعة المحادثة.",
    "Questo Bot è in pausa. Attivalo per continuare la chat.", "यह Bot रुका हुआ है। चैट जारी रखने के लिए इसे चालू करें।",
    "Bot ini dijeda. Aktifkan untuk melanjutkan obrolan.",
];

// Both a dropped connection and a missing terminal event interrupt the reply.
// Keep transport and framing details in the canonical error's debug_detail.
const STREAM_INTERRUPTED: [&str; 14] = [
    "The reply was interrupted. Check your connection and try again.",
    "回复中断，请检查网络连接后重试。",
    "回覆中斷，請檢查網路連線後再試。",
    "応答が途中で途切れました。ネットワーク接続を確認し、もう一度お試しください。",
    "답변이 중간에 끊겼습니다. 네트워크 연결을 확인한 후 다시 시도하세요.",
    "Die Antwort wurde unterbrochen. Prüfe deine Internetverbindung und versuche es erneut.",
    "La respuesta se interrumpió. Comprueba tu conexión y vuelve a intentarlo.",
    "La réponse a été interrompue. Vérifiez votre connexion et réessayez.",
    "Получение ответа прервалось. Проверьте подключение к сети и повторите попытку.",
    "A resposta foi interrompida. Verifique sua conexão e tente novamente.",
    "انقطع الرد. تحقّق من اتصالك بالإنترنت وحاول مرة أخرى.",
    "La risposta si è interrotta. Controlla la connessione e riprova.",
    "जवाब बीच में रुक गया। अपना इंटरनेट कनेक्शन जाँचें और फिर से कोशिश करें।",
    "Balasan terputus. Periksa koneksi internet Anda dan coba lagi.",
];

pub(crate) const ALREADY_SENT: &str = "This message was already sent.";

pub(crate) fn admission_conflict(error: &nola_store::StoreError, locale: TuiLocale) -> Option<String> {
    match error {
        nola_store::StoreError::Conflict(code) if code == ALREADY_SENT => Some(locale.pick([
            ALREADY_SENT, "这条消息已经发送。", "這則訊息已傳送。", "このメッセージは送信済みです。",
            "이미 보낸 메시지입니다.", "Diese Nachricht wurde bereits gesendet.", "Este mensaje ya se envió.",
            "Ce message a déjà été envoyé.", "Это сообщение уже отправлено.", "Esta mensagem já foi enviada.",
            "أُرسلت هذه الرسالة من قبل.", "Questo messaggio è già stato inviato.",
            "यह संदेश पहले ही भेजा जा चुका है।", "Pesan ini sudah dikirim.",
        ]).to_owned()),
        nola_store::StoreError::Conflict(code) if matches!(code.as_str(), "submission_conflict" | "revision_conflict") =>
            Some(submission_conflict(locale)),
        _ => None,
    }
}

/// What the index of a source holds and what it leaves out.
pub(crate) fn index_report(metadata: &serde_json::Value, locale: TuiLocale) -> Option<String> {
    use nola_modules::data_sources::{MAX_INDEX_FILES, MAX_INDEX_FILE_BYTES};
    let files = metadata["indexed_files"].as_u64().filter(|_| metadata["indexed_at_ms"].is_i64())?;
    let mut told = vec![locale.fmt([
        "Documents indexed: {n}.", "已收录 {n} 个文档。", "已收錄 {n} 份文件。", "登録済みの文書：{n} 件。", "색인한 문서: {n}개.", "Indexierte Dokumente: {n}.",
        "Documentos indexados: {n}.", "Documents indexés : {n}.", "Проиндексировано документов: {n}.", "Documentos indexados: {n}.",
        "المستندات المفهرسة: {n}.", "Documenti indicizzati: {n}.", "इंडेक्स किए गए दस्तावेज़: {n}।", "Dokumen terindeks: {n}.",
    ], &[("{n}", &files.to_string())])];
    let (most, size) = (MAX_INDEX_FILES.to_string(), (MAX_INDEX_FILE_BYTES >> 20).to_string());
    for (key, text) in [
        ("more_files", [
            "Only the first {most} files are indexed.", "只收录前 {most} 个文件。", "只收錄前 {most} 個檔案。", "登録されるのは最初の {most} ファイルだけです。", "처음 {most}개 파일만 색인합니다.",
            "Nur die ersten {most} Dateien werden indexiert.", "Solo se indexan los primeros {most} archivos.", "Seuls les {most} premiers fichiers sont indexés.",
            "Индексируются только первые {most} файлов.", "Somente os primeiros {most} arquivos são indexados.", "تتم فهرسة أول {most} ملف فقط.",
            "Vengono indicizzati solo i primi {most} file.", "केवल पहली {most} फ़ाइलें इंडेक्स होती हैं।", "Hanya {most} berkas pertama yang diindeks.",
        ]),
        ("too_large", [
            "Left out because they are larger than {size} MB: {n}.", "超过 {size} MB 未收录：{n} 个。", "超過 {size} MB 未收錄：{n} 個。", "{size} MB を超えるため対象外：{n} 件。", "{size}MB를 넘어 제외됨: {n}개.",
            "Ausgelassen, weil größer als {size} MB: {n}.", "Omitidos por superar {size} MB: {n}.", "Exclus car ils dépassent {size} Mo : {n}.",
            "Пропущено из-за размера больше {size} МБ: {n}.", "Deixados de fora por passar de {size} MB: {n}.", "مستبعدة لأنها أكبر من {size} م.ب: {n}.",
            "Esclusi perché superano {size} MB: {n}.", "{size} MB से बड़ी होने के कारण छोड़ी गईं: {n}।", "Dilewati karena lebih dari {size} MB: {n}.",
        ]),
        ("cut", [
            "Too long, indexed only in part: {n}.", "内容过长，只收录了一部分：{n} 个。", "內容過長，只收錄一部分：{n} 個。", "長すぎるため一部だけ登録：{n} 件。", "너무 길어 일부만 색인함: {n}개.",
            "Zu lang, nur teilweise indexiert: {n}.", "Demasiado largos, indexados solo en parte: {n}.", "Trop longs, indexés en partie seulement : {n}.",
            "Слишком длинные, проиндексированы частично: {n}.", "Longos demais, indexados só em parte: {n}.", "طويلة جدًا، فُهرس جزء منها فقط: {n}.",
            "Troppo lunghi, indicizzati solo in parte: {n}.", "बहुत लंबे, केवल कुछ हिस्सा इंडेक्स हुआ: {n}।", "Terlalu panjang, hanya terindeks sebagian: {n}.",
        ]),
        ("unreadable", [
            "Without readable text: {n}.", "读不出文字：{n} 个。", "讀不出文字：{n} 個。", "文字を読み取れないもの：{n} 件。", "텍스트를 읽을 수 없음: {n}개.",
            "Ohne lesbaren Text: {n}.", "Sin texto legible: {n}.", "Sans texte lisible : {n}.", "Без читаемого текста: {n}.", "Sem texto legível: {n}.",
            "بلا نص قابل للقراءة: {n}.", "Senza testo leggibile: {n}.", "बिना पढ़ने योग्य टेक्स्ट के: {n}।", "Tanpa teks yang terbaca: {n}.",
        ]),
        ("left_out", [
            "Left out because the index is full: {n}.", "索引已满，未收录：{n} 个。", "索引已滿，未收錄：{n} 個。", "索引がいっぱいのため対象外：{n} 件。", "색인이 가득 차 제외됨: {n}개.",
            "Ausgelassen, weil der Index voll ist: {n}.", "Omitidos porque el índice está lleno: {n}.", "Exclus car l’index est plein : {n}.",
            "Пропущено, потому что индекс заполнен: {n}.", "Deixados de fora porque o índice está cheio: {n}.", "مستبعدة لأن الفهرس ممتلئ: {n}.",
            "Esclusi perché l’indice è pieno: {n}.", "इंडेक्स भर जाने के कारण छोड़े गए: {n}।", "Dilewati karena indeks penuh: {n}.",
        ]),
    ] {
        let Some(n) = metadata["index_limits"][key].as_u64() else { continue };
        told.push(locale.fmt(text, &[("{n}", &n.to_string()), ("{most}", &most), ("{size}", &size)]));
    }
    Some(told.join(if told[0].ends_with('。') { "" } else { " " }))
}

pub(crate) fn submission_conflict(locale: TuiLocale) -> String {
    locale.pick([
        "The message no longer matches this conversation. Reopen the conversation and check the message before sending.",
        "消息与当前会话不匹配。请重新打开会话，核对消息后再发送。",
        "訊息與目前的對話不符。請重新開啟對話，確認訊息後再傳送。",
        "このメッセージは現在の会話と一致しません。会話を開き直し、内容を確認してから送信してください。",
        "메시지가 현재 대화와 일치하지 않습니다. 대화를 다시 열고 메시지를 확인한 후 보내세요.",
        "Die Nachricht passt nicht mehr zu diesem Chat. Öffne den Chat erneut und prüfe die Nachricht vor dem Senden.",
        "El mensaje ya no coincide con esta conversación. Vuelve a abrirla y revisa el mensaje antes de enviarlo.",
        "Le message ne correspond plus à cette conversation. Rouvrez-la et vérifiez le message avant de l’envoyer.",
        "Сообщение не соответствует текущему чату. Откройте чат заново и проверьте сообщение перед отправкой.",
        "A mensagem não corresponde mais a esta conversa. Abra a conversa novamente e confira a mensagem antes de enviar.",
        "لا تتطابق الرسالة مع المحادثة الحالية. أعد فتح المحادثة وتحقق من الرسالة قبل إرسالها.",
        "Il messaggio non corrisponde più a questa conversazione. Riaprila e controlla il messaggio prima di inviarlo.",
        "संदेश इस बातचीत से मेल नहीं खाता। बातचीत दोबारा खोलें और भेजने से पहले संदेश जाँच लें।",
        "Pesan tidak sesuai dengan percakapan ini. Buka kembali percakapan dan periksa pesan sebelum mengirimnya.",
    ]).to_owned()
}

const INVALID_SOURCE_SELECTION: [&str; 14] = [
    "Invalid data source selection. Refresh the list and try again.",
    "数据源选择无效。请刷新列表后重试。", "資料來源選擇無效。請重新整理清單後再試。",
    "データソースの選択が無効です。一覧を更新してもう一度お試しください。",
    "선택한 데이터 소스가 유효하지 않습니다. 목록을 새로고침한 후 다시 시도하세요.",
    "Die Auswahl der Datenquellen ist ungültig. Aktualisiere die Liste und versuche es erneut.",
    "La selección de fuentes de datos no es válida. Actualiza la lista e inténtalo de nuevo.",
    "La sélection de sources de données est invalide. Actualisez la liste et réessayez.",
    "Неверно выбраны источники данных. Обновите список и повторите попытку.",
    "A seleção de fontes de dados é inválida. Atualize a lista e tente novamente.",
    "اختيار مصادر البيانات غير صالح. حدّث القائمة وحاول مجددًا.",
    "La selezione delle origini dati non è valida. Aggiorna l’elenco e riprova.",
    "डेटा स्रोत का चयन अमान्य है। सूची रीफ़्रेश करके फिर कोशिश करें।",
    "Pilihan sumber data tidak valid. Muat ulang daftar dan coba lagi.",
];

/// Reasons as Core writes them, with the words around one inserted name, path or number.
const UNREADABLE_CHAT: [&str; 14] = [
    nola_engine::loop_runner::UNREADABLE_CHAT,
    "Nola 无法加载这段会话的上下文。请新建会话继续。",
    "Nola 無法載入這段對話的上下文。請開啟新對話繼續。",
    "このチャットに保存されたコンテキストを読み込めません。新しいチャットで続けてください。",
    "저장된 대화 맥락을 불러올 수 없습니다. 새 대화에서 계속하세요.",
    "Nola konnte den gespeicherten Kontext dieses Chats nicht laden. Starte einen neuen Chat, um fortzufahren.",
    "Nola no pudo cargar el contexto guardado de este chat. Abre un chat nuevo para continuar.",
    "Nola n’a pas pu charger le contexte enregistré de cette discussion. Ouvrez une nouvelle discussion pour continuer.",
    "Не удалось загрузить сохранённый контекст чата. Чтобы продолжить, начните новый чат.",
    "O Nola não conseguiu carregar o contexto salvo desta conversa. Inicie outra conversa para continuar.",
    "تعذّر على Nola تحميل السياق المحفوظ لهذه المحادثة. ابدأ محادثة جديدة للمتابعة.",
    "Nola non ha potuto caricare il contesto salvato di questa chat. Apri una nuova chat per continuare.",
    "Nola इस चैट का सहेजा गया संदर्भ लोड नहीं कर सका। जारी रखने के लिए नई चैट शुरू करें।",
    "Nola tidak dapat memuat konteks yang tersimpan untuk obrolan ini. Mulai obrolan baru untuk melanjutkan.",
];

// Earlier v2 failures embedded the storage diagnostic in the displayed reason.
// Recognize only error fields. Keep the original events and partial replies intact.
const STORED_CONTEXT_ERRORS: [&str; 14] = [
        "The saved state of this conversation is unreadable: {}", "这个对话保存的状态无法读取：{}", "這個對話儲存的狀態無法讀取：{}", "この会話の保存状態を読み取れません：{}", "이 대화의 저장된 상태를 읽을 수 없습니다: {}",
        "Der gespeicherte Stand dieser Unterhaltung ist nicht lesbar: {}", "No se puede leer el estado guardado de esta conversación: {}", "L’état enregistré de cette conversation est illisible : {}", "Не удалось прочитать сохранённое состояние беседы: {}", "O estado salvo desta conversa está ilegível: {}", "الحالة المحفوظة لهذه المحادثة غير قابلة للقراءة: {}", "Lo stato salvato di questa conversazione non è leggibile: {}", "इस बातचीत की सहेजी गई स्थिति पढ़ी नहीं जा सकती: {}", "Status tersimpan dari percakapan ini tidak dapat dibaca: {}",
    ];

pub(crate) fn describe_failure(row: &mut serde_json::Value, locale: TuiLocale) {
    if row["status"] != "failed" || row["role"] != "assistant" { return; }
    let Some(error) = row["error"].as_str().filter(|s| !s.is_empty()) else { return };
    let message = if STORED_CONTEXT_ERRORS.iter().any(|pattern| values_in(pattern, error).is_some()) {
        locale.pick(UNREADABLE_CHAT).to_owned()
    } else {
        worker_failure(error, locale)
    };
    if error == message { return; }
    if row["content"] == error { row["content"] = message.clone().into(); }
    row["error"] = message.into();
}

const REASONS: &[(&str, [&str; 14])] = &[
    ("approval_required", [
        "A step needed your approval while you were away. To allow it, change the permissions of this task.", "有一步需要你批准，而你当时不在。要允许它，请调整这个任务的权限。", "有一步需要你核准，而你當時不在。要允許它，請調整這個任務的權限。", "不在の間に承認が必要な操作がありました。許可するには、このタスクの権限を変更してください。", "자리를 비운 동안 승인이 필요한 단계가 있었습니다. 허용하려면 이 작업의 권한을 바꾸세요.", "Ein Schritt brauchte deine Genehmigung, während du weg warst. Ändere die Berechtigungen dieser Aufgabe, um ihn zu erlauben.", "Un paso necesitaba tu aprobación mientras no estabas. Para permitirlo, cambia los permisos de esta tarea.", "Une étape attendait votre approbation en votre absence. Pour l’autoriser, modifiez les autorisations de cette tâche.", "Пока вас не было, одному шагу потребовалось разрешение. Чтобы разрешить его, измените права этой задачи.", "Uma etapa precisou da sua aprovação enquanto você estava ausente. Para permiti-la, altere as permissões desta tarefa.", "احتاجت خطوة إلى موافقتك أثناء غيابك. للسماح بها، غيّر أذونات هذه المهمة.", "Un passaggio richiedeva la tua approvazione mentre non c’eri. Per consentirlo, cambia i permessi di questa attività.", "आपकी अनुपस्थिति में एक चरण को आपकी अनुमति चाहिए थी। उसे अनुमति देने के लिए इस कार्य की अनुमतियाँ बदलें।", "Satu langkah memerlukan persetujuan saat Anda tidak ada. Untuk mengizinkannya, ubah izin tugas ini.",
    ]),
    ("automation requires approval", [
        "This task has not been approved yet.", "这个任务还没有获得批准。", "這個任務還沒有獲得核准。", "このタスクはまだ承認されていません。", "이 작업은 아직 승인되지 않았습니다.", "Diese Aufgabe ist noch nicht genehmigt.", "Esta tarea aún no está aprobada.", "Cette tâche n’est pas encore approuvée.", "Эта задача ещё не разрешена.", "Esta tarefa ainda não foi aprovada.", "لم تتم الموافقة على هذه المهمة بعد.", "Questa attività non è ancora stata approvata.", "इस कार्य को अभी तक अनुमति नहीं मिली है।", "Tugas ini belum disetujui.",
    ]),
    ("shell capability revoked or not authorized for this automation", [
        "This task may not run commands.", "这个任务没有执行命令的权限。", "這個任務沒有執行指令的權限。", "このタスクにはコマンドを実行する権限がありません。", "이 작업에는 명령을 실행할 권한이 없습니다.", "Diese Aufgabe darf keine Befehle ausführen.", "Esta tarea no puede ejecutar comandos.", "Cette tâche n’a pas le droit d’exécuter des commandes.", "Этой задаче нельзя выполнять команды.", "Esta tarefa não pode executar comandos.", "لا يُسمح لهذه المهمة بتنفيذ الأوامر.", "Questa attività non può eseguire comandi.", "इस कार्य को कमांड चलाने की अनुमति नहीं है।", "Tugas ini tidak boleh menjalankan perintah.",
    ]),
    ("no model is set up for this task", [
        "No model is set up for this task.", "这个任务还没有可用的模型。", "這個任務還沒有可用的模型。", "このタスクで使えるモデルが設定されていません。", "이 작업에 사용할 모델이 설정되지 않았습니다.", "Für diese Aufgabe ist kein Modell eingerichtet.", "Esta tarea no tiene ningún modelo configurado.", "Aucun modèle n’est configuré pour cette tâche.", "Для этой задачи не настроена модель.", "Nenhum modelo está configurado para esta tarefa.", "لم يُعَد أي نموذج لهذه المهمة.", "Nessun modello è configurato per questa attività.", "इस कार्य के लिए कोई मॉडल सेट नहीं है।", "Belum ada model yang disiapkan untuk tugas ini.",
    ]),
    ("the task was changed just before it ran", [
        "The task was changed just before it ran, so this run was left out.", "任务在运行前刚被修改，这一次没有执行。", "任務在執行前剛被修改，這一次沒有執行。", "実行の直前にタスクが変更されたため、今回は実行しませんでした。", "실행 직전에 작업이 변경되어 이번에는 실행하지 않았습니다.", "Die Aufgabe wurde kurz vor dem Start geändert, deshalb entfiel dieser Lauf.", "La tarea se cambió justo antes de ejecutarse, así que esta vez se omitió.", "La tâche a été modifiée juste avant son lancement, cette exécution a donc été ignorée.", "Задачу изменили перед самым запуском, поэтому в этот раз она не выполнялась.", "A tarefa foi alterada pouco antes de ser executada, por isso esta execução foi ignorada.", "تغيّرت المهمة قبل تشغيلها مباشرة، لذلك لم تُنفَّذ هذه المرة.", "L’attività è stata modificata poco prima dell’avvio, quindi questa esecuzione è stata saltata.", "चलने से ठीक पहले कार्य बदला गया, इसलिए इस बार इसे नहीं चलाया गया।", "Tugas diubah tepat sebelum dijalankan, jadi kali ini dilewati.",
    ]),
    ("the folder of this task is outside the workspace: {}", [
        "The folder of this task is outside the workspace: {}", "这个任务的文件夹不在工作区内：{}", "這個任務的資料夾不在工作區內：{}", "このタスクのフォルダーはワークスペースの外にあります：{}", "이 작업의 폴더가 작업 공간 밖에 있습니다: {}", "Der Ordner dieser Aufgabe liegt außerhalb des Arbeitsbereichs: {}", "La carpeta de esta tarea está fuera del espacio de trabajo: {}", "Le dossier de cette tâche est en dehors de l’espace de travail : {}", "Папка этой задачи находится вне рабочей области: {}", "A pasta desta tarefa está fora do espaço de trabalho: {}", "مجلد هذه المهمة خارج مساحة العمل: {}", "La cartella di questa attività è fuori dall’area di lavoro: {}", "इस कार्य का फ़ोल्डर कार्यस्थान के बाहर है: {}", "Folder tugas ini berada di luar ruang kerja: {}",
    ]),
    ("the folder of this task is not there any more", [
        "The folder of this task is not there any more.", "这个任务的文件夹已经不存在了。", "這個任務的資料夾已經不存在了。", "このタスクのフォルダーはもうありません。", "이 작업의 폴더가 더 이상 없습니다.", "Der Ordner dieser Aufgabe ist nicht mehr da.", "La carpeta de esta tarea ya no existe.", "Le dossier de cette tâche n’existe plus.", "Папки этой задачи больше нет.", "A pasta desta tarefa não existe mais.", "لم يعد مجلد هذه المهمة موجودًا.", "La cartella di questa attività non esiste più.", "इस कार्य का फ़ोल्डर अब मौजूद नहीं है।", "Folder tugas ini sudah tidak ada.",
    ]),
    ("this task was changed elsewhere", [
        "This task was changed elsewhere. Close it and open it again.", "这个任务已在别处修改，请关闭后重新打开。", "這個任務已在別處修改，請關閉後重新開啟。", "このタスクは別の場所で変更されました。閉じてから開き直してください。", "이 작업이 다른 곳에서 변경되었습니다. 닫았다가 다시 여세요.", "Diese Aufgabe wurde anderswo geändert. Schließe sie und öffne sie erneut.", "Esta tarea se modificó en otro lugar. Ciérrala y vuelve a abrirla.", "Cette tâche a été modifiée ailleurs. Fermez-la puis rouvrez-la.", "Эта задача изменена в другом месте. Закройте её и откройте снова.", "Esta tarefa foi alterada em outro lugar. Feche-a e abra-a novamente.", "تم تغيير هذه المهمة في مكان آخر. أغلقها وافتحها مجددًا.", "Questa attività è stata modificata altrove. Chiudila e riaprila.", "यह कार्य कहीं और बदला गया है। इसे बंद करके फिर से खोलें।", "Tugas ini diubah di tempat lain. Tutup lalu buka lagi.",
    ]),
    ("the time of this task is over", [
        "The time of this task is over. Choose a new one.", "这个任务的时间已经过了，请重新选择时间。", "這個任務的時間已經過了，請重新選擇時間。", "このタスクの時刻は過ぎています。新しい時刻を選んでください。", "이 작업의 시간이 지났습니다. 새 시간을 선택하세요.", "Die Zeit dieser Aufgabe ist vorbei. Wähle eine neue.", "La hora de esta tarea ya pasó. Elige otra.", "L’heure de cette tâche est passée. Choisissez-en une autre.", "Время этой задачи прошло. Выберите новое.", "O horário desta tarefa já passou. Escolha outro.", "انقضى وقت هذه المهمة. اختر وقتًا جديدًا.", "L’orario di questa attività è passato. Scegline uno nuovo.", "इस कार्य का समय बीत चुका है। नया समय चुनें।", "Waktu tugas ini sudah lewat. Pilih waktu baru.",
    ]),
    ("the task took longer than it may", [
        "The task took longer than it may and was stopped.", "任务超过了允许的时长，已停止。", "任務超過了允許的時間，已停止。", "タスクが許可された時間を超えたため停止しました。", "작업이 허용된 시간을 넘겨 중지되었습니다.", "Die Aufgabe hat länger gedauert als erlaubt und wurde gestoppt.", "La tarea superó el tiempo permitido y se detuvo.", "La tâche a dépassé la durée autorisée et a été arrêtée.", "Задача заняла больше времени, чем разрешено, и была остановлена.", "A tarefa ultrapassou o tempo permitido e foi interrompida.", "تجاوزت المهمة المدة المسموح بها فتم إيقافها.", "L’attività ha superato il tempo consentito ed è stata interrotta.", "कार्य ने अनुमत समय से अधिक समय लिया और रोक दिया गया।", "Tugas melebihi waktu yang diizinkan dan dihentikan.",
    ]),
    ("sign in on the computer that runs this server", [
        "Sign in on the computer that runs Nola.", "请在运行 Nola 的电脑上登录。", "請在執行 Nola 的電腦上登入。", "Nola を実行しているパソコンでサインインしてください。", "Nola를 실행하는 컴퓨터에서 로그인하세요.", "Melde dich an dem Computer an, auf dem Nola läuft.", "Inicia sesión en el equipo donde se ejecuta Nola.", "Connectez-vous sur l’ordinateur qui exécute Nola.", "Войдите на компьютере, на котором работает Nola.", "Entre no computador que executa o Nola.", "سجّل الدخول على الكمبيوتر الذي يشغّل Nola.", "Accedi dal computer su cui è in esecuzione Nola.", "उस कंप्यूटर पर साइन इन करें जिस पर Nola चल रहा है।", "Masuk di komputer yang menjalankan Nola.",
    ]),
    ("the account was not linked", [
        "The account was not linked.", "账号未关联。", "帳號未連結。", "アカウントは連携されませんでした。", "계정이 연결되지 않았습니다.", "Das Konto wurde nicht verknüpft.", "La cuenta no se vinculó.", "Le compte n’a pas été associé.", "Аккаунт не привязан.", "A conta não foi vinculada.", "لم يتم ربط الحساب.", "L’account non è stato collegato.", "खाता लिंक नहीं हुआ।", "Akun tidak terhubung.",
    ]),
    ("nobody came back from the browser", [
        "Nobody came back from the browser. Run the command again.", "浏览器没有返回结果，请重新运行此命令。", "瀏覽器沒有返回結果，請重新執行此命令。", "ブラウザから応答がありませんでした。もう一度コマンドを実行してください。", "브라우저에서 응답이 없습니다. 명령을 다시 실행하세요.", "Vom Browser kam keine Antwort. Führe den Befehl erneut aus.", "El navegador no respondió. Ejecuta el comando de nuevo.", "Le navigateur n’a pas répondu. Relancez la commande.", "Браузер не ответил. Запустите команду ещё раз.", "O navegador não respondeu. Execute o comando novamente.", "لم يصل رد من المتصفح. شغّل الأمر مرة أخرى.", "Il browser non ha risposto. Esegui di nuovo il comando.", "ब्राउज़र से जवाब नहीं आया। कमांड फिर से चलाएँ।", "Tidak ada jawaban dari peramban. Jalankan perintah lagi.",
    ]),
    ("no matching pending account link request", [
        "This answer does not belong to an open request of this computer. Start again.", "这个结果不属于本机正在等待的关联请求，请重新开始。", "這個結果不屬於本機正在等待的連結要求，請重新開始。", "この応答は、このパソコンで待機中の連携要求と一致しません。もう一度始めてください。", "이 응답은 이 컴퓨터에서 대기 중인 연결 요청과 맞지 않습니다. 다시 시작하세요.", "Diese Antwort gehört zu keiner offenen Anfrage dieses Computers. Beginne noch einmal.", "Esta respuesta no corresponde a una solicitud abierta de este equipo. Empieza de nuevo.", "Cette réponse ne correspond à aucune demande en cours sur cet ordinateur. Recommencez.", "Этот ответ не относится к открытому запросу этого компьютера. Начните заново.", "Esta resposta não pertence a uma solicitação aberta deste computador. Comece de novo.", "هذا الرد لا يخص طلبًا مفتوحًا على هذا الكمبيوتر. ابدأ من جديد.", "Questa risposta non appartiene a una richiesta aperta di questo computer. Ricomincia.", "यह जवाब इस कंप्यूटर के किसी खुले अनुरोध का नहीं है। फिर से शुरू करें।", "Jawaban ini bukan milik permintaan yang sedang terbuka di komputer ini. Mulai lagi.",
    ]),
    ("MCP server '{}' not found", [
        "MCP server '{}' not found.", "未找到 MCP 服务 '{}'。", "找不到 MCP 服務 '{}'。", "MCP サーバー '{}' が見つかりません。", "MCP 서버 '{}'을(를) 찾을 수 없습니다.", "MCP-Server '{}' nicht gefunden.", "Servidor MCP '{}' no encontrado.", "Serveur MCP '{}' introuvable.", "Сервер MCP '{}' не найден.", "Servidor MCP '{}' não encontrado.", "خادم MCP '{}' غير موجود.", "Server MCP '{}' non trovato.", "MCP सर्वर '{}' नहीं मिला।", "Server MCP '{}' tidak ditemukan.",
    ]),
    ("MCP server '{}' has no web address to sign in to", [
        "MCP server '{}' has no web address to sign in to.", "MCP 服务 '{}' 没有可登录的网址。", "MCP 服務 '{}' 沒有可登入的網址。", "MCP サーバー '{}' にはサインインできる Web アドレスがありません。", "MCP 서버 '{}'에는 로그인할 웹 주소가 없습니다.", "Der MCP-Server '{}' hat keine Webadresse zum Anmelden.", "El servidor MCP '{}' no tiene una dirección web para iniciar sesión.", "Le serveur MCP '{}' n’a pas d’adresse web pour se connecter.", "У сервера MCP '{}' нет веб-адреса для входа.", "O servidor MCP '{}' não tem um endereço web para entrar.", "ليس لخادم MCP '{}' عنوان ويب لتسجيل الدخول.", "Il server MCP '{}' non ha un indirizzo web per accedere.", "MCP सर्वर '{}' के पास साइन इन करने के लिए कोई वेब पता नहीं है।", "Server MCP '{}' tidak memiliki alamat web untuk masuk.",
    ]),
    ("MCP server '{}' is switched off", [
        "MCP server '{}' is switched off.", "MCP 服务 '{}' 已停用。", "MCP 服務 '{}' 已停用。", "MCP サーバー '{}' はオフになっています。", "MCP 서버 '{}'이(가) 꺼져 있습니다.", "Der MCP-Server '{}' ist ausgeschaltet.", "El servidor MCP '{}' está desactivado.", "Le serveur MCP '{}' est désactivé.", "Сервер MCP '{}' выключен.", "O servidor MCP '{}' está desativado.", "خادم MCP '{}' متوقف.", "Il server MCP '{}' è disattivato.", "MCP सर्वर '{}' बंद है।", "Server MCP '{}' dimatikan.",
    ]),
    ("Expected sourceId and enabled", INVALID_SOURCE_SELECTION),
    ("Invalid conversation source bindings", INVALID_SOURCE_SELECTION),
    ("Invalid conversation source override", INVALID_SOURCE_SELECTION),
    ("Conversation was deleted", [
        "This conversation has been deleted.", "该会话已删除。", "此對話已刪除。", "この会話は削除されました。", "이 대화는 삭제되었습니다.",
        "Diese Unterhaltung wurde gelöscht.", "Se eliminó esta conversación.", "Cette conversation a été supprimée.",
        "Этот разговор удалён.", "Esta conversa foi excluída.", "حُذفت هذه المحادثة.", "Questa conversazione è stata eliminata.",
        "यह बातचीत हटा दी गई है।", "Percakapan ini telah dihapus.",
    ]),
    ("Data source does not exist", [
        "Data source not found. Refresh the list and try again.",
        "找不到该数据源。请刷新列表后重试。", "找不到此資料來源。請重新整理清單後再試。",
        "データソースが見つかりません。一覧を更新してもう一度お試しください。",
        "데이터 소스를 찾을 수 없습니다. 목록을 새로고침한 후 다시 시도하세요.",
        "Die Datenquelle wurde nicht gefunden. Aktualisiere die Liste und versuche es erneut.",
        "No se encontró la fuente de datos. Actualiza la lista e inténtalo de nuevo.",
        "Source de données introuvable. Actualisez la liste et réessayez.",
        "Источник данных не найден. Обновите список и повторите попытку.",
        "Fonte de dados não encontrada. Atualize a lista e tente novamente.",
        "لم يتم العثور على مصدر البيانات. حدّث القائمة وحاول مجددًا.",
        "Origine dati non trovata. Aggiorna l’elenco e riprova.",
        "डेटा स्रोत नहीं मिला। सूची रीफ़्रेश करके फिर कोशिश करें।",
        "Sumber data tidak ditemukan. Muat ulang daftar dan coba lagi.",
    ]),
    (nola_modules::source_access::SOURCE_NOT_SELECTABLE, [
        nola_modules::source_access::SOURCE_NOT_SELECTABLE,
        "此会话无法开启该数据源。请检查数据源的访问权限和验证状态。",
        "此對話無法啟用此資料來源。請檢查資料來源的存取權限和驗證狀態。",
        "このチャットではこのデータソースを有効にできません。アクセス設定と検証状況を確認してください。",
        "이 채팅에서는 이 데이터 소스를 사용할 수 없습니다. 접근 권한과 검증 상태를 확인하세요.",
        "Diese Datenquelle lässt sich in diesem Chat nicht aktivieren. Prüfe die Zugriffsrechte und den Validierungsstatus.",
        "No se puede activar esta fuente de datos en este chat. Revisa los permisos de acceso y el estado de validación.",
        "Impossible d’activer cette source de données dans cette discussion. Vérifiez les droits d’accès et l’état de la validation.",
        "В этом чате нельзя включить этот источник данных. Проверьте права доступа и статус проверки.",
        "Não é possível ativar esta fonte de dados nesta conversa. Verifique as permissões de acesso e o status da validação.",
        "لا يمكن تفعيل مصدر البيانات هذا في هذه المحادثة. تحقق من إعدادات الوصول وحالة التحقق.",
        "Non puoi attivare questa origine dati in questa chat. Controlla le autorizzazioni di accesso e lo stato della convalida.",
        "इस चैट में यह डेटा स्रोत चालू नहीं किया जा सकता। ऐक्सेस सेटिंग और पुष्टि की स्थिति जाँचें।",
        "Sumber data ini tidak dapat diaktifkan dalam obrolan ini. Periksa izin akses dan status validasinya.",
    ]),
    (nola_modules::data_sources::SOURCE_PATH_MISSING, [
        nola_modules::data_sources::SOURCE_PATH_MISSING,
        "找不到所选文件或文件夹。请确认它仍在原位置，然后重新选择。",
        "找不到所選的檔案或資料夾。請確認它仍在原位置，然後重新選取。",
        "選択したファイルまたはフォルダが見つかりません。場所を確認して選択し直してください。",
        "선택한 파일 또는 폴더를 찾을 수 없습니다. 위치를 확인하고 다시 선택하세요.",
        "Die Datei oder der Ordner wurde nicht gefunden. Prüfe den Speicherort und wähle das Element erneut aus.",
        "No se encuentra el archivo o la carpeta. Comprueba su ubicación y vuelve a seleccionarlo.",
        "Fichier ou dossier introuvable. Vérifiez son emplacement et sélectionnez-le à nouveau.",
        "Файл или папка не найдены. Проверьте путь и выберите заново.",
        "Arquivo ou pasta não encontrado. Confira o local e selecione novamente.",
        "تعذر العثور على الملف أو المجلد المحدد. تحقق من مكانه واختره مرة أخرى.",
        "Impossibile trovare il file o la cartella. Verifica il percorso e ripeti la selezione.",
        "चुनी गई फ़ाइल या फ़ोल्डर नहीं मिला। स्थान जाँचकर फिर से चुनें।",
        "File atau folder tidak ditemukan. Periksa lokasinya lalu pilih kembali.",
    ]),
    (nola_modules::data_sources::SOURCE_READ_DENIED, [
        nola_modules::data_sources::SOURCE_READ_DENIED,
        "无法读取数据源。请检查访问权限后重试。",
        "無法讀取資料來源。請檢查存取權限後再試一次。",
        "データソースを読み取れません。アクセス権を確認して再試行してください。",
        "데이터 소스를 읽을 수 없습니다. 접근 권한을 확인하고 다시 시도하세요.",
        "Die Datenquelle kann nicht gelesen werden. Prüfe die Zugriffsrechte und versuche es erneut.",
        "No se pudo leer la fuente de datos. Comprueba los permisos y vuelve a intentarlo.",
        "Impossible de lire la source de données. Vérifiez les autorisations et réessayez.",
        "Не удалось прочитать источник данных. Проверьте права доступа и повторите попытку.",
        "Não foi possível ler a fonte de dados. Confira as permissões e tente de novo.",
        "تعذرت قراءة مصدر البيانات. تحقق من الأذونات وحاول مرة أخرى.",
        "Impossibile leggere l’origine dati. Controlla le autorizzazioni e riprova.",
        "डेटा स्रोत पढ़ा नहीं जा सका। ऐक्सेस की अनुमतियाँ जाँचकर फिर से कोशिश करें।",
        "Sumber data tidak dapat dibaca. Periksa izin akses lalu coba lagi.",
    ]),
    (crate::verify_runtime::model::FILE_SCOPE, [
        crate::verify_runtime::model::FILE_SCOPE,
        "请在快照中选择普通 UTF-8 文本文件，最多 16 个，合计不超过 48 KiB。",
        "請從快照選取一般 UTF-8 文字檔，最多 16 個，合計不得超過 48 KiB。",
        "スナップショット内の通常の UTF-8 テキストファイルを 16 個以内、合計 48 KiB 以内で選んでください。",
        "스냅샷에서 일반 UTF-8 텍스트 파일을 최대 16개, 총 48 KiB 이내로 선택하세요.",
        "Wähle im Snapshot bis zu 16 reguläre UTF-8-Textdateien mit insgesamt höchstens 48 KiB aus.",
        "Selecciona hasta 16 archivos de texto UTF-8 normales de la instantánea, con un máximo total de 48 KiB.",
        "Sélectionnez jusqu’à 16 fichiers texte UTF-8 ordinaires dans l’instantané, pour un total de 48 Kio au maximum.",
        "Выберите в снимке до 16 обычных текстовых файлов UTF-8 общим размером не более 48 КиБ.",
        "Selecione até 16 arquivos de texto UTF-8 comuns no snapshot, com tamanho total de até 48 KiB.",
        "اختر من اللقطة ما يصل إلى 16 ملفًا نصيًا عاديًا بترميز UTF-8، بحجم إجمالي لا يتجاوز 48 KiB.",
        "Seleziona fino a 16 file di testo UTF-8 normali nell’istantanea, per un totale massimo di 48 KiB.",
        "स्नैपशॉट से अधिकतम 16 सामान्य UTF-8 टेक्स्ट फ़ाइलें चुनें। कुल आकार 48 KiB से अधिक न हो।",
        "Pilih hingga 16 berkas teks UTF-8 biasa dari snapshot dengan ukuran total maksimal 48 KiB.",
    ]),
    (crate::verify_runtime::model::INVALID_SCOPE, [
        crate::verify_runtime::model::INVALID_SCOPE,
        "请填写不超过 8192 字节的审查目标，并仅选择允许访问的文件。",
        "請輸入不超過 8192 位元組的審查目標，並只選取允許存取的檔案。",
        "レビューの目的を 8192 バイト以内で入力し、許可されたファイルのみ選択してください。",
        "검토 목표를 8192바이트 이내로 입력하고 허용된 파일만 선택하세요.",
        "Gib ein Prüfziel mit höchstens 8192 Byte an und wähle nur zulässige Dateien aus.",
        "Indica un objetivo de revisión de hasta 8192 bytes y selecciona solo los archivos permitidos.",
        "Indiquez un objectif de vérification de 8192 octets maximum et sélectionnez uniquement les fichiers autorisés.",
        "Укажите цель проверки размером до 8192 байт и выберите только разрешённые файлы.",
        "Informe um objetivo de revisão de até 8192 bytes e selecione apenas os arquivos permitidos.",
        "حدّد هدف المراجعة بما لا يتجاوز 8192 بايت، واختر الملفات المسموح بها فقط.",
        "Indica un obiettivo di revisione di massimo 8192 byte e seleziona solo i file consentiti.",
        "समीक्षा का लक्ष्य 8192 बाइट तक रखें और केवल अनुमत फ़ाइलें चुनें।",
        "Masukkan tujuan peninjauan hingga 8192 byte dan pilih hanya berkas yang diizinkan.",
    ]),
    (nola_modules::imap_source::WRONG_PASSWORD, [
        "The mail server refused the sign-in. Check the address and the app password.",
        "邮箱服务器拒绝了登录，请检查邮箱地址和应用专用密码。", "信箱伺服器拒絕登入，請檢查信箱地址和應用程式密碼。",
        "メールサーバーにログインを拒否されました。アドレスとアプリパスワードを確認してください。",
        "메일 서버가 로그인을 거부했습니다. 주소와 앱 비밀번호를 확인하세요.",
        "Der Mailserver hat die Anmeldung abgelehnt. Prüfe Adresse und App-Passwort.",
        "El servidor de correo rechazó el inicio de sesión. Revisa la dirección y la contraseña de aplicación.",
        "Le serveur de messagerie a refusé la connexion. Vérifiez l’adresse et le mot de passe d’application.",
        "Почтовый сервер отклонил вход. Проверьте адрес и пароль приложения.",
        "O servidor de e-mail recusou o login. Confira o endereço e a senha de app.",
        "رفض خادم البريد تسجيل الدخول. تحقّق من العنوان وكلمة مرور التطبيق.",
        "Il server di posta ha rifiutato l’accesso. Controlla l’indirizzo e la password per l’app.",
        "मेल सर्वर ने साइन-इन अस्वीकार कर दिया। पता और ऐप पासवर्ड जाँचें।",
        "Server email menolak login. Periksa alamat dan kata sandi aplikasi.",
    ]),
    (nola_modules::imap_source::MICROSOFT_REFUSES_PASSWORDS, [
        "Microsoft no longer accepts passwords for reading mail over IMAP, not even app passwords. This mailbox cannot be connected.",
        "微软已不再接受用密码通过 IMAP 读取邮件，应用专用密码也不行，因此无法连接这个邮箱。",
        "微軟已不再接受以密碼透過 IMAP 讀取郵件，應用程式密碼也不行，因此無法連接這個信箱。",
        "Microsoft は IMAP でのパスワードによるメール読み取りを、アプリパスワードも含めて受け付けていません。このメールボックスには接続できません。",
        "Microsoft는 더 이상 IMAP에서 비밀번호로 메일을 읽는 것을 허용하지 않으며, 앱 비밀번호도 사용할 수 없습니다. 이 메일함은 연결할 수 없습니다.",
        "Microsoft akzeptiert für IMAP keine Passwörter mehr, auch keine App-Passwörter. Dieses Postfach kann nicht verbunden werden.",
        "Microsoft ya no acepta contraseñas para leer correo por IMAP, ni siquiera las de aplicación. Este buzón no se puede conectar.",
        "Microsoft n’accepte plus les mots de passe pour lire le courrier en IMAP, même ceux d’application. Cette boîte ne peut pas être connectée.",
        "Microsoft больше не принимает пароли для чтения почты по IMAP, даже пароли приложений. Подключить этот ящик нельзя.",
        "A Microsoft não aceita mais senhas para ler e-mails por IMAP, nem mesmo senhas de app. Não é possível conectar esta caixa de correio.",
        "لم تعد Microsoft تقبل كلمات المرور لقراءة البريد عبر IMAP، ولا حتى كلمات مرور التطبيقات. لا يمكن ربط صندوق البريد هذا.",
        "Microsoft non accetta più password per leggere la posta via IMAP, nemmeno quelle per le app. Questa casella non può essere collegata.",
        "Microsoft अब IMAP से मेल पढ़ने के लिए पासवर्ड स्वीकार नहीं करता, ऐप पासवर्ड भी नहीं। यह मेलबॉक्स कनेक्ट नहीं हो सकता।",
        "Microsoft tidak lagi menerima kata sandi untuk membaca email lewat IMAP, termasuk kata sandi aplikasi. Kotak surat ini tidak dapat dihubungkan.",
    ]),
    (crate::conversation_resources::UNAVAILABLE, [
        crate::conversation_resources::UNAVAILABLE,
        "此附件在当前会话中已不可用。", "此附件在目前的對話中已無法使用。",
        "この会話ではこの添付ファイルを利用できなくなりました。",
        "이 대화에서는 더 이상 이 첨부 파일을 사용할 수 없습니다.",
        "Dieser Anhang ist in diesem Chat nicht mehr verfügbar.",
        "Este archivo adjunto ya no está disponible en esta conversación.",
        "Cette pièce jointe n’est plus disponible dans cette conversation.",
        "Это вложение больше недоступно в этом чате.",
        "Este anexo não está mais disponível nesta conversa.",
        "لم يعد هذا المرفق متاحًا في هذه المحادثة.",
        "Questo allegato non è più disponibile in questa conversazione.",
        "इस बातचीत में यह अटैचमेंट अब उपलब्ध नहीं है।",
        "Lampiran ini sudah tidak tersedia dalam percakapan ini.",
    ]),
    (crate::turn_attachments::INVALID_UPLOAD, [
        crate::turn_attachments::INVALID_UPLOAD,
        "附件无效或过大，请重新选择文件。", "附件無效或過大，請重新選取檔案。",
        "添付ファイルが無効か大きすぎます。ファイルを選び直してください。",
        "첨부 파일이 올바르지 않거나 너무 큽니다. 파일을 다시 선택하세요.",
        "Der Anhang ist ungültig oder zu groß. Wähle die Datei erneut aus.",
        "El adjunto no es válido o es demasiado grande. Vuelve a elegir el archivo.",
        "La pièce jointe est invalide ou trop volumineuse. Sélectionnez de nouveau le fichier.",
        "Вложение повреждено или слишком велико. Выберите файл заново.",
        "O anexo é inválido ou muito grande. Selecione o arquivo novamente.",
        "المرفق غير صالح أو حجمه كبير جدًا. اختر الملف مجددًا.",
        "L’allegato non è valido o è troppo grande. Seleziona di nuovo il file.",
        "अटैचमेंट अमान्य या बहुत बड़ा है। फ़ाइल फिर से चुनें।",
        "Lampiran tidak valid atau terlalu besar. Pilih kembali berkasnya.",
    ]),
    (crate::turn_attachments::STAGING_FAILED, [
        crate::turn_attachments::STAGING_FAILED,
        "无法保存附件，请检查工作区文件夹及其权限。", "無法儲存附件，請檢查工作區資料夾及其權限。",
        "添付ファイルを保存できません。ワークスペースのフォルダとアクセス権を確認してください。",
        "첨부 파일을 저장할 수 없습니다. 작업 공간 폴더와 권한을 확인하세요.",
        "Der Anhang konnte nicht gespeichert werden. Prüfe den Arbeitsordner und seine Berechtigungen.",
        "No se pudo guardar el adjunto. Revisa la carpeta del espacio de trabajo y sus permisos.",
        "Impossible d’enregistrer la pièce jointe. Vérifiez le dossier de l’espace de travail et ses autorisations.",
        "Не удалось сохранить вложение. Проверьте папку рабочей области и права доступа к ней.",
        "Não foi possível salvar o anexo. Verifique a pasta do espaço de trabalho e suas permissões.",
        "تعذّر حفظ المرفق. تحقق من مجلد مساحة العمل وأذوناته.",
        "Impossibile salvare l’allegato. Controlla la cartella dell’area di lavoro e le relative autorizzazioni.",
        "अटैचमेंट सहेजा नहीं जा सका। कार्यक्षेत्र का फ़ोल्डर और उसकी अनुमतियाँ जाँचें।",
        "Tidak dapat menyimpan lampiran. Periksa folder ruang kerja dan izinnya.",
    ]),
    ("Nola was closed while this task was running. Send a follow-up to continue it.", [
        "Nola was closed while this task was running. Continue it to pick up the work.",
        "任务运行时 Nola 被关闭。点“继续”可接着完成。", "任務執行時 Nola 被關閉。點「繼續」可接著完成。",
        "タスクの実行中に Nola が終了しました。「続ける」で再開できます。", "작업 중에 Nola가 종료되었습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Nola wurde während dieser Aufgabe beendet. Mit „Fortsetzen“ geht es weiter.", "Nola se cerró durante esta tarea. Pulsa «Continuar» para retomarla.",
        "Nola s’est fermé pendant cette tâche. Choisissez « Continuer » pour la reprendre.", "Nola был закрыт во время выполнения. Нажмите «Продолжить», чтобы возобновить работу.", "O Nola foi fechado enquanto esta tarefa estava em execução. Continue-a para retomar o trabalho.", "أُغلق Nola أثناء تشغيل هذه المهمة. تابعها لاستكمال العمل.", "Nola è stato chiuso mentre questa attività era in esecuzione. Continuala per riprendere il lavoro.", "यह कार्य चलते समय Nola बंद हो गया। काम फिर से शुरू करने के लिए इसे जारी रखें।", "Nola ditutup saat tugas ini sedang berjalan. Lanjutkan untuk meneruskan pekerjaan.",
    ]),
    ("Nola was closed before this task started. Send a follow-up to start it.", [
        "Nola was closed before this task started. Continue it to start.",
        "任务开始前 Nola 已关闭。点“继续”可启动任务。", "任務開始前 Nola 已關閉。點「繼續」可啟動任務。",
        "タスクの開始前に Nola が終了しました。「続ける」で開始できます。", "작업이 시작되기 전에 Nola가 종료되었습니다. ‘계속’을 누르면 시작합니다.",
        "Nola wurde vor dem Start dieser Aufgabe beendet. „Fortsetzen“ startet sie.", "Nola se cerró antes de empezar esta tarea. Pulsa «Continuar» para iniciarla.",
        "Nola s’est fermé avant le début de cette tâche. Choisissez « Continuer » pour la lancer.", "Nola был закрыт до начала задачи. Нажмите «Продолжить», чтобы запустить её.", "O Nola foi fechado antes do início desta tarefa. Continue-a para iniciar.", "أُغلق Nola قبل بدء هذه المهمة. تابعها للبدء.", "Nola è stato chiuso prima che questa attività iniziasse. Continuala per avviare.", "यह कार्य शुरू होने से पहले Nola बंद हो गया। शुरू करने के लिए इसे जारी रखें।", "Nola ditutup sebelum tugas ini dimulai. Lanjutkan untuk memulai.",
    ]),
    ("the task stopped unexpectedly. Send a follow-up to continue it", [
        "The task stopped unexpectedly. Continue it to pick up the work.",
        "任务意外中断。点“继续”可接着完成。", "任務意外中斷。點「繼續」可接著完成。",
        "タスクが予期せず停止しました。「続ける」で再開できます。", "작업이 예기치 않게 중단되었습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Die Aufgabe wurde unerwartet unterbrochen. Mit „Fortsetzen“ geht es weiter.", "La tarea se detuvo de forma inesperada. Pulsa «Continuar» para retomarla.",
        "La tâche s’est arrêtée de façon inattendue. Choisissez « Continuer » pour la reprendre.", "Задача неожиданно прервалась. Нажмите «Продолжить», чтобы возобновить работу.", "A tarefa parou inesperadamente. Continue para retomar o trabalho.", "توقفت المهمة بشكل غير متوقع. تابعها لاستئناف العمل.", "L'attività si è interrotta inaspettatamente. Continuala per riprendere il lavoro.", "कार्य अप्रत्याशित रूप से रुक गया। काम फिर से शुरू करने के लिए इसे जारी रखें।", "Tugas berhenti secara tak terduga. Lanjutkan untuk meneruskan pekerjaan.",
    ]),
    (UPSTREAM_STOPPED, [
        "Skipped, because a task it depends on did not finish.", "所依赖的任务未完成，已跳过。", "所依賴的任務未完成，已略過。",
        "依存するタスクが完了しなかったため、スキップしました。", "먼저 끝나야 할 작업이 완료되지 않아 건너뛰었습니다.",
        "Übersprungen, weil eine vorausgesetzte Aufgabe nicht fertig wurde.", "Se omitió porque no terminó una tarea de la que depende.",
        "Ignorée, car une tâche dont elle dépend ne s’est pas terminée.", "Пропущено: задача, от которой она зависит, не завершилась.", "Ignorada porque uma tarefa da qual ela depende não foi concluída.", "تم التخطي، لأن مهمة يعتمد عليها لم تكتمل.", "Saltata, perché un'attività da cui dipende non è terminata.", "छोड़ दिया गया, क्योंकि जिस कार्य पर यह निर्भर करता है वह पूरा नहीं हुआ।", "Dilewati karena tugas yang menjadi ketergantungannya belum selesai.",
    ]),
    ("the agent showed no activity for {} minutes and was stopped", [
        "The agent showed no activity for {} minutes and was stopped.", "代理连续 {} 分钟没有动静，已停止。", "代理連續 {} 分鐘沒有動靜，已停止。",
        "エージェントが {} 分間応答しなかったため停止しました。", "에이전트가 {}분 동안 아무 동작이 없어 중지했습니다.",
        "Der Agent war {} Minuten inaktiv und wurde beendet.", "El agente estuvo {} minutos sin actividad y se detuvo.",
        "L’agent est resté inactif pendant {} minutes et a été arrêté.", "Агент не проявлял активности {} мин. и был остановлен.", "O agente não mostrou atividade por {} minutos e foi interrompido.", "لم يُظهر الوكيل أي نشاط لمدة {} دقيقة وتم إيقافه.", "L'agente non ha mostrato attività per {} minuti ed è stato arrestato.", "एजेंट ने {} मिनट तक कोई गतिविधि नहीं दिखाई और उसे रोक दिया गया।", "Agen tidak menunjukkan aktivitas selama {} menit dan dihentikan.",
    ]),
    ("merge conflict (merge aborted, the work is kept) in: {}", [
        "Conflicts with the workspace in: {}. Nothing was merged and the work is kept.", "与工作区冲突：{}。未合并任何内容，成果仍保留。", "與工作區衝突：{}。未合併任何內容，成果仍保留。",
        "ワークスペースと競合しています: {}。マージは行われず、成果は残っています。", "작업 공간과 충돌합니다: {}. 병합하지 않았으며 결과는 그대로 있습니다.",
        "Konflikte mit dem Arbeitsbereich in: {}. Nichts wurde zusammengeführt, das Ergebnis bleibt erhalten.", "Hay conflictos con el espacio de trabajo en: {}. No se fusionó nada y el resultado se conserva.",
        "Conflits avec l’espace de travail dans : {}. Rien n’a été fusionné et le résultat est conservé.", "Конфликт с рабочей областью: {}. Слияние не выполнено, результат сохранён.", "Conflitos com o workspace em: {}. Nada foi mesclado e o trabalho foi mantido.", "تعارضات مع مساحة العمل في: {}. لم يتم دمج أي شيء وتم الاحتفاظ بالعمل.", "Conflitti con l'area di lavoro in: {}. Nessuna unione eseguita e il lavoro è stato conservato.", "{} में वर्कस्पेस के साथ टकराव। कुछ भी मर्ज नहीं हुआ और काम सुरक्षित रखा गया है।", "Konflik dengan ruang kerja di: {}. Tidak ada yang digabungkan dan pekerjaan tetap disimpan.",
    ]),
    ("merge refused (nothing changed, the work is kept): {}", [
        "Git refused the merge. Nothing changed and the work is kept. {}", "Git 拒绝了合并。未做任何改动，成果仍保留。{}", "Git 拒絕了合併。未做任何變更，成果仍保留。{}",
        "Git がマージを拒否しました。変更はなく、成果は残っています。{}", "Git이 병합을 거부했습니다. 변경된 내용은 없으며 결과는 그대로 있습니다. {}",
        "Git hat das Zusammenführen abgelehnt. Nichts wurde geändert, das Ergebnis bleibt erhalten. {}", "Git rechazó la fusión. No cambió nada y el resultado se conserva. {}",
        "Git a refusé la fusion. Rien n’a changé et le résultat est conservé. {}", "Git отклонил слияние. Ничего не изменилось, результат сохранён. {}", "O Git recusou a mesclagem. Nada mudou e o trabalho foi mantido. {}", "رفض Git الدمج. لم يتغير شيء وتم الاحتفاظ بالعمل. {}", "Git ha rifiutato il merge. Nulla è cambiato e il lavoro è conservato. {}", "Git ने मर्ज अस्वीकार कर दिया। कुछ भी नहीं बदला और कार्य सुरक्षित है। {}", "Git menolak penggabungan. Tidak ada yang berubah dan pekerjaan tetap tersimpan. {}",
    ]),
    ("the workspace has an unfinished {}. Finish it first, then merge again", [
        "The workspace has an unfinished {}. Finish it first, then merge again.", "工作区有未完成的 {}。请先处理完，再重新合并。", "工作區有未完成的 {}。請先處理完，再重新合併。",
        "ワークスペースに未完了の {} があります。先に完了してから、もう一度マージしてください。", "작업 공간에 끝나지 않은 {} 작업이 있습니다. 먼저 마친 뒤 다시 병합하세요.",
        "Im Arbeitsbereich ist noch ein {} offen. Schließe ihn ab und führe dann erneut zusammen.", "El espacio de trabajo tiene un {} sin terminar. Termínalo y vuelve a fusionar.",
        "Un {} est encore en cours dans l’espace de travail. Terminez-le, puis relancez la fusion.", "В рабочей области не завершена операция {}. Завершите её и повторите слияние.", "O workspace tem um(a) {} inacabado(a). Conclua-o(a) primeiro e faça o merge novamente.", "تحتوي مساحة العمل على {} غير مكتمل. أنهِه أولاً، ثم أعد الدمج.", "Il workspace ha un'operazione {} non completata. Completala prima, poi riprova il merge.", "वर्कस्पेस में एक अधूरा {} है। पहले उसे पूरा करें, फिर दोबारा मर्ज करें।", "Workspace memiliki {} yang belum selesai. Selesaikan terlebih dahulu, lalu lakukan merge lagi.",
    ]),
    ("'{}' builds on this result. Merge or discard that task first", [
        "“{}” builds on this result. Merge or discard that task first.", "“{}”基于此成果。请先合并或放弃该任务。", "「{}」以此成果為基礎。請先合併或捨棄該任務。",
        "「{}」はこの成果を元にしています。先にそのタスクをマージまたは破棄してください。", "‘{}’ 작업이 이 결과를 바탕으로 합니다. 그 작업을 먼저 병합하거나 버리세요.",
        "„{}“ baut auf diesem Ergebnis auf. Führe zuerst jene Aufgabe zusammen oder verwirf sie.", "«{}» se basa en este resultado. Fusiona o descarta antes esa tarea.",
        "« {} » s’appuie sur ce résultat. Fusionnez ou abandonnez d’abord cette tâche.", "«{}» основана на этом результате. Сначала выполните слияние той задачи или отбросьте её.", "“{}” depende deste resultado. Mescle ou descarte essa tarefa primeiro.", "يعتمد «{}» على هذه النتيجة. ادمج تلك المهمة أو تجاهلها أولاً.", "“{}” si basa su questo risultato. Esegui il merge o scarta prima quell'attività.", "“{}” इस परिणाम पर आधारित है। पहले उस कार्य को मर्ज या अस्वीकार करें।", "“{}” dibangun di atas hasil ini. Gabungkan atau buang tugas itu terlebih dahulu.",
    ]),
    ("it depends on '{}', which has no result. Continue that task first", [
        "It depends on “{}”, which has no result yet. Continue that task first.", "它依赖的“{}”还没有成果。请先继续该任务。", "它依賴的「{}」還沒有成果。請先繼續該任務。",
        "依存先の「{}」にまだ成果がありません。先にそのタスクを続けてください。", "먼저 필요한 ‘{}’ 작업에 아직 결과가 없습니다. 그 작업부터 계속하세요.",
        "Sie setzt „{}“ voraus, wofür es noch kein Ergebnis gibt. Setze zuerst jene Aufgabe fort.", "Depende de «{}», que aún no tiene resultado. Continúa antes esa tarea.",
        "Elle dépend de « {} », qui n’a pas encore de résultat. Continuez d’abord cette tâche.", "Она зависит от «{}», где ещё нет результата. Сначала продолжите ту задачу.", "Depende de “{}”, que ainda não tem resultado. Continue essa tarefa primeiro.", "يعتمد على «{}»، الذي لا يحتوي على نتيجة بعد. أكمل تلك المهمة أولاً.", "Dipende da “{}”, che non ha ancora un risultato. Continua prima quell'attività.", "यह “{}” पर निर्भर है, जिसका अभी कोई परिणाम नहीं है। पहले वह कार्य जारी रखें।", "Ini bergantung pada “{}”, yang belum memiliki hasil. Lanjutkan tugas itu terlebih dahulu.",
    ]),
    ("this run is still stopping. Try again in a moment", [
        "The previous work is still stopping. Try again in a moment.", "之前的任务仍在停止，请稍后再试。", "先前的任務仍在停止，請稍後再試。",
        "前の処理を停止しています。しばらくしてからもう一度お試しください。", "이전 작업을 중지하는 중입니다. 잠시 후 다시 시도하세요.",
        "Die vorherige Arbeit wird noch beendet. Versuche es gleich noch einmal.", "El trabajo anterior aún se está deteniendo. Inténtalo de nuevo en un momento.",
        "Le travail précédent est en cours d’arrêt. Réessayez dans un instant.", "Предыдущая работа ещё останавливается. Повторите попытку чуть позже.", "O trabalho anterior ainda está sendo encerrado. Tente novamente em instantes.", "لا يزال العمل السابق قيد الإيقاف. حاول مرة أخرى بعد لحظات.", "Il lavoro precedente si sta ancora arrestando. Riprova tra un momento.", "पिछला काम अभी बंद हो रहा है। कुछ देर बाद फिर प्रयास करें।", "Pekerjaan sebelumnya masih dalam proses penghentian. Coba lagi sebentar lagi.",
    ]),
    ("the workspace has uncommitted changes in the same files: {}. Commit or stash them, then merge again", [
        "You have uncommitted changes in the same files: {}. Commit or stash them, then merge again. The result is kept.", "你在相同文件里有未提交的改动：{}。请先提交或暂存，再重新合并。成果仍保留。", "你在相同檔案裡有未提交的變更：{}。請先提交或暫存，再重新合併。成果仍保留。",
        "同じファイルに未コミットの変更があります: {}。コミットまたは stash してから、もう一度マージしてください。成果は残っています。", "같은 파일에 커밋하지 않은 변경이 있습니다: {}. 커밋하거나 stash한 뒤 다시 병합하세요. 결과는 그대로 있습니다.",
        "Du hast nicht committete Änderungen in denselben Dateien: {}. Committe oder stashe sie und führe dann erneut zusammen. Das Ergebnis bleibt erhalten.", "Tienes cambios sin confirmar en los mismos archivos: {}. Confírmalos o guárdalos con stash y vuelve a fusionar. El resultado se conserva.",
        "Vous avez des modifications non validées dans les mêmes fichiers : {}. Validez-les ou remisez-les, puis relancez la fusion. Le résultat est conservé.", "В тех же файлах есть незафиксированные изменения: {}. Зафиксируйте или спрячьте их (stash), затем повторите слияние. Результат сохранён.", "Você tem alterações não confirmadas nos mesmos arquivos: {}. Faça commit ou stash delas e mescle novamente. O resultado foi mantido.", "لديك تغييرات غير مُثبّتة في الملفات نفسها: {}. قم بعمل commit أو stash لها، ثم ادمج مرة أخرى. تم الاحتفاظ بالنتيجة.", "Hai modifiche non ancora sottoposte a commit negli stessi file: {}. Esegui un commit o uno stash, poi esegui nuovamente il merge. Il risultato è stato conservato.", "आपकी उन्हीं फ़ाइलों में अनकमिटेड बदलाव हैं: {}। उन्हें commit या stash करें, फिर दोबारा मर्ज करें। परिणाम सुरक्षित रखा गया है।", "Anda memiliki perubahan yang belum di-commit di file yang sama: {}. Commit atau stash terlebih dahulu, lalu gabungkan lagi. Hasilnya tetap disimpan.",
    ]),
    ("the check '{}' failed: {}", [
        "The check “{}” failed: {}", "检查“{}”未通过：{}", "檢查「{}」未通過：{}",
        "チェック「{}」に失敗しました: {}", "검사 ‘{}’에 실패했습니다: {}",
        "Die Prüfung „{}“ ist fehlgeschlagen: {}", "La comprobación «{}» falló: {}",
        "La vérification « {} » a échoué : {}", "Проверка «{}» не пройдена: {}", "A verificação “{}” falhou: {}", "فشل الفحص “{}”: {}", "Verifica “{}” non riuscita: {}", "जाँच “{}” विफल रही: {}", "Pemeriksaan “{}” gagal: {}",
    ]),
    ("it needs a permission nobody can give while the task runs: {}", [
        "it needs a permission that nobody can give while the task runs ({})", "它需要的权限无法在任务运行时授予（{}）", "它需要的權限無法在任務執行時授予（{}）",
        "タスクの実行中には許可できない権限が必要です（{}）", "작업 중에는 허용할 수 없는 권한이 필요합니다({})",
        "sie braucht eine Berechtigung, die während der Aufgabe niemand erteilen kann ({})", "necesita un permiso que nadie puede conceder durante la tarea ({})",
        "elle exige une autorisation que personne ne peut accorder pendant la tâche ({})", "нужно разрешение, которое нельзя выдать во время выполнения ({})", "precisa de uma permissão que ninguém pode conceder enquanto a tarefa está em execução ({})", "يحتاج إلى إذن لا يمكن لأحد منحه أثناء تشغيل المهمة ({})", "richiede un'autorizzazione che nessuno può concedere mentre l'attività è in esecuzione ({})", "इसे ऐसी अनुमति की आवश्यकता है जो कार्य चलते समय कोई नहीं दे सकता ({})", "memerlukan izin yang tidak dapat diberikan siapa pun saat tugas berjalan ({})",
    ]),
    ("the results this task builds on do not fit together ('{}'): {}", [
        "The results this task builds on conflict with each other, starting with “{}”: {}", "此任务所依赖的成果互相冲突（从“{}”开始）：{}", "此任務所依賴的成果互相衝突（從「{}」開始）：{}",
        "このタスクの元になる成果同士が競合しています（「{}」以降）: {}", "이 작업의 바탕이 되는 결과들이 서로 충돌합니다(‘{}’부터): {}",
        "Die Ergebnisse, auf denen diese Aufgabe aufbaut, widersprechen sich, beginnend mit „{}“: {}", "Los resultados en los que se basa esta tarea entran en conflicto, a partir de «{}»: {}",
        "Les résultats dont dépend cette tâche sont en conflit, à partir de « {} » : {}", "Результаты, на которых основана задача, конфликтуют друг с другом, начиная с «{}»: {}", "Os resultados em que esta tarefa se baseia entram em conflito entre si, começando por “{}”: {}", "تتعارض النتائج التي تعتمد عليها هذه المهمة مع بعضها، بدءًا من “{}”: {}", "I risultati su cui si basa questa attività sono in conflitto tra loro, a partire da “{}”: {}", "जिन परिणामों पर यह कार्य आधारित है वे आपस में टकरा रहे हैं, “{}” से शुरू: {}", "Hasil yang menjadi dasar tugas ini saling bertentangan, dimulai dari “{}”: {}",
    ]),
    ("{}. The limit of {} ends in {}. {}", [
        "{}. The limit of {} ends in {}. {}", "{}。{} 的额度将在 {} 后恢复。{}", "{}。{} 的額度將在 {} 後恢復。{}",
        "{}。{} の利用枠は {} 後に回復します。{}", "{}. {} 한도는 {} 후에 회복됩니다. {}",
        "{}. Das Limit von {} endet in {}. {}", "{}. El límite de {} termina en {}. {}",
        "{}. La limite de {} prend fin dans {}. {}", "{}. Лимит {} закончится через {}. {}", "{}. O limite de {} termina em {}. {}", "{}. ينتهي حد {} خلال {}. {}", "{}. Il limite di {} termina tra {}. {}", "{}। {} की सीमा {} में समाप्त होगी। {}", "{}. Batas {} berakhir dalam {}. {}",
    ]),
    ("{}. Still limited after {} attempts. {}", [
        "{}. Still limited after {} attempts. {}", "{}。已尝试 {} 次，仍受额度限制。{}", "{}。已嘗試 {} 次，仍受額度限制。{}",
        "{}。{} 回試しても利用上限のままです。{}", "{}. {}번 시도했지만 아직 한도에 걸려 있습니다. {}",
        "{}. Auch nach {} Versuchen gilt das Limit noch. {}", "{}. Sigue limitado tras {} intentos. {}",
        "{}. Toujours limité après {} tentatives. {}", "{}. Лимит действует и после {} попыток. {}", "{}. Ainda limitado após {} tentativas. {}", "{}. لا يزال مقيّدًا بعد {} محاولات. {}", "{}. Ancora limitato dopo {} tentativi. {}", "{}। {} प्रयासों के बाद भी सीमित है। {}", "{}. Masih dibatasi setelah {} percobaan. {}",
    ]),
    ("Available instead: {}", [
        "Available instead: {}", "可改用：{}", "可改用：{}",
        "代わりに使えるもの: {}", "대신 쓸 수 있는 에이전트: {}",
        "Stattdessen verfügbar: {}", "Disponible en su lugar: {}",
        "Disponible à la place : {}", "Вместо него доступны: {}", "Disponível em vez disso: {}", "المتاح بدلاً من ذلك: {}", "Disponibile invece: {}", "इसके बजाय उपलब्ध: {}", "Yang tersedia sebagai gantinya: {}",
    ]),
    ("No other installed agent is available", [
        "No other installed agent is available", "没有其他可用的已安装代理", "沒有其他可用的已安裝代理",
        "ほかに使えるインストール済みエージェントはありません", "사용할 수 있는 다른 에이전트가 없습니다",
        "Kein anderer installierter Agent ist verfügbar", "No hay otro agente instalado disponible",
        "Aucun autre agent installé n’est disponible", "Других доступных агентов нет", "Nenhum outro agente instalado disponível", "لا يتوفر أي وكيل آخر مثبّت", "Nessun altro agente installato disponibile", "कोई अन्य इंस्टॉल किया गया एजेंट उपलब्ध नहीं है", "Tidak ada agen terinstal lain yang tersedia",
    ]),
    ("{}. Gave up after {} attempts", [
        "{}. Gave up after {} attempts.", "{}。已尝试 {} 次，不再重试。", "{}。已嘗試 {} 次，不再重試。",
        "{}。{} 回試したため中止しました。", "{}. {}번 시도한 뒤 중단했습니다.",
        "{}. Nach {} Versuchen aufgegeben.", "{}. Se abandonó tras {} intentos.",
        "{}. Abandon après {} tentatives.", "{}. Остановлено после {} попыток.", "{}. Desistiu após {} tentativas.", "{}. تم التوقف بعد {} محاولات.", "{}. Rinuncia dopo {} tentativi.", "{}। {} प्रयासों के बाद प्रयास रोक दिया गया।", "{}. Menyerah setelah {} percobaan.",
    ]),
    ("the agent used all of its {} steps before it finished. Send a follow-up to continue", [
        "The agent used all of its {} steps before it finished. Continue it to go on.", "代理用完了 {} 步仍未完成。点“继续”可接着做。", "代理用完了 {} 步仍未完成。點「繼續」可接著做。",
        "エージェントは {} ステップを使い切りましたが、まだ完了していません。「続ける」で続行できます。", "에이전트가 {}단계를 모두 썼지만 아직 끝나지 않았습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Der Agent hat alle {} Schritte verbraucht und ist noch nicht fertig. Mit „Fortsetzen“ geht es weiter.", "El agente usó sus {} pasos sin terminar. Pulsa «Continuar» para seguir.",
        "L’agent a utilisé ses {} étapes sans terminer. Choisissez « Continuer » pour poursuivre.", "Агент израсходовал все шаги ({}), но не закончил. Нажмите «Продолжить».", "O agente usou todas as suas {} etapas antes de concluir. Continue para prosseguir.", "استخدم الوكيل جميع خطواته البالغة {} قبل أن يكتمل. تابعه للمواصلة.", "L'agente ha usato tutti i suoi {} passaggi prima di terminare. Continua per proseguire.", "एजेंट ने पूरा होने से पहले अपने सभी {} चरणों का उपयोग कर लिया। आगे बढ़ने के लिए इसे जारी रखें।", "Agen menggunakan seluruh {} langkahnya sebelum selesai. Lanjutkan untuk meneruskan.",
    ]),
    ("the output limit of the model cut its reply short. Send a follow-up to continue", [
        "The output limit of the model cut its reply short. Continue it to go on.", "达到模型的输出上限，回复没有写完。点“继续”可接着做。", "已達模型的輸出上限，回覆沒有寫完。點「繼續」可接著做。",
        "モデルの出力上限に達し、返答が途中で終わりました。「続ける」で続行できます。", "모델의 출력 한도에 도달해 답변이 끝나지 않았습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Das Ausgabelimit des Modells hat die Antwort abgeschnitten. Mit „Fortsetzen“ geht es weiter.", "El límite de salida del modelo cortó la respuesta. Pulsa «Continuar» para seguir.",
        "La limite de sortie du modèle a coupé la réponse. Choisissez « Continuer » pour poursuivre.", "Ответ обрезан: достигнут предел вывода модели. Нажмите «Продолжить».", "O limite de saída do modelo cortou a resposta. Continue para prosseguir.", "قطع حدُّ إخراج النموذج الرد. تابعه للمواصلة.", "Il limite di output del modello ha interrotto la risposta. Continua per proseguire.", "मॉडल की आउटपुट सीमा के कारण उत्तर अधूरा रह गया। आगे बढ़ने के लिए इसे जारी रखें।", "Batas keluaran model memotong balasannya. Lanjutkan untuk meneruskan.",
    ]),
    (nola_types::data_tier::CHAT_TEXT_ONLY, [
        "This model may only receive the text of a chat. Choose another model, or change this under Permissions & Data.",
        "这个模型只能接收对话文字。请换一个模型，或在“权限与数据”中更改。", "這個模型只能接收對話文字。請換一個模型，或在「權限與資料」中變更。",
        "このモデルが受け取れるのはチャットの文章だけです。別のモデルを選ぶか、「権限とデータ」で変更してください。", "이 모델은 대화 텍스트만 받을 수 있습니다. 다른 모델을 선택하거나 ‘권한 및 데이터’에서 변경하세요.",
        "Dieses Modell darf nur den Text eines Chats erhalten. Wähle ein anderes Modell oder ändere das unter „Berechtigungen & Daten“.", "Este modelo solo puede recibir el texto de un chat. Elige otro o cámbialo en «Permisos y datos».",
        "Ce modèle ne peut recevoir que le texte d’une conversation. Choisissez-en un autre ou modifiez ce réglage dans « Permissions et données ».", "Эта модель может получать только текст чата. Выберите другую или измените это в разделе «Права и данные».", "Este modelo só pode receber o texto do chat. Escolha outro modelo ou altere isso em Permissões e Dados.", "يمكن لهذا النموذج استقبال نصوص الدردشة فقط. اختر نموذجًا آخر، أو غيّر ذلك ضمن الأذونات والبيانات.", "Questo modello può ricevere solo il testo della chat. Scegli un altro modello oppure modifica l'impostazione in Autorizzazioni e dati.", "यह मॉडल केवल चैट का टेक्स्ट ही प्राप्त कर सकता है। कोई दूसरा मॉडल चुनें, या इसे अनुमतियाँ और डेटा में बदलें।", "Model ini hanya dapat menerima teks obrolan. Pilih model lain, atau ubah pengaturan ini di Izin & Data.",
    ]),
    ("the agent stopped before it finished", [
        "The agent stopped before it finished.", "代理未完成就停止了。", "代理未完成就停止了。",
        "エージェントは完了前に停止しました。", "에이전트가 끝나기 전에 멈췄습니다.",
        "Der Agent wurde beendet, bevor er fertig war.", "El agente se detuvo antes de terminar.",
        "L’agent s’est arrêté avant d’avoir terminé.", "Агент остановился, не закончив работу.", "O agente parou antes de concluir.", "توقف الوكيل قبل أن يكتمل.", "L'agente si è arrestato prima di terminare.", "एजेंट पूरा होने से पहले ही रुक गया।", "Agen berhenti sebelum selesai.",
    ]),
    ("{} stopped unexpectedly ({})", [
        "{} stopped unexpectedly ({}).", "{} 意外退出（{}）。", "{} 意外結束（{}）。", "{} が予期せず終了しました（{}）。", "{}이(가) 예기치 않게 종료되었습니다({}).",
        "{} wurde unerwartet beendet ({}).", "{} se cerró inesperadamente ({}).", "{} s’est arrêté de façon inattendue ({}).", "{} неожиданно завершил работу ({}).", "{} parou inesperadamente ({}).", "توقف {} بشكل غير متوقع ({}).", "{} si è arrestato in modo imprevisto ({}).", "{} अप्रत्याशित रूप से रुक गया ({})।", "{} berhenti secara tidak terduga ({}).",
    ]),
    ("{}. Nola needs a newer version of {}", [
        "{}. Nola needs a newer version of {}.", "{}。Nola 需要更新版本的 {}。", "{}。Nola 需要較新版本的 {}。", "{}。Nola には新しいバージョンの {} が必要です。", "{}. Nola에는 더 새로운 버전의 {}이(가) 필요합니다.",
        "{}. Nola braucht eine neuere Version von {}.", "{}. Nola necesita una versión más reciente de {}.", "{}. Nola a besoin d’une version plus récente de {}.", "{}. Nola нужна более новая версия {}.", "{}. O Nola precisa de uma versão mais recente de {}.", "{}. يحتاج Nola إلى إصدار أحدث من {}.", "{}. Nola richiede una versione più recente di {}.", "{}। Nola को {} के नए संस्करण की आवश्यकता है।", "{}. Nola memerlukan versi {} yang lebih baru.",
    ]),
    ("{} stopped unexpectedly", [
        "{} stopped unexpectedly.", "{} 意外退出。", "{} 意外結束。", "{} が予期せず終了しました。", "{}이(가) 예기치 않게 종료되었습니다.",
        "{} wurde unerwartet beendet.", "{} se cerró inesperadamente.", "{} s’est arrêté de façon inattendue.", "{} неожиданно завершил работу.", "{} parou inesperadamente.", "توقف {} بشكل غير متوقع.", "{} si è arrestato in modo imprevisto.", "{} अप्रत्याशित रूप से रुक गया।", "{} berhenti secara tidak terduga.",
    ]),
    ("{} gave no reply. Check that it is signed in and that its model works", [
        "{} gave no reply. Check that it is signed in and that its model works.", "{} 没有回复。请检查它是否已登录、所用模型是否可用。", "{} 沒有回覆。請檢查它是否已登入、所用模型是否可用。",
        "{} から返答がありません。サインインの状態とモデルが使えるかを確認してください。", "{}이(가) 답하지 않았습니다. 로그인 상태와 모델을 사용할 수 있는지 확인하세요.",
        "{} hat nicht geantwortet. Prüfe, ob du dort angemeldet bist und das Modell funktioniert.", "{} no respondió. Comprueba que tenga la sesión iniciada y que su modelo funcione.",
        "{} n’a pas répondu. Vérifiez qu’il est connecté et que son modèle fonctionne.", "{} не дал ответа. Проверьте, выполнен ли в нём вход и работает ли его модель.", "{} não respondeu. Verifique se está conectado e se o modelo funciona.", "لم يردّ {}. تأكد من تسجيل الدخول ومن أن النموذج يعمل.", "{} non ha risposto. Verifica che abbia effettuato l'accesso e che il suo modello funzioni.", "{} ने कोई उत्तर नहीं दिया। जांचें कि वह साइन इन है और उसका मॉडल काम कर रहा है।", "{} tidak memberikan balasan. Pastikan sudah masuk dan modelnya berfungsi.",
    ]),
    ("{} gave no reply: {}", [
        "{} gave no reply: {}", "{} 没有回复：{}", "{} 沒有回覆：{}", "{} から返答がありません：{}", "{}이(가) 답하지 않았습니다: {}",
        "{} hat nicht geantwortet: {}", "{} no respondió: {}", "{} n’a pas répondu : {}", "{} не дал ответа: {}", "{} não respondeu: {}", "لم يردّ {}: {}", "{} non ha risposto: {}", "{} ने कोई उत्तर नहीं दिया: {}", "{} tidak memberikan balasan: {}",
    ]),
    ("{} ended its turn without a reply ({})", [
        "{} ended without a reply ({}).", "{} 没有回复就结束了（{}）。", "{} 沒有回覆就結束了（{}）。", "{} は返答せずに終了しました（{}）。", "{}이(가) 답하지 않고 끝났습니다({}).",
        "{} hat ohne Antwort aufgehört ({}).", "{} terminó sin responder ({}).", "{} s’est arrêté sans répondre ({}).", "{} завершил работу без ответа ({}).", "{} terminou sem responder ({}).", "انتهى {} بدون رد ({}).", "{} è terminato senza rispondere ({}).", "{} बिना किसी उत्तर के समाप्त हो गया ({})।", "{} berakhir tanpa balasan ({}).",
    ]),
    ("{} does not answer", [
        "{} does not answer.", "{} 没有响应。", "{} 沒有回應。", "{} が応答しません。", "{}이(가) 응답하지 않습니다.",
        "{} reagiert nicht.", "{} no responde.", "{} ne répond pas.", "{} не отвечает.", "{} não responde.", "{} لا يستجيب.", "{} non risponde.", "{} जवाब नहीं दे रहा है।", "{} tidak merespons.",
    ]),
    ("{} did not open a conversation", [
        "{} could not start a conversation.", "{} 无法开始对话。", "{} 無法開始對話。", "{} が会話を開始できませんでした。", "{}이(가) 대화를 시작하지 못했습니다.",
        "{} konnte keine Unterhaltung beginnen.", "{} no pudo iniciar una conversación.", "{} n’a pas pu démarrer de conversation.", "{} не удалось начать беседу.", "{} não conseguiu iniciar uma conversa.", "تعذر على {} بدء محادثة.", "{} non è riuscito ad avviare una conversazione.", "{} बातचीत शुरू नहीं कर सका।", "{} tidak dapat memulai percakapan.",
    ]),
    ("{} is not logged in. {}", [
        "{} is not signed in. {}", "{} 尚未登录。{}", "{} 尚未登入。{}", "{} にサインインしていません。{}", "{}에 로그인되어 있지 않습니다. {}",
        "Bei {} ist niemand angemeldet. {}", "{} no tiene la sesión iniciada. {}", "{} n’est pas connecté. {}", "В {} не выполнен вход. {}", "{} não está conectado. {}", "{} غير مسجّل الدخول. {}", "{} non ha effettuato l'accesso. {}", "{} साइन इन नहीं है। {}", "{} belum masuk. {}",
    ]),
    ("{} does not offer the model {}: {}", [
        "{} does not offer the model {}: {}", "{} 不提供模型 {}：{}", "{} 不提供模型 {}：{}", "{} ではモデル {} を使えません：{}", "{}에서는 {} 모델을 사용할 수 없습니다: {}",
        "{} bietet das Modell {} nicht an: {}", "{} no ofrece el modelo {}: {}", "{} ne propose pas le modèle {} : {}", "{} не предлагает модель {}: {}", "{} não oferece o modelo {}: {}", "{} لا يوفّر النموذج {}: {}", "{} non offre il modello {}: {}", "{} मॉडल {} उपलब्ध नहीं कराता है: {}", "{} tidak menyediakan model {}: {}",
    ]),
    ("Codex closed the connection before it finished", [
        "Codex stopped before it finished.", "Codex 在完成前就退出了。", "Codex 在完成前就結束了。", "Codex は完了前に終了しました。", "Codex가 작업을 마치기 전에 종료되었습니다.",
        "Codex wurde vor dem Abschluss beendet.", "Codex se cerró antes de terminar.", "Codex s’est arrêté avant d’avoir terminé.", "Codex завершил работу раньше времени.", "O Codex parou antes de terminar.", "توقف Codex قبل أن ينتهي.", "Codex si è interrotto prima di terminare.", "Codex पूरा होने से पहले रुक गया।", "Codex berhenti sebelum selesai.",
    ]),
    ("the model returned an empty reply", [
        "The model returned an empty reply.", "模型没有返回内容。", "模型沒有回傳內容。",
        "モデルから空の返答が返されました。", "모델이 빈 답변을 보냈습니다.",
        "Das Modell hat eine leere Antwort gegeben.", "El modelo devolvió una respuesta vacía.",
        "Le modèle a renvoyé une réponse vide.", "Модель вернула пустой ответ.", "O modelo retornou uma resposta vazia.", "أرجع النموذج ردًا فارغًا.", "Il modello ha restituito una risposta vuota.", "मॉडल ने खाली उत्तर लौटाया।", "Model mengembalikan balasan kosong.",
    ]),
    ("the agent repeated itself without progress and was stopped", [
        "The agent repeated itself without progress and was stopped.", "代理一直重复而没有进展，已停止。", "代理一直重複而沒有進展，已停止。",
        "エージェントが進展なく同じ操作を繰り返したため停止しました。", "에이전트가 진전 없이 같은 동작을 반복해 중지했습니다.",
        "Der Agent hat sich ohne Fortschritt wiederholt und wurde beendet.", "El agente se repetía sin avanzar y se detuvo.",
        "L’agent se répétait sans avancer et a été arrêté.", "Агент повторял одно и то же без результата и был остановлен.", "O agente se repetiu sem avançar e foi interrompido.", "كرر الوكيل نفسه دون تقدم وتم إيقافه.", "L'agente si è ripetuto senza progressi ed è stato arrestato.", "एजेंट ने बिना किसी प्रगति के खुद को दोहराया और उसे रोक दिया गया।", "Agen mengulangi tindakan tanpa kemajuan dan dihentikan.",
    ]),
    (COPY_IS_GONE, [
        "The folder with this result was deleted. Continue the task to do it again, or discard it.",
        "保存此成果的文件夹已被删除。可点“继续”重新完成，或放弃该任务。", "保存此成果的資料夾已被刪除。可點「繼續」重新完成，或捨棄該任務。",
        "この成果のフォルダが削除されています。「続ける」でやり直すか、破棄してください。", "이 결과가 있던 폴더가 삭제되었습니다. ‘계속’으로 다시 하거나 버리세요.",
        "Der Ordner mit diesem Ergebnis wurde gelöscht. Setze die Aufgabe fort, um sie neu zu erledigen, oder verwirf sie.", "La carpeta de este resultado se eliminó. Continúa la tarea para rehacerla o descártala.",
        "Le dossier de ce résultat a été supprimé. Continuez la tâche pour la refaire, ou abandonnez-la.", "Папка с этим результатом удалена. Продолжите задачу, чтобы сделать её заново, или отбросьте её.", "A pasta com este resultado foi excluída. Continue a tarefa para refazê-la ou descarte-a.", "تم حذف المجلد الذي يحتوي على هذه النتيجة. تابع المهمة لإجرائها مجددًا، أو تجاهلها.", "La cartella con questo risultato è stata eliminata. Continua l'attività per ripeterla oppure scartala.", "इस परिणाम वाला फ़ोल्डर हटा दिया गया था। इसे फिर से करने के लिए कार्य जारी रखें, या इसे त्याग दें।", "Folder berisi hasil ini telah dihapus. Lanjutkan tugas untuk mengulanginya, atau buang saja.",
    ]),
    ("exit code {}", ["exit code {}", "退出码 {}", "結束代碼 {}", "終了コード {}", "종료 코드 {}", "Exit-Code {}", "código de salida {}", "code de sortie {}", "код выхода {}", "código de saída {}", "رمز الخروج {}", "codice di uscita {}", "एग्ज़िट कोड {}", "kode keluar {}"]),
    ("signal {}", ["signal {}", "信号 {}", "訊號 {}", "シグナル {}", "시그널 {}", "Signal {}", "señal {}", "signal {}", "сигнал {}", "sinal {}", "إشارة {}", "segnale {}", "सिग्नल {}", "sinyal {}"]),
    // The HTTP reason below translates its detail recursively. Match the
    // provider's fixed sentences before its final suggestion is truncated.
    ("On this model, function tools conflict with the requested 'reasoning_effort' in Chat Completions. To disable reasoning in Chat, set 'reasoning_effort' to 'none'.{}", [
        "This model can’t use tools with the selected reasoning effort in Chat Completions. Set reasoning effort to none, or check whether Responses supports both.",
        "此模型在 Chat Completions 中无法以当前推理强度使用工具。可关闭推理（none），或确认 Responses 是否支持这一组合。",
        "此模型在 Chat Completions 中無法以目前的推理強度使用工具。可關閉推理（none），或確認 Responses 是否支援此組合。",
        "このモデルの Chat Completions では、現在の推論強度でツールを使えません。推論強度を「なし」にするか、Responses で併用できるか確認してください。",
        "이 모델의 Chat Completions에서는 현재 추론 강도로 도구를 사용할 수 없습니다. 추론 강도를 ‘없음’으로 설정하거나 Responses에서 둘을 함께 사용할 수 있는지 확인하세요.",
        "Dieses Modell kann in Chat Completions bei der gewählten Denkintensität keine Tools verwenden. Deaktiviere das Schlussfolgern oder prüfe, ob Responses beides unterstützt.",
        "Este modelo no puede usar herramientas con el nivel de razonamiento elegido en Chat Completions. Desactiva el razonamiento o comprueba si Responses admite ambos.",
        "Dans Chat Completions, ce modèle ne peut pas utiliser d’outils avec le niveau de raisonnement choisi. Désactivez le raisonnement ou vérifiez si Responses permet de combiner les deux.",
        "В Chat Completions эта модель не может использовать инструменты при выбранном уровне рассуждений. Отключите рассуждения или проверьте, поддерживает ли Responses такое сочетание.",
        "Este modelo não pode usar ferramentas com o nível de raciocínio selecionado em Chat Completions. Desative o raciocínio ou confira se Responses permite combinar os dois.",
        "لا يمكن لهذا النموذج استخدام الأدوات مع مستوى الاستدلال المحدد في Chat Completions. عطّل الاستدلال أو تحقّق مما إذا كانت Responses تدعم الجمع بينهما.",
        "In Chat Completions questo modello non può usare strumenti con il livello di ragionamento scelto. Disattiva il ragionamento o verifica se Responses consente di combinare entrambi.",
        "Chat Completions में यह मॉडल चुने गए तर्क स्तर के साथ टूल का उपयोग नहीं कर सकता। तर्क बंद करें या जाँचें कि Responses में दोनों का एक साथ उपयोग हो सकता है या नहीं।",
        "Di Chat Completions, model ini tidak dapat menggunakan alat dengan tingkat penalaran yang dipilih. Nonaktifkan penalaran atau periksa apakah Responses mendukung keduanya sekaligus.",
    ]),
    ("Provider returned HTTP {}: {}", [
        "Provider returned HTTP {}: {}", "模型服务返回 HTTP {}：{}", "模型服務傳回 HTTP {}：{}", "モデルサービスが HTTP {} を返しました：{}", "모델 서비스가 HTTP {}을(를) 반환했습니다: {}",
        "Der Anbieter meldet HTTP {}: {}", "El proveedor devolvió HTTP {}: {}", "Le fournisseur a renvoyé HTTP {} : {}", "Поставщик вернул HTTP {}: {}", "O provedor retornou HTTP {}: {}", "أرجع المزوّد HTTP {}: {}", "Il provider ha restituito HTTP {}: {}", "प्रदाता ने HTTP {} लौटाया: {}", "Penyedia mengembalikan HTTP {}: {}",
    ]),
    ("Provider returned HTTP {}.", [
        "Provider returned HTTP {}.", "模型服务返回 HTTP {}。", "模型服務傳回 HTTP {}。", "モデルサービスが HTTP {} を返しました。", "모델 서비스가 HTTP {}을(를) 반환했습니다.",
        "Der Anbieter meldet HTTP {}.", "El proveedor devolvió HTTP {}.", "Le fournisseur a renvoyé HTTP {}.", "Поставщик вернул HTTP {}.", "O provedor retornou HTTP {}.", "أرجع المزوّد HTTP {}.", "Il provider ha restituito HTTP {}.", "प्रदाता ने HTTP {} लौटाया।", "Penyedia mengembalikan HTTP {}.",
    ]),
    ("Network request timed out: {}. Check your connection or provider latency.", [
        "The network request timed out: {}. Check your connection and try again.", "网络请求超时：{}。请检查网络后重试。", "網路請求逾時：{}。請檢查網路後重試。",
        "ネットワーク要求がタイムアウトしました：{}。接続を確認して再試行してください。", "네트워크 요청 시간이 초과되었습니다: {}. 연결을 확인한 후 다시 시도하세요.",
        "Zeitüberschreitung im Netzwerk: {}. Prüfe die Verbindung und versuche es erneut.", "La solicitud de red tardó demasiado: {}. Comprueba la conexión y vuelve a intentarlo.",
        "La requête réseau a expiré : {}. Vérifiez la connexion et réessayez.", "Истекло время сетевого запроса: {}. Проверьте подключение и повторите попытку.", "A solicitação de rede expirou: {}. Verifique sua conexão e tente novamente.", "انتهت مهلة طلب الشبكة: {}. تحقق من اتصالك وحاول مرة أخرى.", "Richiesta di rete scaduta: {}. Controlla la connessione e riprova.", "नेटवर्क अनुरोध का समय समाप्त हो गया: {}। अपना कनेक्शन जाँचें और फिर से प्रयास करें।", "Permintaan jaringan kehabisan waktu: {}. Periksa koneksi Anda dan coba lagi.",
    ]),
    ("Could not connect to model provider: {}. Check network, proxy, and endpoint URL.", [
        "Could not connect to the model provider: {}. Check the network, the proxy and the address.", "无法连接模型服务：{}。请检查网络、代理和服务地址。", "無法連線至模型服務：{}。請檢查網路、代理伺服器和服務位址。",
        "モデルサービスに接続できません：{}。ネットワーク、プロキシ、接続先 URL を確認してください。", "모델 서비스에 연결할 수 없습니다: {}. 네트워크, 프록시, 서비스 주소를 확인하세요.",
        "Keine Verbindung zum Modellanbieter: {}. Prüfe Netzwerk, Proxy und Adresse.", "No se pudo conectar con el proveedor del modelo: {}. Comprueba la red, el proxy y la dirección.",
        "Connexion au fournisseur du modèle impossible : {}. Vérifiez le réseau, le proxy et l’adresse.", "Не удалось подключиться к поставщику модели: {}. Проверьте сеть, прокси и адрес.", "Não foi possível conectar ao provedor do modelo: {}. Verifique a rede, o proxy e o endereço.", "تعذر الاتصال بمزوّد النموذج: {}. تحقق من الشبكة والوكيل والعنوان.", "Impossibile connettersi al provider del modello: {}. Controlla rete, proxy e indirizzo.", "मॉडल प्रदाता से कनेक्ट नहीं हो सका: {}। नेटवर्क, प्रॉक्सी और पता जाँचें।", "Tidak dapat terhubung ke penyedia model: {}. Periksa jaringan, proksi, dan alamatnya.",
    ]),
    ("Network error: {}", ["Network error: {}", "网络错误：{}", "網路錯誤：{}", "ネットワークエラー：{}", "네트워크 오류: {}", "Netzwerkfehler: {}", "Error de red: {}", "Erreur réseau : {}", "Ошибка сети: {}", "Erro de rede: {}", "خطأ في الشبكة: {}", "Errore di rete: {}", "नेटवर्क त्रुटि: {}", "Kesalahan jaringan: {}"]),
    ("Stream I/O error: {}", STREAM_INTERRUPTED),
    ("Provider stream error: {} SSE stream ended prematurely without {}", STREAM_INTERRUPTED),
    ("Provider stream error: {}", [
        "The model provider reported an error: {}", "模型服务返回错误：{}", "模型服務傳回錯誤：{}", "モデルサービスがエラーを返しました：{}", "모델 서비스가 오류를 반환했습니다: {}",
        "Der Modellanbieter meldet einen Fehler: {}", "El proveedor del modelo devolvió un error: {}", "Le fournisseur du modèle a signalé une erreur : {}", "Поставщик модели сообщил об ошибке: {}", "O provedor do modelo relatou um erro: {}", "أبلغ موفر النموذج عن خطأ: {}", "Il provider del modello ha segnalato un errore: {}", "मॉडल प्रदाता ने त्रुटि रिपोर्ट की: {}", "Penyedia model melaporkan kesalahan: {}",
    ]),
    ("Invalid JSON response from provider: {}", [
        "The model provider sent an unreadable reply: {}", "模型服务的回复无法解析：{}", "模型服務的回覆無法解析：{}", "モデルサービスの応答を読み取れません：{}", "모델 서비스의 응답을 읽을 수 없습니다: {}",
        "Die Antwort des Modellanbieters ist nicht lesbar: {}", "No se pudo leer la respuesta del proveedor del modelo: {}", "Réponse illisible du fournisseur du modèle : {}", "Не удалось разобрать ответ поставщика модели: {}", "O provedor do modelo enviou uma resposta ilegível: {}", "أرسل موفر النموذج ردًا غير قابل للقراءة: {}", "Il provider del modello ha inviato una risposta illeggibile: {}", "मॉडल प्रदाता ने अपठनीय उत्तर भेजा: {}", "Penyedia model mengirim balasan yang tidak dapat dibaca: {}",
    ]),
    ("Media attachment error: {}", [
        "The attachment cannot be sent: {}", "附件无法发送：{}", "附件無法傳送：{}", "添付ファイルを送信できません：{}", "첨부 파일을 보낼 수 없습니다: {}",
        "Der Anhang lässt sich nicht senden: {}", "No se puede enviar el archivo adjunto: {}", "La pièce jointe ne peut pas être envoyée : {}", "Не удалось отправить вложение: {}", "Não foi possível enviar o anexo: {}", "تعذر إرسال المرفق: {}", "Impossibile inviare l'allegato: {}", "अटैचमेंट नहीं भेजा जा सकता: {}", "Lampiran tidak dapat dikirim: {}",
    ]),
    ("Model entered a repetitive reasoning loop and was stopped.", [
        "The model repeated itself and was stopped.", "模型陷入重复，已停止。", "模型陷入重複，已停止。", "モデルが同じ内容を繰り返したため停止しました。", "모델이 같은 내용을 반복하여 중지했습니다.",
        "Das Modell wiederholte sich und wurde gestoppt.", "El modelo se repetía y se detuvo.", "Le modèle se répétait et a été arrêté.", "Модель повторялась и была остановлена.", "O modelo se repetiu e foi interrompido.", "كرر النموذج نفسه وتم إيقافه.", "Il modello si è ripetuto ed è stato arrestato.", "मॉडल ने खुद को दोहराया और उसे रोक दिया गया।", "Model mengulangi dirinya sendiri dan dihentikan.",
    ]),
    ("Storage error: {}", [
        "Nola could not read or save its data: {}", "Nola 无法读取或保存数据：{}", "Nola 無法讀取或儲存資料：{}", "Nola がデータを読み書きできませんでした：{}", "Nola가 데이터를 읽거나 저장할 수 없습니다: {}",
        "Nola konnte Daten nicht lesen oder speichern: {}", "Nola no pudo leer o guardar sus datos: {}", "Nola n’a pas pu lire ou enregistrer ses données : {}", "Nola не удалось прочитать или сохранить данные: {}", "O Nola não conseguiu ler ou salvar seus dados: {}", "تعذّر على Nola قراءة بياناته أو حفظها: {}", "Nola non è riuscito a leggere o salvare i propri dati: {}", "Nola अपना डेटा पढ़ या सहेज नहीं सका: {}", "Nola tidak dapat membaca atau menyimpan datanya: {}",
    ]),
    (nola_engine::loop_runner::UNREADABLE_CHAT, UNREADABLE_CHAT),
    ("This conversation was changed from another window at the same time. Reload it and try again.", [
        "This conversation was changed from another window at the same time. Reload it and try again.", "这个对话同时在另一个窗口中被修改，请刷新后重试。", "這個對話同時在另一個視窗中被修改，請重新整理後重試。",
        "この会話は同時に別のウィンドウで変更されました。再読み込みして再試行してください。", "이 대화가 동시에 다른 창에서 변경되었습니다. 새로 고친 후 다시 시도하세요.",
        "Diese Unterhaltung wurde gleichzeitig in einem anderen Fenster geändert. Lade sie neu und versuche es erneut.", "Esta conversación se modificó a la vez desde otra ventana. Vuelve a cargarla e inténtalo de nuevo.",
        "Cette conversation a été modifiée en même temps depuis une autre fenêtre. Rechargez-la puis réessayez.", "Эту беседу одновременно изменили в другом окне. Обновите её и повторите попытку.", "Esta conversa foi alterada em outra janela ao mesmo tempo. Recarregue-a e tente novamente.", "تم تعديل هذه المحادثة من نافذة أخرى في الوقت نفسه. أعد تحميلها وحاول مرة أخرى.", "Questa conversazione è stata modificata contemporaneamente da un'altra finestra. Ricaricala e riprova.", "इस बातचीत को एक ही समय में किसी दूसरी विंडो से बदला गया था। इसे रीलोड करें और फिर प्रयास करें।", "Percakapan ini diubah dari jendela lain pada saat yang sama. Muat ulang dan coba lagi.",
    ]),
    ("the follow-up has no text", [
        "The follow-up has no text.", "继续指令不能为空。", "繼續指令不能為空。",
        "続ける指示が空です。", "이어서 보낼 내용이 비어 있습니다.",
        "Die Folgeanweisung enthält keinen Text.", "La instrucción de seguimiento no tiene texto.",
        "La consigne de suivi est vide.", "Текст продолжения пуст.", "O acompanhamento não tem texto.", "رسالة المتابعة لا تحتوي على نص.", "Il messaggio di follow-up è vuoto.", "फ़ॉलो-अप में कोई टेक्स्ट नहीं है।", "Tindak lanjut tidak memiliki teks.",
    ]),
    ("this task has not started yet", [
        "This task has not started yet.", "此任务尚未开始。", "此任務尚未開始。",
        "このタスクはまだ開始されていません。", "이 작업은 아직 시작되지 않았습니다.",
        "Diese Aufgabe hat noch nicht begonnen.", "Esta tarea aún no ha empezado.",
        "Cette tâche n’a pas encore commencé.", "Эта задача ещё не началась.", "Esta tarefa ainda não foi iniciada.", "لم تبدأ هذه المهمة بعد.", "Questa attività non è ancora iniziata.", "यह कार्य अभी शुरू नहीं हुआ है।", "Tugas ini belum dimulai.",
    ]),
    ("this task is still running. Wait for it, or cancel the run first", [
        "This task is still running. Wait for it, or cancel the run first.", "此任务仍在运行。请等待其完成，或先停止本轮任务。", "此任務仍在執行。請等待其完成，或先停止本輪任務。",
        "このタスクは実行中です。完了を待つか、先に実行を中止してください。", "이 작업은 아직 실행 중입니다. 끝날 때까지 기다리거나 먼저 실행을 중지하세요.",
        "Diese Aufgabe läuft noch. Warte ab oder brich den Lauf zuerst ab.", "Esta tarea sigue en curso. Espera a que termine o detén primero la ejecución.",
        "Cette tâche est encore en cours. Attendez sa fin ou arrêtez d’abord l’exécution.", "Эта задача ещё выполняется. Дождитесь завершения или сначала остановите запуск.", "Esta tarefa ainda está em execução. Aguarde ou cancele a execução primeiro.", "لا تزال هذه المهمة قيد التشغيل. انتظر انتهاءها، أو ألغِ التشغيل أولاً.", "Questa attività è ancora in esecuzione. Attendi oppure annulla prima l'esecuzione.", "यह कार्य अभी चल रहा है। इसकी प्रतीक्षा करें, या पहले रन को रद्द करें।", "Tugas ini masih berjalan. Tunggu hingga selesai, atau batalkan prosesnya terlebih dahulu.",
    ]),
    ("this result is already in the workspace. Undo it with Git instead", [
        "This result is already in the workspace. Undo it with Git instead.", "此成果已合并进工作区。请改用 Git 撤销。", "此成果已合併進工作區。請改用 Git 復原。",
        "この成果はすでにワークスペースにマージされています。Git で元に戻してください。", "이 결과는 이미 작업 공간에 병합되었습니다. Git으로 되돌리세요.",
        "Dieses Ergebnis ist bereits im Arbeitsbereich. Mache es stattdessen mit Git rückgängig.", "Este resultado ya está en el espacio de trabajo. Deshazlo con Git.",
        "Ce résultat est déjà dans l’espace de travail. Annulez-le plutôt avec Git.", "Этот результат уже в рабочей области. Отмените его через Git.", "Este resultado já está no workspace. Use o Git para desfazê-lo.", "هذه النتيجة موجودة بالفعل في مساحة العمل. تراجع عنها باستخدام Git بدلاً من ذلك.", "Questo risultato è già nel workspace. Annullalo invece con Git.", "यह परिणाम पहले से वर्कस्पेस में है। इसके बजाय इसे Git से पूर्ववत करें।", "Hasil ini sudah ada di workspace. Urungkan menggunakan Git sebagai gantinya.",
    ]),
    ("this work item has no changes to merge", [
        "This task has no changes to merge.", "此任务没有可合并的改动。", "此任務沒有可合併的變更。",
        "このタスクにはマージする変更がありません。", "이 작업에는 병합할 변경 사항이 없습니다.",
        "Diese Aufgabe hat keine Änderungen zum Zusammenführen.", "Esta tarea no tiene cambios para fusionar.",
        "Cette tâche n’a aucune modification à fusionner.", "У этой задачи нет изменений для слияния.", "Esta tarefa não tem alterações para fazer merge.", "لا تحتوي هذه المهمة على تغييرات لدمجها.", "Questa attività non ha modifiche da unire.", "इस कार्य में मर्ज करने के लिए कोई बदलाव नहीं है।", "Tugas ini tidak memiliki perubahan untuk di-merge.",
    ]),
    ("not allowed: {}", [
        "Not allowed: {}", "不被允许：{}", "不被允許：{}",
        "許可されていません: {}", "허용되지 않음: {}",
        "Nicht erlaubt: {}", "No permitido: {}",
        "Non autorisé : {}", "Не разрешено: {}", "Não permitido: {}", "غير مسموح به: {}", "Non consentito: {}", "अनुमति नहीं है: {}", "Tidak diizinkan: {}",
    ]),
    ("the task crashed: {}", [
        "The task crashed: {}", "任务异常退出：{}", "任務異常結束：{}",
        "タスクが異常終了しました: {}", "작업이 비정상 종료되었습니다: {}",
        "Die Aufgabe ist abgestürzt: {}", "La tarea falló inesperadamente: {}",
        "La tâche s’est interrompue brutalement : {}", "Задача аварийно завершилась: {}", "A tarefa falhou inesperadamente: {}", "تعطّلت المهمة: {}", "L'attività si è arrestata in modo anomalo: {}", "कार्य क्रैश हो गया: {}", "Tugas mengalami crash: {}",
    ]),
    ("{} failed: {}", ["{} failed: {}", "{} 出错：{}", "{} 發生錯誤：{}", "{} でエラーが発生しました：{}", "{} 오류: {}", "{} ist fehlgeschlagen: {}", "{} falló: {}", "{} a échoué : {}", "{}: ошибка: {}", "{} falhou: {}", "فشل {}: {}", "{} non riuscito: {}", "{} विफल रहा: {}", "{} gagal: {}"]),
    // Why a message was not taken at all.
    ("workspace_unavailable", [
        "The folder of this conversation is not there any more. Choose another folder.", "这个会话的文件夹已不在原处。请另选一个文件夹。", "這個對話的資料夾已不在原處。請另選一個資料夾。",
        "この会話のフォルダーが見つかりません。別のフォルダーを選んでください。", "이 대화의 폴더를 찾을 수 없습니다. 다른 폴더를 선택하세요.",
        "Der Ordner dieser Unterhaltung ist nicht mehr vorhanden. Wähle einen anderen Ordner.", "La carpeta de esta conversación ya no está. Elige otra carpeta.",
        "Le dossier de cette conversation n’est plus là. Choisissez un autre dossier.", "Папки этого разговора больше нет. Выберите другую папку.",
        "A pasta desta conversa não existe mais. Escolha outra pasta.", "لم يعد مجلد هذه المحادثة موجودًا. اختر مجلدًا آخر.", "La cartella di questa conversazione non esiste più. Scegli un’altra cartella.", "इस बातचीत का फ़ोल्डर अब मौजूद नहीं है। कोई दूसरा फ़ोल्डर चुनें।", "Folder percakapan ini sudah tidak ada. Pilih folder lain.",
    ]),
    ("This Bot is paused.", [
        "This Bot is paused.", "这个 Bot 已暂停。", "這個 Bot 已暫停。", "この Bot は一時停止中です。", "이 Bot은 일시 중지되었습니다.",
        "Dieser Bot ist pausiert.", "Este Bot está en pausa.", "Ce Bot est en pause.", "Этот Bot приостановлен.",
        "Este Bot está pausado.", "هذا الـ Bot متوقف مؤقتًا.", "Questo Bot è in pausa.", "यह Bot रुका हुआ है।", "Bot ini dijeda.",
    ]),
    ("External agent execution is disabled by security policy.", [
        "The security settings do not allow external agents.", "安全设置不允许使用外部代理。", "安全設定不允許使用外部代理。",
        "セキュリティ設定により外部エージェントは使えません。", "보안 설정에서 외부 에이전트를 허용하지 않습니다.",
        "Die Sicherheitseinstellungen erlauben keine externen Agenten.", "Los ajustes de seguridad no permiten agentes externos.",
        "Les réglages de sécurité n’autorisent pas les agents externes.", "Настройки безопасности не разрешают внешних агентов.",
        "As configurações de segurança não permitem agentes externos.", "لا تسمح إعدادات الأمان بالوكلاء الخارجيين.", "Le impostazioni di sicurezza non consentono agenti esterni.", "सुरक्षा सेटिंग्स बाहरी एजेंट की अनुमति नहीं देतीं।", "Pengaturan keamanan tidak mengizinkan agen eksternal.",
    ]),
    ("chatgpt_plan_local_only", [
        "This model uses your ChatGPT plan and answers only on the computer itself.", "这个模型使用你的 ChatGPT 套餐，只能在电脑本机上使用。", "這個模型使用你的 ChatGPT 方案，只能在電腦本機上使用。",
        "このモデルは ChatGPT プランを使うため、コンピューター本体でのみ利用できます。", "이 모델은 ChatGPT 요금제를 사용하므로 컴퓨터에서 직접 사용할 때만 답합니다.",
        "Dieses Modell nutzt dein ChatGPT-Abo und antwortet nur am Computer selbst.", "Este modelo usa tu plan de ChatGPT y solo responde en el propio ordenador.",
        "Ce modèle utilise votre offre ChatGPT et ne répond que sur l’ordinateur lui-même.", "Эта модель использует ваш план ChatGPT и отвечает только на самом компьютере.",
        "Este modelo usa seu plano do ChatGPT e só responde no próprio computador.", "يستخدم هذا النموذج خطة ChatGPT لديك ولا يجيب إلا على الكمبيوتر نفسه.", "Questo modello usa il tuo piano ChatGPT e risponde solo sul computer stesso.", "यह मॉडल आपका ChatGPT प्लान इस्तेमाल करता है और सिर्फ़ कंप्यूटर पर ही जवाब देता है।", "Model ini memakai paket ChatGPT Anda dan hanya menjawab di komputer itu sendiri.",
    ]),
    ("chatgpt_plan_reauthorization_required", [
        "Your ChatGPT session has expired. Sign in again under Connections.", "ChatGPT 登录已过期。请在「连接」中重新登录。", "ChatGPT 登入已過期。請在「連線」中重新登入。",
        "ChatGPT のログイン期限が切れました。「接続」からもう一度ログインしてください。", "ChatGPT 로그인 세션이 만료되었습니다. 연결 탭에서 다시 로그인하세요.",
        "Deine ChatGPT-Sitzung ist abgelaufen. Melde dich unter „Verbindungen“ erneut an.", "Tu sesión de ChatGPT ha caducado. Vuelve a iniciar sesión en Conexiones.",
        "Votre session ChatGPT a expiré. Reconnectez-vous dans Connexions.", "Срок действия сеанса ChatGPT истёк. Войдите снова в разделе «Подключения».",
        "Sua sessão do ChatGPT expirou. Entre novamente em Conexões.", "انتهت صلاحية جلسة ChatGPT. سجّل الدخول مرة أخرى ضمن الاتصالات.", "La tua sessione ChatGPT è scaduta. Accedi nuovamente in Connessioni.",
        "आपका ChatGPT सत्र समाप्त हो गया है। कनेक्शन के अंतर्गत फिर से साइन इन करें।", "Sesi ChatGPT Anda telah berakhir. Masuk kembali di bawah Koneksi.",
    ]),
    ("chatgpt_model_unavailable", [
        "This model is unavailable for the current ChatGPT account. Check your sign-in under Connections or choose another model.", "当前 ChatGPT 账号无法使用此模型。请在「连接」中确认登录账号，或选择其他模型。", "目前的 ChatGPT 帳號無法使用此模型。請在「連線」中確認登入的帳號，或選擇其他模型。",
        "現在の ChatGPT アカウントではこのモデルを使用できません。「接続」でログイン中のアカウントを確認するか、別のモデルを選択してください。", "현재 ChatGPT 계정에서 이 모델을 사용할 수 없습니다. 연결 탭에서 로그인한 계정을 확인하거나 다른 모델을 선택하세요.",
        "Dieses Modell ist für das aktuelle ChatGPT-Konto nicht verfügbar. Prüfe deine Anmeldung unter „Verbindungen“ oder wähle ein anderes Modell.", "Este modelo no está disponible para la cuenta de ChatGPT actual. Revisa tu sesión en Conexiones o elige otro modelo.",
        "Ce modèle est indisponible pour le compte ChatGPT actuel. Vérifiez votre compte dans Connexions ou choisissez un autre modèle.", "Эта модель недоступна для текущего аккаунта ChatGPT. Проверьте аккаунт в разделе «Подключения» или выберите другую модель.",
        "Este modelo está indisponível para a conta ChatGPT atual. Verifique seu login em Conexões ou escolha outro modelo.", "هذا النموذج غير متاح لحساب ChatGPT الحالي. تحقق من تسجيل دخولك في الاتصالات أو اختر نموذجاً آخر.", "Questo modello non è disponibile per l'account ChatGPT attuale. Controlla l'accesso in Connessioni o scegli un altro modello.",
        "यह मॉडल वर्तमान ChatGPT खाते के लिए उपलब्ध नहीं है। कनेक्शन में अपना साइन-इन जाँचें या कोई दूसरा मॉडल चुनें।", "Model ini tidak tersedia untuk akun ChatGPT saat ini. Periksa proses masuk Anda di Koneksi atau pilih model lain.",
    ]),
    ("chatgpt_request_failed", [
        "Couldn’t complete the ChatGPT account request. Please try again later.", "暂时无法完成 ChatGPT 账号操作，请稍后重试。", "暫時無法完成 ChatGPT 帳號操作，請稍後再試。",
        "ChatGPT アカウントの操作を完了できませんでした。しばらくしてから再試行してください。", "ChatGPT 계정 요청을 처리하지 못했습니다. 잠시 후 다시 시도해 주세요.",
        "Die ChatGPT-Kontoanfrage ist fehlgeschlagen. Bitte versuche es später erneut.", "No se pudo completar la solicitud de la cuenta de ChatGPT. Inténtalo de nuevo más tarde.",
        "Impossible de traiter la demande liée à votre compte ChatGPT. Réessayez plus tard.", "Не удалось выполнить запрос для аккаунта ChatGPT. Повторите попытку позже.",
        "Não foi possível concluir a solicitação da conta do ChatGPT. Tente novamente mais tarde.", "تعذر إكمال طلب حساب ChatGPT. يرجى المحاولة لاحقًا.", "Impossibile completare la richiesta dell'account ChatGPT. Riprova più tardi.",
        "ChatGPT खाता अनुरोध पूरा नहीं हो सका। कृपया बाद में फिर प्रयास करें।", "Tidak dapat menyelesaikan permintaan akun ChatGPT. Silakan coba lagi nanti.",
    ]),
    ("model_changed", [
        "The settings of this model changed just now. Send the message again.", "这个模型的设置刚刚改变了。请重新发送消息。", "這個模型的設定剛剛改變了。請重新傳送訊息。",
        "このモデルの設定が変更されました。メッセージをもう一度送信してください。", "이 모델의 설정이 방금 변경되었습니다. 메시지를 다시 보내세요.",
        "Die Einstellungen dieses Modells wurden gerade geändert. Sende die Nachricht noch einmal.", "Los ajustes de este modelo acaban de cambiar. Vuelve a enviar el mensaje.",
        "Les réglages de ce modèle viennent de changer. Renvoyez le message.", "Настройки этой модели только что изменились. Отправьте сообщение ещё раз.",
        "As configurações deste modelo acabaram de mudar. Envie a mensagem novamente.", "تغيّرت إعدادات هذا النموذج للتو. أرسل الرسالة مرة أخرى.", "Le impostazioni di questo modello sono appena cambiate. Invia di nuovo il messaggio.",
        "इस मॉडल की सेटिंग अभी बदली हैं। संदेश फिर से भेजें।", "Pengaturan model ini baru saja berubah. Kirim ulang pesannya.",
    ]),
    ("model_not_configured", NO_MODEL), ("no model configured{}", NO_MODEL),
    ("conversation_busy", BUSY), ("bot_paused", PAUSED),
];

/// What went wrong at the model provider, and what to do about it. The code and the provider's own words stand between.
const PROVIDER_FAILURES: &[([&str; 14], [&str; 14])] = &[
    (["Authentication failed", "身份验证失败", "身分驗證失敗", "認証に失敗しました", "인증에 실패했습니다", "Anmeldung fehlgeschlagen", "Error de autenticación", "Échec de l’authentification", "Ошибка авторизации", "Falha na autenticação", "فشلت المصادقة", "Autenticazione non riuscita", "प्रमाणीकरण विफल रहा", "Autentikasi gagal"],
     ["Check your API key or sign-in credentials.", "请检查 API 密钥或重新登录。", "請檢查 API 金鑰或重新登入。", "API キーまたはサインイン情報を確認してください。", "API 키 또는 로그인 정보를 확인하세요.",
      "Prüfe den API-Schlüssel oder melde dich erneut an.", "Comprueba la clave API o vuelve a iniciar sesión.", "Vérifiez la clé API ou reconnectez-vous.", "Проверьте ключ API или войдите снова.", "Verifique sua chave de API ou credenciais de acesso.", "تحقق من مفتاح API أو بيانات تسجيل الدخول الخاصة بك.", "Controlla la chiave API o le credenziali di accesso.", "अपनी API कुंजी या साइन-इन क्रेडेंशियल जाँचें।", "Periksa kunci API atau kredensial masuk Anda."]),
    (["Access denied", "访问被拒绝", "存取遭拒", "アクセスが拒否されました", "접근이 거부되었습니다", "Zugriff verweigert", "Acceso denegado", "Accès refusé", "Доступ запрещён", "Acesso negado", "تم رفض الوصول", "Accesso negato", "एक्सेस अस्वीकृत", "Akses ditolak"],
     ["Verify API key permissions, billing, or account/region access.", "请检查密钥权限、账单，以及账号或地区是否可用。", "請檢查金鑰權限、帳單，以及帳號或地區是否可用。", "API キーの権限、請求、アカウントや地域の制限を確認してください。", "API 키 권한, 결제, 계정 또는 지역 제한을 확인하세요.",
      "Prüfe die Rechte des API-Schlüssels, die Abrechnung und den Zugang für Konto oder Region.", "Comprueba los permisos de la clave API, la facturación y el acceso de la cuenta o la región.",
      "Vérifiez les droits de la clé API, la facturation et l’accès du compte ou de la région.", "Проверьте права ключа API, оплату и доступность для аккаунта или региона.", "Verifique as permissões da chave de API, o faturamento ou o acesso da conta/região.", "تحقّق من أذونات مفتاح API أو الفوترة أو صلاحية الوصول للحساب/المنطقة.", "Verifica i permessi della chiave API, la fatturazione o l'accesso dell'account/regione.", "API कुंजी की अनुमतियाँ, बिलिंग, या खाता/क्षेत्र एक्सेस जांचें।", "Periksa izin kunci API, penagihan, atau akses akun/wilayah."]),
    (["Model or endpoint not found", "找不到模型或接口", "找不到模型或端點", "モデルまたは接続先が見つかりません", "모델 또는 엔드포인트를 찾을 수 없습니다", "Modell oder Endpunkt nicht gefunden", "No se encontró el modelo o la dirección", "Modèle ou adresse introuvable", "Модель или адрес не найдены", "Modelo ou endpoint não encontrado", "النموذج أو نقطة النهاية غير موجودة", "Modello o endpoint non trovato", "मॉडल या एंडपॉइंट नहीं मिला", "Model atau endpoint tidak ditemukan"],
     ["Check the configured model ID and provider base URL.", "请检查模型 ID 和服务地址。", "請檢查模型 ID 和服務位址。", "モデル ID と接続先 URL を確認してください。", "모델 ID와 서비스 주소를 확인하세요.",
      "Prüfe die Modell-ID und die Adresse des Anbieters.", "Comprueba el ID del modelo y la dirección del proveedor.", "Vérifiez l’identifiant du modèle et l’adresse du fournisseur.", "Проверьте ID модели и адрес поставщика.", "Verifique o ID do modelo configurado e a URL base do provedor.", "تحقق من معرّف النموذج المُعدّ وعنوان URL الأساسي للمزوّد.", "Controlla l'ID del modello configurato e l'URL di base del provider.", "कॉन्फ़िगर किया गया मॉडल ID और प्रदाता बेस URL जाँचें।", "Periksa ID model yang dikonfigurasi dan URL dasar penyedia."]),
    (["Provider request timed out", "模型服务响应超时", "模型服務回應逾時", "モデルサービスの応答がタイムアウトしました", "모델 서비스 응답 시간이 초과되었습니다", "Zeitüberschreitung beim Anbieter", "El proveedor tardó demasiado en responder", "Le fournisseur a mis trop de temps à répondre", "Истекло время ожидания ответа поставщика", "Tempo limite da solicitação ao provedor esgotado", "انتهت مهلة طلب المزوّد", "Richiesta al provider scaduta", "प्रदाता अनुरोध का समय समाप्त हो गया", "Waktu permintaan penyedia habis"],
     ["Please retry or check network connectivity.", "请重试，或检查网络连接。", "請重試，或檢查網路連線。", "再試行するか、ネットワーク接続を確認してください。", "다시 시도하거나 네트워크 연결을 확인하세요.",
      "Versuche es erneut oder prüfe die Netzwerkverbindung.", "Vuelve a intentarlo o comprueba la conexión de red.", "Réessayez ou vérifiez la connexion réseau.", "Повторите попытку или проверьте подключение к сети.", "Tente novamente ou verifique a conectividade de rede.", "يرجى إعادة المحاولة أو التحقق من اتصال الشبكة.", "Riprova o controlla la connettività di rete.", "कृपया पुनः प्रयास करें या नेटवर्क कनेक्टिविटी जांचें।", "Silakan coba lagi atau periksa koneksi jaringan."]),
    (["Rate limit or quota exceeded", "请求过于频繁或额度已用完", "請求過於頻繁或額度已用完", "リクエスト数または利用枠の上限に達しました", "요청 한도 또는 할당량을 초과했습니다", "Anfragelimit oder Kontingent erschöpft", "Se superó el límite de solicitudes o la cuota", "Limite de requêtes ou quota dépassé", "Превышен лимит запросов или квота", "Limite de taxa ou cota excedido", "تم تجاوز حد المعدل أو الحصة", "Limite di frequenza o quota superati", "रेट सीमा या कोटा पार हो गया", "Batas laju atau kuota terlampaui"],
     ["Wait a moment before retrying, or check your provider quota/plan.", "请稍后重试，或检查服务商的额度和套餐。", "請稍後重試，或檢查服務商的額度和方案。", "しばらく待って再試行するか、プロバイダーの利用枠を確認してください。", "잠시 후 다시 시도하거나 제공업체의 할당량과 요금제를 확인하세요.",
      "Warte kurz und versuche es erneut oder prüfe das Kontingent beim Anbieter.", "Espera un momento y vuelve a intentarlo, o revisa la cuota y el plan del proveedor.", "Patientez avant de réessayer, ou vérifiez le quota et l’offre du fournisseur.", "Подождите и повторите попытку или проверьте квоту и тариф у поставщика.", "Aguarde um momento antes de tentar novamente ou verifique a cota/plano do seu provedor.", "انتظر لحظة قبل إعادة المحاولة، أو تحقّق من حصة/خطة المزوّد.", "Attendi un momento prima di riprovare oppure controlla la quota/il piano del provider.", "फिर से प्रयास करने से पहले कुछ देर प्रतीक्षा करें, या अपने प्रदाता का कोटा/प्लान जांचें।", "Tunggu sebentar sebelum mencoba lagi, atau periksa kuota/paket penyedia Anda."]),
    (["Provider service temporarily unavailable", "模型服务暂时不可用", "模型服務暫時無法使用", "モデルサービスが一時的に利用できません", "모델 서비스를 일시적으로 사용할 수 없습니다", "Der Dienst des Anbieters ist vorübergehend nicht verfügbar", "El servicio del proveedor no está disponible por el momento", "Le service du fournisseur est momentanément indisponible", "Сервис поставщика временно недоступен", "Serviço do provedor temporariamente indisponível", "خدمة المزوّد غير متاحة مؤقتاً", "Servizio del provider temporaneamente non disponibile", "प्रदाता सेवा अस्थायी रूप से अनुपलब्ध है", "Layanan penyedia tidak tersedia sementara"],
     ["This is an upstream outage or overload — please retry shortly.", "服务商故障或过载，请稍后重试。", "服務商故障或過載，請稍後重試。", "プロバイダー側の障害または過負荷です。しばらくしてから再試行してください。", "제공업체의 장애 또는 과부하입니다. 잠시 후 다시 시도하세요.",
      "Der Anbieter ist gestört oder überlastet. Versuche es in Kürze erneut.", "El proveedor tiene una avería o está saturado. Vuelve a intentarlo en breve.", "Le fournisseur est en panne ou surchargé. Réessayez dans un instant.", "У поставщика сбой или перегрузка. Повторите попытку чуть позже.", "Há uma interrupção ou sobrecarga no serviço upstream — tente novamente em breve.", "يوجد انقطاع أو حمل زائد في الخدمة المصدر — يُرجى إعادة المحاولة بعد قليل.", "Si tratta di un'interruzione o sovraccarico upstream — riprova tra poco.", "यह अपस्ट्रीम आउटेज या ओवरलोड है — कृपया थोड़ी देर बाद फिर प्रयास करें।", "Terjadi gangguan atau kelebihan beban pada layanan upstream — silakan coba lagi sebentar lagi."]),
];

fn provider_failure(text: &str, locale: TuiLocale) -> Option<String> {
    let (what, hint) = PROVIDER_FAILURES.iter().find(|(what, _)| text.starts_with(what[0]))?;
    let between = text.strip_prefix(what[0])?.strip_suffix(hint[0])?;
    let (values, shape) = match values_in(" (HTTP {}): {}. ", between) {
        Some(values) => (values, locale.pick(["{} (HTTP {}): {}. {}", "{}（HTTP {}）：{}。{}", "{}（HTTP {}）：{}。{}", "{}（HTTP {}）：{}。{}", "{}(HTTP {}): {}. {}",
            "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}) : {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}"])),
        None => (values_in(" (HTTP {}). ", between)?, locale.pick(["{} (HTTP {}). {}", "{}（HTTP {}）。{}", "{}（HTTP {}）。{}", "{}（HTTP {}）。{}", "{}(HTTP {}). {}",
            "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}"])),
    };
    let mut parts = std::iter::once(locale.pick(*what)).chain(values).chain(std::iter::once(locale.pick(*hint)));
    Some(shape.split("{}").map(|words| words.to_owned() + parts.next().unwrap_or_default()).collect())
}

/// The reason in the reader's language. Text of an agent or of Git stays as it is.
pub(crate) fn explain(text: &str, locale: TuiLocale) -> String {
    if let Some(shown) = provider_failure(text, locale) { return shown; }
    // Work without a reader records only the name of the reason.
    if let Some(shown) = locale.known_reply_ending(text) { return shown.to_owned(); }
    REASONS.iter().find_map(|(source, rows)| {
        let values = values_in(source, text)?;
        let mut shown = String::new();
        for (at, words) in locale.pick(*rows).split("{}").enumerate() {
            // A reason can end with another one, such as what is available instead.
            if at > 0 { shown.push_str(&explain(values[at - 1], locale)); }
            shown.push_str(words);
        }
        Some(shown)
    }).unwrap_or_else(|| text.to_owned())
}

/// Earlier workers stored their own translation in the run. Only convert
/// exact catalog messages when the original reason is no longer available.
pub(crate) fn worker_failure(text: &str, locale: TuiLocale) -> String {
    REASONS.iter().find(|(_, rows)| rows.contains(&text))
        .map(|(_, rows)| locale.pick(*rows).to_owned())
        .unwrap_or_else(|| explain(text, locale))
}

/// What stands in the places of `{}` when `text` was written with this pattern.
pub(crate) fn values_in<'a>(pattern: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut words = pattern.split("{}");
    let mut rest = text.strip_prefix(words.next()?)?;
    let mut words = words.peekable();
    if words.peek().is_none() { return rest.is_empty().then(Vec::new); }
    let mut values = Vec::new();
    while let Some(next) = words.next() {
        let end = if words.peek().is_some() { rest.find(next)? } else { rest.len().checked_sub(next.len()).filter(|end| rest.ends_with(next) && rest.is_char_boundary(*end))? };
        values.push(&rest[..end]);
        rest = &rest[end + next.len()..];
    }
    Some(values)
}

/// A failed reply, told to the person who asked.
pub(crate) fn told(error: impl Into<nola_types::CanonicalError>, locale: TuiLocale) -> nola_types::CanonicalError {
    let mut error = error.into();
    error.user_message = explain(&error.user_message, locale);
    error
}

// SPDX-License-Identifier: AGPL-3.0-only
//! CLI messages use the TUI locale order. No Bot profiles or host replies are interpolated.
use crate::tui::i18n::TuiLocale;

pub(in crate::cli) fn print_help(locale: TuiLocale) {
    println!(
        r"  nola worker [install] --pair IP:PORT --model-source host|worker|delegated
  nola worker install [--account <domain\user>] --pair IP:PORT --model-source worker [--share-bot <id>]...
  nola worker [--tasks all|models|commands] [--slots 1..32] [--config <path>]
  nola worker start|stop|status|uninstall
  nola worker preview --stdin | install --stdin"
    );
    println!(
        "  --model-source host       {}",
        locale.pick([
            "Use the host model for this task (default).",
            "使用主机模型执行任务（默认）。",
            "使用主機模型執行任務（預設）。",
            "ホストのモデルを使います（既定）。",
            "호스트 모델을 사용합니다(기본값).",
            "Das Modell des Hosts verwenden (Standard).",
            "Usa el modelo del equipo anfitrión (predeterminado).",
            "Utilise le modèle de l’hôte par défaut.",
            "Использовать модель хоста по умолчанию.", "Usar o modelo do host para esta tarefa (padrão).", "استخدام نموذج الـ Host لهذه المهمة (افتراضي).", "Usa il modello dell'host per questa attività (predefinito).", "इस कार्य के लिए Host मॉडल का उपयोग करें (डिफ़ॉल्ट)।", "Gunakan model host untuk tugas ini (default).",
        ])
    );
    println!("  --model-source worker     {}", locale.pick([
        "Use this computer’s model settings. Override the config file with --config.",
        "使用本机模型设置。用 --config 指定配置文件。",
        "使用本機模型設定。用 --config 指定設定檔。",
        "この端末のモデル設定を使います。設定ファイルは --config で指定できます。",
        "이 기기의 모델 설정을 사용합니다. 설정 파일은 --config로 지정합니다.",
        "Die Modelleinstellungen dieses Geräts verwenden. Die Konfigurationsdatei lässt sich mit --config festlegen.",
        "Usa el modelo de este equipo. Indica el archivo de configuración con --config.",
        "Utilise les réglages de modèle de cet appareil. Indiquez le fichier de configuration avec --config.",
        "Использовать настройки модели на этом компьютере. Файл конфигурации можно указать через --config.", "Usar as configurações de modelo deste computador. Substitua o arquivo de configuração com --config.", "استخدام إعدادات النموذج الخاصة بهذا الكمبيوتر. تجاوز ملف الإعداد باستخدام --config.", "Usa le impostazioni del modello di questo computer. Sovrascrivi il file di configurazione con --config.", "इस कंप्यूटर की मॉडल सेटिंग्स का उपयोग करें। --config के साथ कॉन्फ़िग फ़ाइल को ओवरराइड करें।", "Gunakan pengaturan model komputer ini. Ganti file konfigurasi dengan --config.",
    ]));
    println!(
        r"                            ~/.nola/config.jsonc (macOS/Linux), %USERPROFILE%\.nola\config.jsonc (Windows)"
    );
    println!(
        "  --model-source delegated  {}",
        super::delegated_requirement(locale)
    );
    println!("  {}", locale.pick([
        "Only model tasks call a model. Commands run directly. On Windows, command tasks require --slots 1.",
        "仅模型任务会调用模型。命令由设备直接执行，Windows 命令任务要求 --slots 1。",
        "只有模型任務會呼叫模型。指令由裝置直接執行，Windows 指令任務需要 --slots 1。",
        "モデルを使うのはモデルタスクのみです。コマンドは直接実行され、Windows では --slots 1 が必要です。",
        "모델 작업에서만 모델을 호출합니다. 명령은 직접 실행하며 Windows에서는 --slots 1이 필요합니다.",
        "Nur Modellaufgaben rufen ein Modell auf. Befehle werden direkt ausgeführt und erfordern unter Windows --slots 1.",
        "Solo las tareas de modelo llaman a un modelo. Los comandos se ejecutan directamente y en Windows requieren --slots 1.",
        "Seules les tâches de modèle sollicitent un modèle. Les commandes s’exécutent directement et nécessitent --slots 1 sous Windows.",
        "Модель вызывается только для задач модели. Команды выполняются напрямую, в Windows требуется --slots 1.", "Apenas tarefas de modelo chamam um modelo. Comandos são executados diretamente. No Windows, tarefas de comando exigem --slots 1.", "مهام النماذج فقط تستدعي نموذجًا. الأوامر تعمل مباشرة. على Windows، تتطلب مهام الأوامر --slots 1.", "Solo le attività di modello invocano un modello. I comandi vengono eseguiti direttamente. Su Windows, le attività di comando richiedono --slots 1.", "केवल मॉडल कार्य ही मॉडल को कॉल करते हैं। कमांड सीधे चलते हैं। Windows पर, कमांड कार्यों के लिए --slots 1 आवश्यक है।", "Hanya tugas model yang memanggil model. Perintah berjalan langsung. Di Windows, tugas perintah memerlukan --slots 1.",
    ]));
    println!("  --share-bot <id>          {}", locale.pick([
        "Use a local Bot ID from nola agent bots. Repeat --share-bot for up to 16 Bots. Requires --model-source worker and --tasks models or all.",
        "用 nola agent bots 查看本机 Bot ID。可重复传入 --share-bot，最多 16 个。仅适用于 --model-source worker 和 --tasks models 或 all。",
        "用 nola agent bots 查看本機 Bot ID。可重複使用 --share-bot，最多 16 個。僅適用於 --model-source worker 和 --tasks models 或 all。",
        "nola agent bots でこの端末の Bot ID を確認します。--share-bot は最大 16 個まで指定できます。--model-source worker と --tasks models または all が必要です。",
        "nola agent bots에서 이 기기의 Bot ID를 확인하세요. --share-bot을 반복해 최대 16개를 공유할 수 있습니다. --model-source worker와 --tasks models 또는 all이 필요합니다.",
        "Lokale Bot-IDs mit nola agent bots anzeigen. --share-bot für bis zu 16 Bots wiederholen. Erfordert --model-source worker und --tasks models oder all.",
        "Consulta los ID de Bots locales con nola agent bots. Repite --share-bot para compartir hasta 16 Bots. Requiere --model-source worker y --tasks models o all.",
        "Consultez les ID des Bots locaux avec nola agent bots. Répétez --share-bot pour partager jusqu’à 16 Bots. Nécessite --model-source worker et --tasks models ou all.",
        "Узнайте ID локальных ботов через nola agent bots. Повторите --share-bot для каждого бота, до 16. Нужны --model-source worker и --tasks models или all.", "Use um ID de Bot local de nola agent bots. Repita --share-bot para até 16 Bots. Requer --model-source worker e --tasks models ou all.", "استخدم معرّف Bot محلي من nola agent bots. كرّر --share-bot لما يصل إلى 16 Bot. يتطلب --model-source worker و --tasks models أو all.", "Usa un ID Bot locale da nola agent bots. Ripeti --share-bot per un massimo di 16 Bot. Richiede --model-source worker e --tasks models o all.", "nola agent bots से एक स्थानीय Bot ID का उपयोग करें। अधिकतम 16 Bots के लिए --share-bot को दोहराएं। इसके लिए --model-source worker और --tasks models या all आवश्यक है।", "Gunakan ID Bot lokal dari nola agent bots. Ulangi --share-bot hingga 16 Bot. Memerlukan --model-source worker dan --tasks models atau all.",
    ]));
    println!("  {}", locale.pick([
        "NOLA_DB_PATH selects the local Bot database. The host receives each shared Bot’s ID, name, revision and the first 160 characters of its duties.",
        "NOLA_DB_PATH 指定本机 Bot 数据库。主机会收到所选 Bot 的 ID、名称、修订版本和职责的前 160 个字符。",
        "NOLA_DB_PATH 指定本機 Bot 資料庫。主機會收到所選 Bot 的 ID、名稱、修訂版本和職責的前 160 個字元。",
        "NOLA_DB_PATH でローカルの Bot データベースを指定します。共有する Bot の ID、名前、リビジョン、役割の先頭 160 文字がホストに送られます。",
        "NOLA_DB_PATH로 이 기기의 Bot 데이터베이스를 지정합니다. 호스트는 공유한 Bot의 ID, 이름, 수정 버전, 역할 설명의 첫 160자를 받습니다.",
        "NOLA_DB_PATH legt die lokale Bot-Datenbank fest. Der Host erhält für jeden freigegebenen Bot die ID, den Namen, die Version und die ersten 160 Zeichen der Aufgabenbeschreibung.",
        "NOLA_DB_PATH indica la base de datos local de Bots. El anfitrión recibe el ID, el nombre, la revisión y los primeros 160 caracteres de las funciones de cada Bot compartido.",
        "NOLA_DB_PATH indique la base de données locale des Bots. L’hôte reçoit l’ID, le nom, la révision et les 160 premiers caractères des missions de chaque Bot partagé.",
        "NOLA_DB_PATH задаёт путь к локальной базе ботов. Для каждого выбранного бота хост получит ID, имя, версию и первые 160 символов описания обязанностей.", "NOLA_DB_PATH seleciona o banco de dados local de Bots. O host recebe o ID, nome, revisão e os primeiros 160 caracteres das atribuições de cada Bot compartilhado.", "يحدد NOLA_DB_PATH قاعدة بيانات Bot المحلية. يستلم المضيف معرّف كل Bot مشترك واسمه ومراجعته وأول 160 حرفًا من مهامه.", "NOLA_DB_PATH seleziona il database Bot locale. L'host riceve l'ID, il nome, la revisione e i primi 160 caratteri dei compiti di ciascun Bot condiviso.", "NOLA_DB_PATH स्थानीय Bot डेटाबेस चुनता है। Host को प्रत्येक साझा Bot की ID, नाम, संशोधन और उसके कर्तव्यों के पहले 160 वर्ण प्राप्त होते हैं।", "NOLA_DB_PATH memilih database Bot lokal. Host menerima ID, nama, revisi, dan 160 karakter pertama dari tugas setiap Bot yang dibagikan.",
    ]));
    println!("  {}", locale.pick([
        "Installing a Windows service requires --account <domain\\user> and an interactive password prompt.",
        "安装 Windows 服务时需指定 --account <域\\用户名> 并按提示输入密码。",
        "安裝 Windows 服務時需指定 --account <網域\\使用者名稱> 並依提示輸入密碼。",
        "Windows サービスのインストールには --account <ドメイン\\ユーザー> とパスワードの対話入力が必要です。",
        "Windows 서비스를 설치하려면 --account <도메인\\사용자>를 지정하고 안내에 따라 암호를 입력하세요.",
        "Für Windows-Dienste --account <Domäne\\Benutzer> angeben und das Passwort auf Aufforderung eingeben.",
        "Para instalar un servicio de Windows, indica --account <dominio\\usuario> e introduce la contraseña cuando se solicite.",
        "Pour installer un service Windows, indiquez --account <domaine\\utilisateur> et entrez le mot de passe à l’invite.",
        "Для установки службы Windows укажите --account <домен\\пользователь> и введите пароль по запросу.", "A instalação de um serviço do Windows requer --account <domain\\user> e um prompt interativo de senha.", "يتطلب تثبيت خدمة Windows استخدام --account <domain\\user> ومطالبة كلمة مرور تفاعلية.", "L'installazione di un servizio Windows richiede --account <domain\\user> e un prompt interattivo per la password.", "Windows सेवा इंस्टॉल करने के लिए --account <domain\\user> और इंटरैक्टिव पासवर्ड प्रॉम्प्ट आवश्यक है।", "Menginstal layanan Windows memerlukan --account <domain\\user> dan prompt kata sandi interaktif.",
    ]));
}

static LOCALE_OVERRIDE: std::sync::RwLock<Option<TuiLocale>> = std::sync::RwLock::new(None);

pub(super) fn set_locale_override(explicit: Option<&str>) {
    let parsed = explicit
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("system") && !s.eq_ignore_ascii_case("auto"))
        .map(TuiLocale::from_lang_str);
    if let Ok(mut guard) = LOCALE_OVERRIDE.write() {
        *guard = parsed;
    }
}

pub(super) fn locale() -> TuiLocale {
    if let Ok(guard) = LOCALE_OVERRIDE.read() {
        if let Some(loc) = *guard {
            return loc;
        }
    }
    TuiLocale::detect()
}

pub(super) fn options() -> &'static str {
    locale().pick([
        "Check the worker options with nola worker --help.",
        "请用 nola worker --help 核对节点参数。",
        "請用 nola worker --help 核對節點參數。",
        "nola worker --help でワーカーの設定を確認してください。",
        "nola worker --help로 작업 노드 옵션을 확인하세요.",
        "Prüfe die Worker-Optionen mit nola worker --help.",
        "Revisa las opciones del nodo con nola worker --help.",
        "Vérifiez les options du nœud avec nola worker --help.",
        "Проверьте параметры узла с помощью nola worker --help.", "Verifique as opções do worker com nola worker --help.", "تحقق من خيارات العامل باستخدام nola worker --help.", "Controlla le opzioni del worker con nola worker --help.", "nola worker --help से Worker विकल्प जाँचें।", "Periksa opsi pekerja dengan nola worker --help.",
    ])
}

pub(super) fn pairing() -> &'static str {
    locale().pick([
        "Could not pair. Check the host address and use a new worker code or invitation.",
        "配对失败。请检查主机地址并使用新的协作节点配对码或邀请。",
        "配對失敗。請檢查主機位址並使用新的協作節點配對碼或邀請。",
        "ペアリングできません。ホストのアドレスを確認し、新しいワーカー用コードまたは招待を使ってください。",
        "페어링할 수 없습니다. 호스트 주소를 확인한 후 새 작업 노드 코드나 초대를 사용하세요.",
        "Kopplung fehlgeschlagen. Prüfe die Hostadresse und nutze einen neuen Worker-Code oder eine neue Einladung.",
        "No se pudo vincular. Comprueba la dirección del anfitrión y usa un código o una invitación nuevos para el nodo.",
        "Échec du jumelage. Vérifiez l’adresse de l’hôte et utilisez un nouveau code ou une nouvelle invitation pour le nœud.",
        "Сопряжение не удалось. Проверьте адрес хоста и используйте новый код или приглашение для рабочего узла.", "Não foi possível parear. Verifique o endereço do host e use um novo código de worker ou convite.", "تعذر الاقتران. تحقق من عنوان المضيف واستخدم رمز عامل أو دعوة جديدة.", "Impossibile abbinare. Controlla l'indirizzo dell'host e usa un nuovo codice worker o invito.", "पेयर नहीं हो सका। Host पता जाँचें और नया Worker कोड या आमंत्रण उपयोग करें।", "Tidak dapat menyandingkan. Periksa alamat host dan gunakan kode pekerja atau undangan baru.",
    ])
}

pub(super) fn pin() -> &'static str {
    locale().pick([
        "8-digit Nola pairing code: ",
        "Nola 八位配对码：",
        "Nola 八位配對碼：",
        "Nola の 8 桁のペアリングコード：",
        "Nola 8자리 페어링 코드: ",
        "8-stelliger Nola-Kopplungscode: ",
        "Código de vinculación de Nola de 8 dígitos: ",
        "Code de jumelage Nola à 8 chiffres : ",
        "8-значный код сопряжения Nola: ", "Código de pareamento Nola de 8 dígitos: ", "رمز إقران Nola المكوّن من 8 أرقام: ", "Codice di abbinamento Nola a 8 cifre: ", "8-अंकीय Nola पेयरिंग कोड: ", "Kode pemasangan Nola 8 digit: ",
    ])
}

pub(super) fn request() -> &'static str {
    locale().pick([
        "Worker request failed. Check the connection and the pairing on the host.",
        "协作请求失败。请检查网络和主机上的配对状态。",
        "協作請求失敗。請檢查網路和主機上的配對狀態。",
        "ワーカーのリクエストが失敗しました。接続とホスト側のペアリング状態を確認してください。",
        "작업 노드 요청이 실패했습니다. 연결과 호스트의 페어링 상태를 확인하세요.",
        "Worker-Anfrage fehlgeschlagen. Prüfe die Verbindung und die Kopplung auf dem Host.",
        "Error en la solicitud del nodo. Comprueba la conexión y la vinculación en el anfitrión.",
        "Échec de la requête du nœud. Vérifiez la connexion et le jumelage sur l’hôte.",
        "Запрос узла не выполнен. Проверьте подключение и состояние сопряжения на хосте.", "Falha na solicitação do Worker. Verifique a conexão e o pareamento no host.", "فشل طلب Worker. تحقق من الاتصال والاقتران على Host.", "Richiesta del Worker non riuscita. Controlla la connessione e l'abbinamento sull'host.", "Worker अनुरोध विफल रहा। Host पर कनेक्शन और पेयरिंग की जाँच करें।", "Permintaan Worker gagal. Periksa koneksi dan penyandingan di Host.",
    ])
}

#[cfg(target_os = "linux")]
pub(super) fn no_sandbox() -> &'static str {
    locale().pick([
        "The bubblewrap sandbox (bwrap) does not work on this computer, so it cannot run commands. Install bubblewrap and start the worker again. Model tasks still work.",
        "此电脑上的 bubblewrap 沙箱（bwrap）不可用，因此无法执行命令。请安装 bubblewrap 后重新启动。模型任务不受影响。",
        "此電腦上的 bubblewrap 沙箱（bwrap）無法使用，因此無法執行命令。請安裝 bubblewrap 後重新啟動。模型任務不受影響。",
        "このコンピューターでは bubblewrap サンドボックス (bwrap) が使えないため、コマンドを実行できません。bubblewrap をインストールしてからワーカーを再起動してください。モデルのタスクは実行できます。",
        "이 컴퓨터에서 bubblewrap 샌드박스(bwrap)를 사용할 수 없어 명령을 실행할 수 없습니다. bubblewrap을 설치한 뒤 작업 노드를 다시 시작하세요. 모델 작업은 계속 사용할 수 있습니다.",
        "Die Sandbox bubblewrap (bwrap) funktioniert auf diesem Computer nicht, daher kann er keine Befehle ausführen. Installiere bubblewrap und starte den Worker neu. Modellaufgaben funktionieren weiterhin.",
        "El entorno aislado bubblewrap (bwrap) no funciona en este equipo, así que no puede ejecutar comandos. Instala bubblewrap y reinicia el nodo. Las tareas de modelo siguen funcionando.",
        "Le bac à sable bubblewrap (bwrap) ne fonctionne pas sur cet ordinateur, qui ne peut donc pas exécuter de commandes. Installez bubblewrap et relancez le nœud. Les tâches de modèle fonctionnent toujours.",
        "Песочница bubblewrap (bwrap) не работает на этом компьютере, поэтому выполнять команды нельзя. Установите bubblewrap и перезапустите узел. Задачи для моделей по-прежнему работают.", "O sandbox bubblewrap (bwrap) não funciona neste computador, portanto não pode executar comandos. Instale o bubblewrap e inicie o worker novamente. As tarefas de modelo continuam funcionando.", "لا يعمل صندوق رمل bubblewrap (bwrap) على هذا الجهاز، لذا لا يمكنه تشغيل الأوامر. ثبّت bubblewrap وشغّل العامل مرة أخرى. لا تزال مهام النموذج تعمل.", "La sandbox bubblewrap (bwrap) non funziona su questo computer, quindi non può eseguire comandi. Installa bubblewrap e riavvia il worker. Le attività del modello continuano a funzionare.", "इस कंप्यूटर पर bubblewrap सैंडबॉक्स (bwrap) काम नहीं करता है, इसलिए यह कमांड नहीं चला सकता। bubblewrap इंस्टॉल करें और Worker फिर से शुरू करें। मॉडल कार्य अभी भी काम करते हैं।", "Sandbox bubblewrap (bwrap) tidak berfungsi di komputer ini sehingga tidak dapat menjalankan perintah. Instal bubblewrap lalu mulai ulang worker. Tugas model tetap berfungsi.",
    ])
}

pub(super) fn lease_lost() -> &'static str {
    locale().pick([
        "The host gave this task to another worker, or stayed out of reach for too long. The result was dropped.",
        "主机已将此任务交给其他协作设备，或长时间无法连接。本次结果已丢弃。",
        "主機已將此任務交給其他協作裝置，或長時間無法連線。本次結果已捨棄。",
        "ホストがこのタスクを別のワーカーに渡したか、長時間接続できませんでした。結果は破棄されました。",
        "호스트가 이 작업을 다른 작업 노드에 넘겼거나 오랫동안 연결되지 않았습니다. 결과를 버렸습니다.",
        "Der Host hat diese Aufgabe einem anderen Worker gegeben oder war zu lange nicht erreichbar. Das Ergebnis wurde verworfen.",
        "El anfitrión asignó esta tarea a otro nodo o estuvo demasiado tiempo sin conexión. El resultado se descartó.",
        "L’hôte a confié cette tâche à un autre nœud ou est resté injoignable trop longtemps. Le résultat a été abandonné.",
        "Хост передал задачу другому узлу или слишком долго был недоступен. Результат отброшен.", "O host passou esta tarefa para outro worker ou ficou inacessível por muito tempo. O resultado foi descartado.", "أسند المضيف هذه المهمة إلى عامل آخر، أو بقي بعيدًا عن الاتصال لفترة طويلة. تم إسقاط النتيجة.", "L'host ha assegnato questa attività a un altro worker oppure non è stato raggiungibile troppo a lungo. Il risultato è stato scartato.", "Host ने यह कार्य दूसरे Worker को दे दिया, या बहुत लंबे समय तक पहुँच से बाहर रहा। परिणाम हटा दिया गया।", "Host memberikan tugas ini ke worker lain, atau tidak terjangkau terlalu lama. Hasilnya dibuang.",
    ])
}

pub(super) fn blob_source() -> &'static str {
    locale().pick([
        "The transfer source doesn’t match the paired relays. Check relay settings on the host.",
        "传输来源与已配对的中继不符。请检查主机的中继设置。",
        "傳輸來源與已配對的中繼不符。請檢查主機的中繼設定。",
        "転送元がペアリング済みの中継先と一致しません。ホストの中継設定を確認してください。",
        "전송 출처가 페어링된 릴레이와 일치하지 않습니다. 호스트의 릴레이 설정을 확인하세요.",
        "Die Übertragungsquelle entspricht keinem gekoppelten Relay. Prüfe die Relay-Einstellungen auf dem Host.",
        "El origen de la transferencia no coincide con los relés vinculados. Revisa los ajustes de retransmisión del anfitrión.",
        "La source du transfert ne correspond à aucun relais jumelé. Vérifiez les réglages de relais de l’hôte.",
        "Источник передачи не совпадает с подключёнными ретрансляторами. Проверьте настройки ретрансляции на хосте.", "A origem da transferência não corresponde aos relays pareados. Verifique as configurações de relay no host.", "لا يتطابق مصدر النقل مع المرحّلات المقترنة. تحقّق من إعدادات المرحّل على الـ Host.", "L'origine del trasferimento non corrisponde ai relay associati. Controlla le impostazioni dei relay sull'host.", "ट्रांसफ़र स्रोत पेयर किए गए रिले से मेल नहीं खाता। Host पर रिले सेटिंग्स जांचें।", "Sumber transfer tidak cocok dengan relay yang dipasangkan. Periksa pengaturan relay di host.",
    ])
}

pub(super) fn sharing_mode() -> &'static str {
    locale().pick([
        "--share-bot requires --model-source worker and --tasks models or all.",
        "--share-bot 需要 --model-source worker，并将 --tasks 设为 models 或 all。",
        "--share-bot 需要 --model-source worker，並將 --tasks 設為 models 或 all。",
        "--share-bot には --model-source worker と --tasks models または all が必要です。",
        "--share-bot에는 --model-source worker와 --tasks models 또는 all이 필요합니다.",
        "--share-bot erfordert --model-source worker und --tasks models oder all.",
        "--share-bot requiere --model-source worker y --tasks models o all.",
        "--share-bot nécessite --model-source worker et --tasks models ou all.",
        "Для --share-bot нужны --model-source worker и --tasks models или all.", "--share-bot requer --model-source worker e --tasks models ou all.", "يتطلب --share-bot الخيار --model-source worker والخيار --tasks بقيمة models أو all.", "--share-bot richiede --model-source worker e --tasks models o all.", "--share-bot के लिए --model-source worker और --tasks models या all आवश्यक है।", "--share-bot memerlukan --model-source worker dan --tasks models atau all.",
    ])
}

pub(super) fn selection() -> &'static str {
    locale().pick([
        "Check NOLA_DB_PATH and pass 1–16 distinct local Bot IDs with --share-bot. List IDs with nola agent bots.",
        "请检查 NOLA_DB_PATH，用 --share-bot 指定 1 至 16 个不同的本机 Bot ID。运行 nola agent bots 查看 ID。",
        "請檢查 NOLA_DB_PATH，並用 --share-bot 指定 1 至 16 個不同的本機 Bot ID。執行 nola agent bots 查看 ID。",
        "NOLA_DB_PATH を確認し、--share-bot で異なるローカル Bot ID を 1〜16 個指定してください。ID は nola agent bots で確認できます。",
        "NOLA_DB_PATH를 확인하고 --share-bot으로 서로 다른 로컬 Bot ID를 1~16개 지정하세요. nola agent bots에서 ID를 확인할 수 있습니다.",
        "Prüfe NOLA_DB_PATH und gib mit --share-bot 1–16 verschiedene lokale Bot-IDs an. IDs mit nola agent bots anzeigen.",
        "Comprueba NOLA_DB_PATH e indica de 1 a 16 ID de Bots locales distintos con --share-bot. Consulta los ID con nola agent bots.",
        "Vérifiez NOLA_DB_PATH et spécifiez de 1 à 16 ID de Bots locaux distincts avec --share-bot. Affichez les ID avec nola agent bots.",
        "Проверьте NOLA_DB_PATH и укажите через --share-bot от 1 до 16 разных ID локальных ботов. Список ID доступен через nola agent bots.", "Verifique NOLA_DB_PATH e passe de 1 a 16 IDs de Bot locais distintos com --share-bot. Liste os IDs com nola agent bots.", "تحقق من NOLA_DB_PATH ومرّر 1–16 معرّف روبوت محلي مميز عبر --share-bot. اعرض المعرّفات باستخدام nola agent bots.", "Controlla NOLA_DB_PATH e passa da 1 a 16 ID Bot locali distinti con --share-bot. Elenca gli ID con nola agent bots.", "NOLA_DB_PATH जाँचें और --share-bot के साथ 1–16 अलग-अलग लोकल Bot ID पास करें। ID देखने के लिए nola agent bots चलाएँ।", "Periksa NOLA_DB_PATH dan berikan 1–16 ID Bot lokal yang berbeda dengan --share-bot. Tampilkan daftar ID dengan nola agent bots.",
    ])
}

pub(super) fn store() -> &'static str {
    locale().pick([
        "Cannot read the local Bot database. Check NOLA_DB_PATH and file access.",
        "无法读取本机 Bot 数据库。请检查 NOLA_DB_PATH 和文件权限。",
        "無法讀取本機 Bot 資料庫。請檢查 NOLA_DB_PATH 和檔案權限。",
        "ローカルの Bot データベースを読み取れません。NOLA_DB_PATH とファイル権限を確認してください。",
        "로컬 Bot 데이터베이스를 읽을 수 없습니다. NOLA_DB_PATH와 파일 권한을 확인하세요.",
        "Die lokale Bot-Datenbank ist nicht lesbar. Prüfe NOLA_DB_PATH und die Dateirechte.",
        "No se puede leer la base de datos local de Bots. Comprueba NOLA_DB_PATH y los permisos del archivo.",
        "Impossible de lire la base de données locale des Bots. Vérifiez NOLA_DB_PATH et les droits d’accès.",
        "Не удалось прочитать локальную базу ботов. Проверьте NOLA_DB_PATH и права доступа к файлу.", "Não foi possível ler o banco de dados local de Bots. Verifique NOLA_DB_PATH e o acesso ao arquivo.", "تعذرت قراءة قاعدة بيانات الروبوتات المحلية. تحقق من NOLA_DB_PATH وإمكانية الوصول إلى الملف.", "Impossibile leggere il database Bot locale. Controlla NOLA_DB_PATH e l'accesso ai file.", "लोकल Bot डेटाबेस पढ़ा नहीं जा सका। NOLA_DB_PATH और फ़ाइल एक्सेस जाँचें।", "Tidak dapat membaca basis data Bot lokal. Periksa NOLA_DB_PATH dan akses file.",
    ])
}

pub(super) fn unavailable() -> &'static str {
    locale().pick([
        "Choose an enabled local Bot that uses Nola. Check its ID with nola agent bots.",
        "请选择已启用且使用 Nola 执行的本机 Bot。运行 nola agent bots 核对 ID。",
        "請選擇已啟用且使用 Nola 執行的本機 Bot。執行 nola agent bots 核對 ID。",
        "Nola で動作する有効なローカル Bot を選び、nola agent bots で ID を確認してください。",
        "Nola를 사용하는 활성 로컬 Bot을 선택하세요. nola agent bots에서 ID를 확인하세요.",
        "Wähle einen aktivierten lokalen Bot mit Nola als Backend. Prüfe die ID mit nola agent bots.",
        "Elige un Bot local activo que use Nola. Comprueba su ID con nola agent bots.",
        "Choisissez un Bot local actif qui utilise Nola. Vérifiez son ID avec nola agent bots.",
        "Выберите активного локального бота, работающего через Nola. Проверьте ID через nola agent bots.", "Escolha um Bot local habilitado que usa a Nola. Verifique o ID dele com nola agent bots.", "اختر روبوتاً محلياً مفعّلاً يستخدم Nola. تحقق من معرّفه عبر nola agent bots.", "Scegli un Bot locale abilitato che usa Nola. Controlla il suo ID con nola agent bots.", "Nola का उपयोग करने वाला एक सक्षम लोकल Bot चुनें। nola agent bots से उसकी ID जाँचें।", "Pilih Bot lokal aktif yang menggunakan Nola. Periksa ID-nya dengan nola agent bots.",
    ])
}

pub(super) fn too_large() -> &'static str {
    locale().pick([
        "Shared Bot profiles exceed 12 KiB. Share fewer Bots or shorten their duties.",
        "共享的 Bot 资料超过 12 KiB。请减少共享数量或精简职责。",
        "共用的 Bot 資料超過 12 KiB。請減少共用數量或精簡職責。",
        "共有する Bot の情報が 12 KiB を超えています。数を減らすか役割の説明を短くしてください。",
        "공유할 Bot 정보가 12 KiB를 초과합니다. Bot 수를 줄이거나 역할 설명을 줄이세요.",
        "Die Bot-Profile überschreiten 12 KiB. Gib weniger Bots frei oder kürze die Aufgabenbeschreibungen.",
        "Los perfiles superan los 12 KiB. Comparte menos Bots o acorta sus funciones.",
        "Les profils dépassent 12 Kio. Partagez moins de Bots ou abrégez leurs missions.",
        "Размер профилей превышает 12 КиБ. Выберите меньше ботов или сократите описание их задач.", "Os perfis de Bot compartilhados excedem 12 KiB. Compartilhe menos Bots ou encurte suas funções.", "تتجاوز ملفات تعريف Bot المشتركة 12 KiB. شارك عددًا أقل من Bots أو اختصر مهامها.", "I profil Bot condivisi superano 12 KiB. Condividi meno Bot o riduci i loro compiti.", "साझा किए गए Bot प्रोफ़ाइल 12 KiB से अधिक हैं। कम Bot साझा करें या उनके कार्य छोटे करें।", "Profil Bot yang dibagikan melebihi 12 KiB. Bagikan lebih sedikit Bot atau persingkat tugasnya.",
    ])
}

pub(super) fn unsupported() -> &'static str {
    locale().pick([
        "The host does not support --share-bot. Update the host and try again.",
        "主机不支持 --share-bot。请升级主机后重试。",
        "主機不支援 --share-bot。請升級主機後重試。",
        "ホストが --share-bot に対応していません。ホストを更新してください。",
        "호스트에서 --share-bot을 지원하지 않습니다. 호스트를 업데이트하세요.",
        "Der Host unterstützt --share-bot nicht. Aktualisiere den Host.",
        "El anfitrión no admite --share-bot. Actualízalo e inténtalo de nuevo.",
        "L’hôte ne prend pas en charge --share-bot. Mettez-le à jour et réessayez.",
        "Хост не поддерживает --share-bot. Обновите хост и повторите попытку.", "O host não suporta --share-bot. Atualize o host e tente novamente.", "لا يدعم المضيف --share-bot. حدّث المضيف وحاول مرة أخرى.", "L'host non supporta --share-bot. Aggiorna l'host e riprova.", "Host --share-bot का समर्थन नहीं करता है। Host अपडेट करें और फिर से प्रयास करें।", "Host tidak mendukung --share-bot. Perbarui host dan coba lagi.",
    ])
}

pub(super) fn sharing() -> &'static str {
    locale().pick([
        "Connected. The host can now assign tasks to the selected local Bots.",
        "已连接，主机可以向所选本机 Bot 派发任务。",
        "已連線，主機可以向所選本機 Bot 派發任務。",
        "接続しました。ホストから選択したローカル Bot にタスクを割り当てられます。",
        "연결했습니다. 호스트에서 선택한 로컬 Bot에 작업을 할당할 수 있습니다.",
        "Verbunden. Der Host kann den ausgewählten lokalen Bots Aufgaben zuweisen.",
        "Conexión establecida. El anfitrión puede asignar tareas a los Bots locales seleccionados.",
        "Connexion établie. L’hôte peut confier des tâches aux Bots locaux sélectionnés.",
        "Подключено. Хост может назначать задачи выбранным локальным ботам.", "Conectado. O host agora pode atribuir tarefas aos Bots locais selecionados.", "تم الاتصال. يمكن للمضيف الآن إسناد المهام إلى الروبوتات المحلية المحددة.", "Connesso. L'host può ora assegnare attività ai Bot locali selezionati.", "कनेक्ट हो गया। Host अब चुने गए लोकल Bots को कार्य सौंप सकता है।", "Terhubung. Host sekarang dapat menugaskan pekerjaan ke Bot lokal yang dipilih.",
    ])
}

pub(super) fn changed() -> &'static str {
    locale().pick([
        "Sharing paused for changed or unavailable Bots. Review them and select the Bots to share again.",
        "已暂停共享发生变更或不可用的 Bot。请核对后重新选择要共享的 Bot。",
        "已暫停共用發生變更或無法使用的 Bot。請核對後重新選取要共用的 Bot。",
        "変更された Bot や利用できない Bot の共有を一時停止しました。内容を確認し、共有する Bot を選び直してください。",
        "변경되었거나 사용할 수 없는 Bot의 공유를 일시 중지했습니다. 확인한 뒤 공유할 Bot을 다시 선택하세요.",
        "Die Freigabe geänderter oder nicht verfügbarer Bots wurde pausiert. Prüfe die Bots und wähle erneut aus, welche du freigeben möchtest.",
        "Se ha pausado el uso compartido de los Bots modificados o no disponibles. Revísalos y vuelve a elegir los que quieras compartir.",
        "Le partage des Bots modifiés ou indisponibles est suspendu. Vérifiez-les et sélectionnez à nouveau les Bots à partager.",
        "Доступ к изменённым или недоступным ботам приостановлен. Проверьте их и заново выберите ботов для общего доступа.", "Compartilhamento pausado para Bots alterados ou indisponíveis. Revise-os e selecione os Bots para compartilhar novamente.", "تم إيقاف المشاركة مؤقتًا للـ Bots المتغيرة أو غير المتوفرة. راجعها واختر Bots للمشاركة مرة أخرى.", "Condivisione in pausa per i Bot modificati o non disponibili. Rivedili e seleziona di nuovo i Bot da condividere.", "बदले गए या अनुपलब्ध Bots के लिए साझा करना रोका गया है। उनकी समीक्षा करें और दोबारा साझा करने के लिए Bots चुनें।", "Berbagi dijeda untuk Bot yang berubah atau tidak tersedia. Tinjau lalu pilih kembali Bot untuk dibagikan.",
    ])
}

pub(super) fn unshared() -> &'static str {
    locale().pick([
        "The requested Bot changed or is no longer shared. Refresh the device list.",
        "所选 Bot 已变更或不再共享。请刷新设备列表。",
        "所選 Bot 已變更或不再共用。請重新整理裝置清單。",
        "選んだ Bot は変更されたか共有が停止されました。端末一覧を更新してください。",
        "선택한 Bot이 변경되었거나 공유가 중지되었습니다. 기기 목록을 새로 고치세요.",
        "Der gewählte Bot wurde geändert oder ist nicht mehr freigegeben. Aktualisiere die Geräteliste.",
        "El Bot elegido cambió o dejó de compartirse. Actualiza la lista de dispositivos.",
        "Le Bot sélectionné a changé ou n’est plus partagé. Actualisez les appareils.",
        "Выбранный бот изменился или больше недоступен. Обновите список устройств.", "O Bot solicitado foi alterado ou não está mais compartilhado. Atualize a lista de dispositivos.", "تغيّر الـ Bot المطلوب أو لم يعد مشتركًا. حدّث قائمة الأجهزة.", "Il Bot richiesto è cambiato o non è più condiviso. Aggiorna l'elenco dei dispositivi.", "अनुरोधित Bot बदल गया है या अब साझा नहीं है। डिवाइस सूची रिफ्रेश करें।", "Bot yang diminta berubah atau tidak lagi dibagikan. Muat ulang daftar perangkat.",
    ])
}

pub(super) fn invalid_job() -> &'static str {
    locale().pick([
        "Invalid worker assignment. Refresh the device list and try again.",
        "任务委派信息无效。请刷新设备列表后重试。",
        "任務委派資訊無效。請重新整理裝置清單後重試。",
        "タスクの割り当てが無効です。端末一覧を更新して再試行してください。",
        "작업 할당 정보가 잘못되었습니다. 기기 목록을 새로 고치고 다시 시도하세요.",
        "Ungültige Aufgabenzuweisung. Aktualisiere die Geräteliste und versuche es erneut.",
        "Asignación no válida. Actualiza la lista de dispositivos y vuelve a intentarlo.",
        "Attribution non valide. Actualisez les appareils et réessayez.",
        "Неверное назначение задачи. Обновите список устройств и повторите попытку.", "Atribuição de worker inválida. Atualize a lista de dispositivos e tente novamente.", "تعيين العامل غير صالح. حدّث قائمة الأجهزة وحاول مرة أخرى.", "Assegnazione worker non valida. Aggiorna l'elenco dei dispositivi e riprova.", "अमान्य Worker असाइनमेंट। डिवाइस सूची रीफ़्रेश करें और पुनः प्रयास करें।", "Penugasan worker tidak valid. Muat ulang daftar perangkat dan coba lagi.",
    ])
}

pub(super) fn task_dir() -> &'static str {
    locale().pick([
        "Cannot create the task folder. Check --work-dir and its permissions.",
        "无法创建任务目录。请检查 --work-dir 和目录权限。",
        "無法建立任務目錄。請檢查 --work-dir 和目錄權限。",
        "タスクフォルダを作成できません。--work-dir と書き込み権限を確認してください。",
        "작업 폴더를 만들 수 없습니다. --work-dir와 폴더 권한을 확인하세요.",
        "Aufgabenordner konnte nicht erstellt werden. Prüfe --work-dir und die Zugriffsrechte.",
        "No se pudo crear la carpeta de la tarea. Comprueba --work-dir y sus permisos.",
        "Impossible de créer le dossier de tâche. Vérifiez --work-dir et ses autorisations.",
        "Не удалось создать папку задачи. Проверьте --work-dir и права доступа.", "Não foi possível criar a pasta da tarefa. Verifique --work-dir e suas permissões.", "تعذر إنشاء مجلد المهمة. تحقق من --work-dir وأذوناته.", "Impossibile creare la cartella dell'attività. Controlla --work-dir e i relativi permessi.", "टास्क फ़ोल्डर नहीं बन सका। --work-dir और उसकी अनुमतियाँ जाँचें।", "Tidak dapat membuat folder tugas. Periksa --work-dir dan izinnya.",
    ])
}

pub(super) fn config() -> &'static str {
    locale().pick([
        "The device model is unavailable. Check --config, the selected model and its credentials.",
        "设备模型不可用。请检查 --config、所选模型和凭据。",
        "裝置模型無法使用。請檢查 --config、所選模型和憑證。",
        "端末のモデルを使用できません。--config、モデル、認証情報を確認してください。",
        "기기 모델을 사용할 수 없습니다. --config와 모델 및 인증 정보를 확인하세요.",
        "Gerätemodell nicht verfügbar. Prüfe --config, das ausgewählte Modell und die Zugangsdaten.",
        "El modelo del dispositivo no está disponible. Revisa --config, el modelo y sus credenciales.",
        "Modèle indisponible sur l’appareil. Vérifiez --config, le modèle et ses identifiants.",
        "Модель устройства недоступна. Проверьте --config, выбранную модель и учётные данные.", "O modelo do dispositivo está indisponível. Verifique --config, o modelo selecionado e suas credenciais.", "نموذج الجهاز غير متوفر. تحقق من --config والنموذج المحدد وبيانات اعتماده.", "Il modello del dispositivo non è disponibile. Controlla --config, il modello selezionato e le relative credenziali.", "डिवाइस मॉडल अनुपलब्ध है। --config, चयनित मॉडल और उसके क्रेडेंशियल जाँचें।", "Model perangkat tidak tersedia. Periksa --config, model yang dipilih, dan kredensialnya.",
    ])
}

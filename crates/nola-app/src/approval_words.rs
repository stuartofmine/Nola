// SPDX-License-Identifier: AGPL-3.0-only
//! What a person reads before they allow a tool. The heading asks, and one more line
//! follows only when the reason says something the heading does not. Every client shows both as they are.

use serde_json::{json, Value};

use crate::json_args::JsonValueExt;
use crate::reasons::values_in;
use crate::tui::i18n::TuiLocale;

/// Reasons that only say that this tool asks first, which the heading already does.
const PLAIN: &[&str] = &[
    "cautious profile requires approval for {}", "approval required for {}", "permission required for {}",
    "workspace_auto profile requires approval for delete_file",
];

/// Reasons of the policy, in lower case, and what they tell the person. The first that fits counts.
const FACTS: &[(&str, [&str; 14])] = &[
    ("cautious profile requires approval to overwrite existing file via {}", ["This overwrites an existing file.", "这会覆盖已有的文件。", "這會覆寫已有的檔案。", "既存のファイルが上書きされます。",
        "기존 파일을 덮어씁니다.", "Eine vorhandene Datei wird überschrieben.", "Se sobrescribirá un archivo existente.", "Un fichier existant sera écrasé.", "Существующий файл будет перезаписан.", "Isso sobrescreve um arquivo existente.", "سيؤدي هذا إلى استبدال ملف موجود.", "Questa azione sovrascrive un file esistente.", "यह एक मौजूदा फ़ाइल को ओवरराइट करता है।", "Ini akan menimpa file yang sudah ada."]),
    ("workspace_auto profile requires approval for desktop control via {}", ["This controls the mouse and the keyboard.", "这会操作鼠标和键盘。", "這會操作滑鼠和鍵盤。", "マウスとキーボードを操作します。",
        "마우스와 키보드를 조작합니다.", "Maus und Tastatur werden gesteuert.", "Se controlarán el ratón y el teclado.", "La souris et le clavier seront pilotés.", "Будут использоваться мышь и клавиатура.", "Isso controla o mouse e o teclado.", "يتحكم هذا في الفأرة ولوحة المفاتيح.", "Questa azione controlla il mouse e la tastiera.", "यह माउस और कीबोर्ड को नियंत्रित करता है।", "Ini mengendalikan mouse dan keyboard."]),
    ("workspace_auto profile requires approval for browser upload_file", ["This uploads a file in the browser.", "这会在浏览器中上传文件。", "這會在瀏覽器中上傳檔案。", "ブラウザでファイルをアップロードします。",
        "브라우저에서 파일을 업로드합니다.", "Im Browser wird eine Datei hochgeladen.", "Se subirá un archivo en el navegador.", "Un fichier sera envoyé dans le navigateur.", "Файл будет загружен через браузер.", "Isso envia um arquivo no navegador.", "يرفع هذا ملفًا في المتصفح.", "Questa azione carica un file nel browser.", "यह ब्राउज़र में एक फ़ाइल अपलोड करता है।", "Ini mengunggah file di browser."]),
    ("workspace_auto profile requires approval for destructive git action '{}'", ["The Git action “{}” is hard to undo.", "Git 操作「{}」难以撤销。", "Git 操作「{}」難以復原。", "Git の操作「{}」は簡単には元に戻せません。",
        "Git 작업 ‘{}’은(는) 되돌리기 어렵습니다.", "Die Git-Aktion „{}“ lässt sich kaum rückgängig machen.", "La acción de Git «{}» es difícil de deshacer.", "L’action Git « {} » est difficile à annuler.", "Действие Git «{}» трудно отменить.", "A ação do Git “{}” é difícil de desfazer.", "يصعب التراجع عن إجراء Git “{}”.", "L'azione Git “{}” è difficile da annullare.", "Git कार्रवाई “{}” को पूर्ववत करना कठिन है।", "Tindakan Git “{}” sulit dibatalkan."]),
    ("workspace_auto profile requires approval for mutating mcp tool {}", ["This tool of an MCP server can change things.", "这个 MCP 工具可以修改内容。", "這個 MCP 工具可以修改內容。", "この MCP ツールは内容を変更できます。",
        "이 MCP 도구는 내용을 변경할 수 있습니다.", "Dieses MCP-Werkzeug kann etwas verändern.", "Esta herramienta MCP puede hacer cambios.", "Cet outil MCP peut effectuer des modifications.", "Этот инструмент MCP может вносить изменения.", "Esta ferramenta de um servidor MCP pode fazer alterações.", "يمكن لأداة خادم MCP هذه إجراء تغييرات.", "Questo strumento di un server MCP può apportare modifiche.", "MCP सर्वर का यह टूल बदलाव कर सकता है।", "Alat dari server MCP ini dapat mengubah data."]),
    ("workspace_auto profile requires approval for network tool {}", ["This uses the network.", "这会访问网络。", "這會存取網路。", "ネットワークにアクセスします。",
        "네트워크에 접속합니다.", "Dafür wird das Netzwerk verwendet.", "Se accederá a la red.", "Le réseau sera utilisé.", "Потребуется доступ к сети.", "Isso usa a rede.", "يستخدم هذا الشبكة.", "Questa azione utilizza la rete.", "यह नेटवर्क का उपयोग करता है।", "Ini menggunakan jaringan."]),
    ("workspace_auto profile requires approval for {} outside workspace", ["This reaches outside the current workspace.", "这超出了当前工作区的范围。", "這超出了目前工作區的範圍。", "現在のワークスペースの外に及びます。",
        "현재 작업 공간 밖의 작업입니다.", "Dies reicht über den aktuellen Arbeitsbereich hinaus.", "Esto sale del espacio de trabajo actual.", "Cela sort de l’espace de travail actuel.", "Действие выходит за пределы текущей рабочей области.", "Isso acessa algo fora do workspace atual.", "يمتد هذا إلى خارج مساحة العمل الحالية.", "Questa azione accede all'esterno del workspace corrente.", "यह वर्तमान वर्कस्पेस के बाहर तक पहुँचता है।", "Ini mengakses area di luar workspace saat ini."]),
    ("reading another conversation requires confirmation", ["This reads another conversation.", "这会读取另一个会话。", "這會讀取另一個對話。", "別の会話を読み取ります。",
        "다른 대화를 읽습니다.", "Eine andere Unterhaltung wird gelesen.", "Se leerá otra conversación.", "Une autre conversation sera lue.", "Будет прочитана другая беседа.", "Isso lê outra conversa.", "يقرأ هذا محادثة أخرى.", "Questa azione legge un'altra conversazione.", "यह किसी दूसरी बातचीत को पढ़ता है।", "Ini membaca percakapan lain."]),
    ("command requested execution outside workspace sandbox", ["The command asks to run outside the workspace sandbox.", "命令要求在工作区沙箱之外运行。", "命令要求在工作區沙箱之外執行。", "コマンドはワークスペースのサンドボックス外での実行を求めています。",
        "명령이 작업 공간 샌드박스 밖에서 실행되기를 요청합니다.", "Der Befehl soll außerhalb der Sandbox des Arbeitsbereichs laufen.", "El comando pide ejecutarse fuera del entorno aislado.", "La commande demande à s’exécuter hors du bac à sable.", "Команда просит запуск вне песочницы рабочей области.", "O comando solicita execução fora do sandbox do workspace.", "يطلب الأمر التشغيل خارج صندوق رمل مساحة العمل.", "Il comando richiede l'esecuzione al di fuori della sandbox dell'area di lavoro.", "कमांड वर्कस्पेस सैंडबॉक्स के बाहर चलने का अनुरोध कर रहा है।", "Perintah meminta dijalankan di luar sandbox ruang kerja."]),
    ("command failed inside workspace sandbox ({}). run outside sandbox?", ["The command failed in the workspace sandbox ({}). Now it would run outside it.", "命令在工作区沙箱内失败（{}），这次将在沙箱之外运行。", "命令在工作區沙箱內失敗（{}），這次將在沙箱之外執行。", "コマンドはサンドボックス内で失敗しました（{}）。今度はサンドボックス外で実行します。",
        "샌드박스 안에서 명령이 실패했습니다({}). 이번에는 샌드박스 밖에서 실행합니다.", "Der Befehl ist in der Sandbox gescheitert ({}). Nun würde er außerhalb laufen.", "El comando falló en el entorno aislado ({}). Ahora se ejecutaría fuera de él.", "La commande a échoué dans le bac à sable ({}). Elle s’exécuterait maintenant en dehors.", "Команда не выполнилась в песочнице ({}). Теперь она запустится вне её.", "O comando falhou no sandbox do workspace ({}). Agora ele seria executado fora dele.", "فشل الأمر داخل صندوق رمل مساحة العمل ({}). سيعمل الآن خارجه.", "Il comando non è riuscito nella sandbox dell'area di lavoro ({}). Ora verrà eseguito al di fuori.", "कमांड वर्कस्पेस सैंडबॉक्स ({}) में विफल रहा। अब यह इसके बाहर चलेगा।", "Perintah gagal di dalam sandbox ruang kerja ({}). Sekarang akan dijalankan di luarnya."]),
    ("sensitive file read requires confirmation: {}", SENSITIVE),
    ("sensitive file access requires confirmation: {}", SENSITIVE),
    ("outbound external send via '{}' requires confirmation", ["This sends something to the outside.", "这会把内容发送到外部。", "這會把內容傳送到外部。", "内容が外部に送信されます。",
        "내용을 외부로 보냅니다.", "Es wird etwas nach außen gesendet.", "Se enviará algo al exterior.", "Du contenu sera envoyé à l’extérieur.", "Данные будут отправлены наружу.", "Isso envia algo para fora.", "يرسل هذا شيئًا إلى الخارج.", "Questa azione invia qualcosa all'esterno.", "यह कुछ बाहर भेजता है।", "Ini mengirimkan sesuatu ke luar."]),
    ("dangerous shell command (forced_rm) requires approval", ["This command deletes files for good.", "这条命令会永久删除文件。", "這條命令會永久刪除檔案。", "このコマンドはファイルを完全に削除します。",
        "이 명령은 파일을 영구적으로 삭제합니다.", "Dieser Befehl löscht Dateien endgültig.", "Este comando elimina archivos de forma permanente.", "Cette commande supprime définitivement des fichiers.", "Эта команда безвозвратно удаляет файлы.", "Este comando exclui arquivos permanentemente.", "يحذف هذا الأمر الملفات نهائيًا.", "Questo comando elimina i file in modo definitivo.", "यह कमांड फ़ाइलों को स्थायी रूप से हटाता है।", "Perintah ini menghapus file secara permanen."]),
    ("dangerous shell command (git_force_push) requires approval", ["This overwrites commits on the remote.", "这会覆盖远端仓库里的提交。", "這會覆寫遠端儲存庫裡的提交。", "リモートのコミットが上書きされます。",
        "원격 저장소의 커밋을 덮어씁니다.", "Dies überschreibt Commits auf dem Remote.", "Esto sobrescribe commits en el repositorio remoto.", "Cela écrase des commits sur le dépôt distant.", "Это перезапишет коммиты в удалённом репозитории.", "Isso sobrescreve commits no repositório remoto.", "يستبدل هذا الإيداعات في المستودع البعيد.", "Questa azione sovrascrive i commit nel repository remoto.", "यह रिमोट रिपॉज़िटरी के कमिट को ओवरराइट करता है।", "Ini menimpa commit di repositori jarak jauh."]),
    ("dangerous shell command (wrapper_depth_exceeded) requires approval", ["The command is nested too deeply to be checked.", "命令嵌套过深，无法检查。", "命令巢狀過深，無法檢查。", "コマンドの入れ子が深すぎて確認できません。",
        "명령이 너무 깊게 중첩되어 확인할 수 없습니다.", "Der Befehl ist zu tief verschachtelt, um ihn zu prüfen.", "El comando está anidado demasiado profundo para comprobarlo.", "La commande est trop imbriquée pour être vérifiée.", "Команда слишком глубоко вложена, её нельзя проверить.", "O comando está aninhado demais para ser verificado.", "الأمر متداخل بعمق شديد ولا يمكن فحصه.", "Il comando è troppo annidato per essere controllato.", "कमांड इतनी गहराई तक नेस्टेड है कि उसकी जाँच नहीं हो सकती।", "Perintah bersarang terlalu dalam untuk diperiksa."]),
    ("dangerous shell command ({}) requires approval", ["This command can do damage ({}).", "这条命令可能造成破坏（{}）。", "這條命令可能造成破壞（{}）。", "このコマンドは損害を与えるおそれがあります（{}）。",
        "이 명령은 피해를 줄 수 있습니다({}).", "Dieser Befehl kann Schaden anrichten ({}).", "Este comando puede causar daños ({}).", "Cette commande peut causer des dégâts ({}).", "Эта команда может причинить вред ({}).", "Este comando pode causar danos ({}).", "قد يسبب هذا الأمر ضررًا ({}).", "Questo comando può causare danni ({}).", "यह कमांड नुकसान पहुंचा सकता है ({})।", "Perintah ini dapat menimbulkan kerusakan ({})."]),
    ("modifying protected workspace metadata '{}' requires approval", ["This changes protected data of the workspace ({}).", "这会修改工作区受保护的数据（{}）。", "這會修改工作區受保護的資料（{}）。", "保護されたワークスペースのデータを変更します（{}）。",
        "작업 공간의 보호된 데이터를 변경합니다({}).", "Geschützte Daten des Arbeitsbereichs werden geändert ({}).", "Se modificarán datos protegidos del espacio de trabajo ({}).", "Des données protégées de l’espace de travail seront modifiées ({}).", "Будут изменены защищённые данные рабочей области ({}).", "Isso altera dados protegidos do workspace ({}).", "يغيّر هذا بيانات محمية في مساحة العمل ({}).", "Questa azione modifica dati protetti del workspace ({}).", "यह वर्कस्पेस के सुरक्षित डेटा ({}) को बदलता है।", "Ini mengubah data workspace yang dilindungi ({})."]),
    ("tool type set to ask first: '{}'", ["You chose to be asked before tools of this type run.", "你设置了这类工具要先询问。", "你設定了這類工具要先詢問。", "この種類のツールは先に確認する設定になっています。",
        "이 종류의 도구는 먼저 묻도록 설정되어 있습니다.", "Du wolltest vor Werkzeugen dieser Art gefragt werden.", "Elegiste que se te pregunte antes de usar herramientas de este tipo.", "Vous avez choisi d’être consulté avant ce type d’outil.", "Вы просили спрашивать перед инструментами этого вида.", "Você optou por ser consultado antes da execução de ferramentas deste tipo.", "اخترت أن يُطلب منك الإذن قبل تشغيل الأدوات من هذا النوع.", "Hai scelto di ricevere una richiesta di conferma prima che vengano eseguiti strumenti di questo tipo.", "आपने इस प्रकार के टूल्स चलने से पहले अनुमति पूछे जाने का विकल्प चुना है।", "Anda memilih untuk dimintai persetujuan sebelum alat jenis ini dijalankan."]),
    ("switch active workspace to '{}' (grants read/write access inside this directory)", ["The conversation moves to {} and may read and change files there.", "会话将切换到 {}，并可读写其中的文件。", "對話將切換到 {}，並可讀寫其中的檔案。", "会話は {} に移り、そのファイルを読み書きできます。",
        "대화가 {}(으)로 이동하며 그곳의 파일을 읽고 쓸 수 있습니다.", "Die Unterhaltung wechselt zu {} und darf dort Dateien lesen und ändern.", "La conversación pasa a {} y podrá leer y modificar sus archivos.", "La conversation passe à {} et pourra y lire et modifier des fichiers.", "Беседа перейдёт в {} и сможет читать и изменять там файлы.", "A conversa muda para {} e pode ler e alterar arquivos lá.", "تنتقل المحادثة إلى {} وقد تقرأ الملفات وتعدلها هناك.", "La conversazione si sposta in {} e può leggere e modificare i file lì.", "बातचीत {} पर जा रही है और वहाँ फ़ाइलें पढ़ व बदल सकती है।", "Percakapan berpindah ke {} dan dapat membaca serta mengubah file di sana."]),
    ("matched {} rule for '{}'", ["One of your permission rules asks first.", "你的一条权限规则要求先确认。", "你的一條權限規則要求先確認。", "権限ルールにより、先に確認します。",
        "권한 규칙에 따라 먼저 확인합니다.", "Eine deiner Berechtigungsregeln fragt zuerst nach.", "Una de tus reglas de permisos pregunta antes.", "L’une de vos règles d’autorisation demande d’abord.", "Одно из ваших правил доступа требует подтверждения.", "Uma de suas regras de permissão pergunta antes.", "إحدى قواعد الأذونات لديك تطلب التأكيد أولاً.", "Una delle tue regole di autorizzazione chiede prima conferma.", "आपका एक अनुमति नियम पहले पूछता है।", "Salah satu aturan izin Anda meminta konfirmasi terlebih dahulu."]),
];

const SENSITIVE: [&str; 14] = ["This touches a sensitive file or credentials ({}).", "这涉及敏感文件或凭据（{}）。", "這涉及敏感檔案或憑證（{}）。", "機密ファイルまたは認証情報に関わります（{}）。",
    "민감한 파일 또는 자격 증명과 관련됩니다({}).", "Dies betrifft eine sensible Datei oder Zugangsdaten ({}).", "Esto afecta a un archivo sensible o a credenciales ({}).", "Cela concerne un fichier sensible ou des identifiants ({}).", "Это касается конфиденциального файла или учётных данных ({}).", "Isso acessa um arquivo sensível ou credenciais ({}).", "يمسّ هذا ملفًا حساسًا أو بيانات اعتماد ({}).", "Questa azione tocca un file sensibile o delle credenziali ({}).", "यह किसी संवेदनशील फ़ाइल या क्रेडेंशियल ({}) को छूता है।", "Ini menyentuh file sensitif atau kredensial ({})."];

/// "Allow “Write file”?"
pub(crate) fn heading(label: &str, locale: TuiLocale) -> String {
    if label.trim().is_empty() {
        return locale.pick(["Allow this action?", "允许这次操作吗？", "允許這次操作嗎？", "この操作を許可しますか？", "이 작업을 허용할까요?", "Diese Aktion erlauben?", "¿Permitir esta acción?", "Autoriser cette action ?", "Разрешить это действие?", "Permitir esta ação?", "هل تريد السماح بهذا الإجراء؟", "Consentire questa azione?", "क्या इस कार्रवाई की अनुमति दें?", "Izinkan tindakan ini?"]).into();
    }
    locale.fmt(["Allow “{0}”?", "允许「{0}」吗？", "允許「{0}」嗎？", "「{0}」を許可しますか？", "‘{0}’ 작업을 허용할까요?", "„{0}“ erlauben?", "¿Permitir «{0}»?", "Autoriser « {0} » ?", "Разрешить «{0}»?", "Permitir “{0}”?", "هل تريد السماح لـ “{0}”؟", "Consentire “{0}”?", "क्या “{0}” की अनुमति दें?", "Izinkan “{0}”?"], &[("{0}", label.trim())])
}

/// What the reason adds to the heading. A reason that is not known is shown as it was written.
pub(crate) fn explanation(reason: &str, locale: TuiLocale) -> Option<String> {
    let reason = reason.trim();
    // Only the letters of the pattern are compared without case, so what they surround keeps its place.
    let lower = reason.to_ascii_lowercase();
    if reason.is_empty() || PLAIN.iter().any(|plain| values_in(plain, &lower).is_some()) { return None; }
    for (pattern, rows) in FACTS {
        let Some(values) = values_in(pattern, &lower) else { continue };
        let at = |value: &&str| { let start = value.as_ptr() as usize - lower.as_ptr() as usize; &reason[start..start + value.len()] };
        let mut values = values.iter().map(at);
        return Some(locale.pick(*rows).split("{}").enumerate().map(|(index, words)| if index == 0 { words.to_owned() } else { values.next().unwrap_or_default().to_owned() + words }).collect());
    }
    if values_in("workspace_auto profile requires approval for {}", &lower).is_some() { return None; }
    Some(reason.to_owned())
}

/// Adds the lines to a request that is on its way to a client.
pub(crate) fn describe(request: &mut Value, tool: &str, reason: &str, locale: TuiLocale) {
    request["title"] = json!(heading(locale.tool_label(tool), locale));
    request["explanation"] = json!(explanation(reason, locale));
}

/// The same for what waits in a chat that is opened again.
pub(crate) fn describe_waiting(items: &mut [nola_engine::PendingInteractionView], locale: TuiLocale) {
    for item in items {
        if let nola_engine::PendingInteractionView::Approval { tool_name, reason, title, explanation: more, .. } = item {
            *title = Some(heading(locale.tool_label(tool_name), locale));
            *more = explanation(reason, locale);
        }
    }
}

/// For apps that have Core in the process and show requests of any host. `label` is the name of the tool when the app knows a better one.
pub(crate) fn words_json(req: &Value) -> Value {
    let locale = TuiLocale::from_lang_str(req.str_or(&["locale"], "en"));
    let (tool, reason) = (req.str_or(&["tool"], ""), req.str_or(&["reason"], ""));
    let arguments = match req.get("arguments") {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or(Value::Null),
        Some(arguments) => arguments.clone(),
        None => Value::Null,
    };
    json!({
        "title": heading(req.str_non_empty(&["label"]).unwrap_or_else(|| locale.tool_label(tool)), locale),
        "explanation": explanation(reason, locale),
        "risk_level": nola_engine::classify_approval_metadata(tool, &arguments, reason).risk_level,
    })
}

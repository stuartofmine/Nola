// SPDX-License-Identifier: AGPL-3.0-only
//! The commands of the command line. One table lists every command, its other
//! names, what it does and how it is called. The parser, the overview, the help
//! of one command and the hint for a mistyped name are made from it.

use std::io::IsTerminal;

use nola_types::commands::{find_slash_command, TERMINAL};

use crate::tui::i18n::TuiLocale;

type Text = [&'static str; 14];

struct Command {
    name: &'static str,
    /// Other names for the same command.
    aliases: &'static [&'static str],
    text: Text,
    usage: &'static [&'static str],
}

const GROUPS: &[(Text, &[Command])] = &[
    (["Chat and tasks", "对话与任务", "對話與任務", "会話とタスク", "대화 및 작업", "Chat und Aufgaben", "Chat y tareas", "Discussion et tâches", "Чат и задачи", "Chat e tarefas", "الدردشة والمهام", "Chat e attività", "चैट और कार्य", "Obrolan dan tugas"], &[
        Command { name: "tui", aliases: &["resume", "chat"], text: ["Open the terminal interface (same as `nola`)", "打开终端界面（等同于 nola）", "開啟終端介面（等同於 nola）", "ターミナル画面を開く（nola と同じ）", "터미널 화면 열기 (nola 와 동일)", "Terminaloberfläche öffnen (wie `nola`)", "Abrir la interfaz de terminal (igual que `nola`)", "Ouvrir l’interface du terminal (comme `nola`)", "Открыть интерфейс терминала (как `nola`)", "Abrir a interface de terminal (o mesmo que `nola`)", "افتح واجهة الطرفية (مماثل لـ `nola`)", "Apri l'interfaccia del terminale (uguale a `nola`)", "टर्मिनल इंटरफ़ेस खोलें (`nola` के समान)", "Buka antarmuka terminal (sama seperti `nola`)"],
            usage: &["nola tui [--resume] [--session <id>] [-m <model>]"] },
        Command { name: "run", aliases: &["ask", "exec"], text: ["Run one task and print the reply", "执行一次任务并输出回复", "執行一次任務並輸出回覆", "タスクを一度実行して回答を出力", "작업을 한 번 실행하고 답변 출력", "Eine Aufgabe ausführen und die Antwort ausgeben", "Ejecutar una tarea y mostrar la respuesta", "Exécuter une tâche et afficher la réponse", "Выполнить одну задачу и вывести ответ", "Executar uma tarefa e imprimir a resposta", "تشغيل مهمة واحدة وطباعة الرد", "Esegui un'attività e stampa la risposta", "एक कार्य चलाएँ और उत्तर प्रिंट करें", "Jalankan satu tugas dan cetak balasannya"],
            usage: &["nola run \"<task>\" [--session <id> | --continue] [-m <model>] [--reasoning-effort <level>]", "nola run \"<task>\" [--json | --json-schema <file>] [--output <file>]", "nola run \"<task>\" [--no-tools] [--max-steps <n>] [--allowed-dir <dir>] [--yes]"] },
        Command { name: "review", aliases: &[], text: ["Review code changes and list real problems", "审查代码改动，列出真实问题", "審查程式碼變更，列出真實問題", "コードの変更をレビューして問題点を挙げる", "코드 변경을 검토하고 실제 문제를 나열", "Codeänderungen prüfen und echte Probleme nennen", "Revisar cambios de código y listar problemas reales", "Relire les modifications et lister les vrais problèmes", "Проверить изменения кода и перечислить проблемы", "Revisar alterações de código e listar problemas reais", "مراجعة تغييرات الكود وسرد المشكلات الحقيقية", "Esamina le modifiche al codice ed elenca i problemi reali", "कोड परिवर्तनों की समीक्षा करें और वास्तविक समस्याएँ सूचीबद्ध करें", "Tinjau perubahan kode dan buat daftar masalah nyata"],
            usage: &["nola review [--uncommitted | --base <branch> | --commit <id>] [\"<focus>\"] [-m <model>] [--json] [--output <file>]"] },
        Command { name: "sessions", aliases: &["session", "history"], text: ["Find, show, delete or back up chats", "查找、查看、删除或备份会话", "尋找、檢視、刪除或備份工作階段", "会話の検索・表示・削除・バックアップ", "대화 검색, 보기, 삭제, 백업", "Chats suchen, anzeigen, löschen oder sichern", "Buscar, ver, borrar o respaldar chats", "Rechercher, afficher, supprimer ou sauvegarder", "Поиск, просмотр, удаление и копия чатов", "Buscar, exibir, excluir ou fazer backup de conversas", "البحث عن المحادثات أو عرضها أو حذفها أو نسخها احتياطيًا", "Trova, mostra, elimina o esegui il backup delle chat", "चैट खोजें, दिखाएं, हटाएं या बैकअप लें", "Cari, tampilkan, hapus, atau cadangkan chat"],
            usage: &["nola sessions [list] [--limit <n>] [-q <text>] [-w [dir]] [--all] [--archived]", "nola sessions show <id>", "nola sessions rename <id> <title>", "nola sessions fork <id> [title]", "nola sessions <archive | unarchive | delete> <id>", "nola sessions backup <file>"] },
        Command { name: "memory", aliases: &["memories"], text: ["List and change what Nola remembers", "查看和修改记忆", "檢視和修改記憶", "記憶の一覧と変更", "기억 보기 및 변경", "Erinnerungen ansehen und ändern", "Ver y cambiar lo que recuerda Nola", "Voir et modifier la mémoire", "Просмотр и изменение памяти", "Listar e alterar o que o Nola lembra", "عرض وتغيير ما يتذكره Nola", "Elenca e modifica ciò che Nola ricorda", "Nola को जो याद है उसे सूचीबद्ध करें और बदलें", "Daftar dan ubah apa yang diingat Nola"],
            usage: &["nola memory [list]", "nola memory add --title <title> --content <text> [--summary <text>] [--kind <kind>] [--scope <scope>] [--tags <a,b>]", "nola memory revise <id> [--title <title>] [--content <text>] …", "nola memory delete <id>"] },
        Command { name: "scheduler", aliases: &["schedule", "automation", "automations", "cron"], text: ["List automations and run the due ones", "查看自动化并执行到期任务", "檢視自動化並執行到期任務", "自動化の一覧と期限到来分の実行", "자동화 보기 및 예정 작업 실행", "Automationen anzeigen und fällige starten", "Ver automatizaciones y ejecutar las pendientes", "Voir les automatisations et lancer celles dues", "Автоматизации: список и запуск", "Listar automações e executar as pendentes", "عرض الأتمتة وتشغيل المستحق منها", "Elenca le automazioni ed esegui quelle in scadenza", "स्वचालन सूचीबद्ध करें और देय कार्यों को चलाएँ", "Daftar otomatisasi dan jalankan yang jatuh tempo"],
            usage: &["nola scheduler [list | tick | run]"] },
    ]),
    (["Models and extensions", "模型与扩展", "模型與擴充", "モデルと拡張", "모델 및 확장", "Modelle und Erweiterungen", "Modelos y extensiones", "Modèles et extensions", "Модели и расширения", "Modelos e extensões", "النماذج والملحقات", "Modelli ed estensioni", "मॉडल और एक्सटेंशन", "Model dan ekstensi"], &[
        Command { name: "model", aliases: &["models", "provider", "providers"], text: ["Connect, test and choose models", "连接、测试和选择模型", "連接、測試和選擇模型", "モデルの接続・テスト・選択", "모델 연결, 테스트, 선택", "Modelle verbinden, testen und wählen", "Conectar, probar y elegir modelos", "Connecter, tester et choisir les modèles", "Подключение, проверка и выбор моделей", "Conectar, testar e escolher modelos", "ربط النماذج واختبارها واختيارها", "Connetti, testa e scegli i modelli", "मॉडल कनेक्ट करें, जाँचें और चुनें", "Hubungkan, uji, dan pilih model"],
            usage: &["nola model [list | connections | discover | configure | import | probe | apply-config | stop | local | acquire]"] },
        Command { name: "config", aliases: &["settings"], text: ["Check, edit or apply the configuration file", "检查、编辑或应用配置文件", "檢查、編輯或套用設定檔", "設定ファイルの確認・編集・適用", "구성 파일 확인, 편집, 적용", "Konfigurationsdatei prüfen, bearbeiten, anwenden", "Revisar, editar o aplicar la configuración", "Vérifier, modifier ou appliquer la configuration", "Проверка, правка и применение настроек", "Verificar, editar ou aplicar o arquivo de configuração", "افحص ملف الإعدادات أو حرّره أو طبّقه", "Controlla, modifica o applica il file di configurazione", "कॉन्फ़िगरेशन फ़ाइल जाँचें, संपादित करें या लागू करें", "Periksa, edit, atau terapkan file konfigurasi"],
            usage: &["nola config", "nola config init [--force]", "nola config check [path]", "nola config apply [path] [--dry-run]", "nola config edit [path]", "nola config example"] },
        Command { name: "plugin", aliases: &["plugins", "extension", "extensions"], text: ["Install and manage plugins", "安装和管理插件", "安裝和管理外掛", "プラグインの導入と管理", "플러그인 설치 및 관리", "Plugins installieren und verwalten", "Instalar y gestionar complementos", "Installer et gérer les extensions", "Установка и управление плагинами", "Instalar e gerenciar plugins", "تثبيت المكونات الإضافية وإدارتها", "Installa e gestisci plugin", "प्लगइन इंस्टॉल और प्रबंधित करें", "Instal dan kelola plugin"],
            usage: &["nola plugin [list]", "nola plugin install <package | repository | path> [--id <id>] [--version <version>] [--entry <path>]", "nola plugin <enable | disable | remove> <id>"] },
        Command { name: "channel", aliases: &["channels", "gateway"], text: ["Chat with Nola from Telegram, Feishu or Weixin", "通过 Telegram、飞书或微信与 Nola 对话", "透過 Telegram、飛書或微信與 Nola 對話", "Telegram・Feishu・Weixin から Nola と会話", "Telegram, Feishu, Weixin 에서 Nola 와 대화", "Mit Nola über Telegram, Feishu oder Weixin chatten", "Hablar con Nola desde Telegram, Feishu o Weixin", "Parler à Nola depuis Telegram, Feishu ou Weixin", "Чат с Nola из Telegram, Feishu или Weixin", "Converse com a Nola pelo Telegram, Feishu ou Weixin", "تحدّث مع Nola عبر Telegram أو Feishu أو Weixin", "Chatta con Nola da Telegram, Feishu o Weixin", "Telegram, Feishu या Weixin से Nola के साथ चैट करें", "Mengobrol dengan Nola melalui Telegram, Feishu, atau Weixin"],
            usage: &["nola channel [list]", "nola channel add <telegram | feishu | weixin> …", "nola channel approve <id> <code>", "nola channel remove <id>", "nola channel run"] },
        Command { name: "mcp", aliases: &[], text: ["Connect MCP servers", "连接 MCP 服务", "連接 MCP 服務", "MCP サーバーを接続", "MCP 서버 연결", "MCP-Server verbinden", "Conectar servidores MCP", "Connecter des serveurs MCP", "Подключить серверы MCP", "Conectar servidores MCP", "ربط خوادم MCP", "Connetti server MCP", "MCP सर्वर कनेक्ट करें", "Hubungkan server MCP"],
            usage: &["nola mcp [list]", "nola mcp add <name> [--env <NAME=value>] -- <command> [args]", "nola mcp add <name> --url <address> [--header \"<Name: value>\"]", "nola mcp remove <id>", "nola mcp check <id>", "nola mcp login <id>", "nola mcp logout <id>"] },
        Command { name: "mcp-serve", aliases: &[], text: ["Offer the tools of Nola to other programs over MCP", "通过 MCP 向其他程序提供 Nola 的工具", "透過 MCP 向其他程式提供 Nola 的工具", "MCP で Nola のツールを他のプログラムに提供", "MCP 로 다른 프로그램에 Nola 도구 제공", "Werkzeuge von Nola über MCP bereitstellen", "Ofrecer las herramientas de Nola por MCP", "Fournir les outils de Nola via MCP", "Инструменты Nola для других программ по MCP", "Oferecer as ferramentas do Nola a outros programas via MCP", "توفير أدوات Nola لبرامج أخرى عبر MCP", "Offri gli strumenti di Nola ad altri programmi tramite MCP", "MCP के माध्यम से अन्य प्रोग्राम को Nola के टूल उपलब्ध कराएं", "Tawarkan alat Nola ke program lain melalui MCP"],
            usage: &["nola mcp-serve"] },
    ]),
    (["Agents and computers", "智能体与电脑", "智慧體與電腦", "エージェントとコンピューター", "에이전트 및 컴퓨터", "Agenten und Computer", "Agentes y equipos", "Agents et ordinateurs", "Агенты и компьютеры", "Agentes e computadores", "الوكلاء وأجهزة الكمبيوتر", "Agenti e computer", "एजेंट और कंप्यूटर", "Agen dan komputer"], &[
        Command { name: "agent", aliases: &["agents", "bot", "bots", "expert", "experts"], text: ["Bots, experts and their work", "Bot、专家及其工作", "Bot、專家及其工作", "Bot・エキスパートとその作業", "봇, 전문가 및 작업", "Bots, Experten und ihre Arbeit", "Bots, expertos y su trabajo", "Bots, experts et leur travail", "Боты, эксперты и их работа", "Bots, especialistas e seus trabalhos", "الروبوتات والخبراء وأعمالهم", "Bot, esperti e il loro lavoro", "Bot, विशेषज्ञ और उनका काम", "Bot, pakar, dan pekerjaannya"],
            usage: &["nola agent [status | bots | experts | templates] [--json]"] },
        Command { name: "room", aliases: &["rooms"], text: ["Rooms in which experts work together", "专家协作房间", "專家協作房間", "エキスパートの共同作業ルーム", "전문가 협업 룸", "Räume, in denen Experten zusammenarbeiten", "Salas donde colaboran los expertos", "Salons où les experts collaborent", "Комнаты совместной работы экспертов", "Salas onde especialistas trabalham juntos", "غرف يتعاون فيها الخبراء معاً", "Stanze in cui gli esperti collaborano", "वे रूम जहाँ विशेषज्ञ साथ मिलकर काम करते हैं", "Ruang tempat para ahli bekerja bersama"],
            usage: &["nola room [list] [--json]", "nola room show <id>", "nola room create --name <name>"] },
        Command { name: "orch", aliases: &["orchestrate"], text: ["Runs of external coding agents", "外部编码智能体的运行记录", "外部編碼智慧體的執行記錄", "外部コーディングエージェントの実行", "외부 코딩 에이전트 실행", "Läufe externer Coding-Agenten", "Ejecuciones de agentes externos", "Exécutions d’agents de code externes", "Запуски внешних агентов", "Execuções de agentes de código externos", "عمليات تشغيل وكلاء البرمجة الخارجيين", "Esecuzioni di agenti di coding esterni", "बाहरी कोडिंग एजेंट के रन", "Eksekusi agen pengodean eksternal"],
            usage: &["nola orch [runs] [--json]", "nola orch diff <work_id>", "nola orch <merge | discard> <work_id>", "nola orch continue <work_id> <instruction>", "nola orch cancel <run_id>"] },
        Command { name: "web", aliases: &["ui"], text: ["Start the web interface", "启动 Web 界面", "啟動 Web 介面", "Web 画面を起動", "웹 화면 시작", "Weboberfläche starten", "Iniciar la interfaz web", "Démarrer l’interface web", "Запустить веб-интерфейс", "Iniciar a interface web", "بدء واجهة الويب", "Avvia l'interfaccia web", "वेब इंटरफ़ेस शुरू करें", "Mulai antarmuka web"],
            usage: &["nola web [--host 127.0.0.1] [--port 5001] [--web-root <dir>] [--json]"] },
        Command { name: "server", aliases: &["serve", "daemon"], text: ["Run Nola as a service", "以服务方式运行 Nola", "以服務方式執行 Nola", "Nola をサービスとして実行", "Nola 를 서비스로 실행", "Nola als Dienst ausführen", "Ejecutar Nola como servicio", "Exécuter Nola comme service", "Запустить Nola как службу", "Executar Nola como serviço", "تشغيل Nola كخدمة", "Esegui Nola come servizio", "Nola को सेवा के रूप में चलाएँ", "Jalankan Nola sebagai layanan"],
            usage: &["nola server [--host 127.0.0.1] [--port 5001] [--json]"] },
        Command { name: "relay", aliases: &["pair"], text: ["Reach this computer from other networks", "从其他网络访问这台电脑", "從其他網路存取這台電腦", "別のネットワークからこの PC に接続", "다른 네트워크에서 이 컴퓨터에 연결", "Diesen Computer aus anderen Netzen erreichen", "Acceder a este equipo desde otras redes", "Joindre cet ordinateur depuis un autre réseau", "Доступ к этому компьютеру из других сетей", "Acessar este computador de outras redes", "الوصول إلى هذا الكمبيوتر من شبكات أخرى", "Raggiungi questo computer da altre reti", "अन्य नेटवर्क से इस कंप्यूटर तक पहुँचें", "Jangkau komputer ini dari jaringan lain"],
            usage: &["nola relay [status]", "nola relay enable [--relays <urls>]", "nola relay disable", "nola relay pair [--role mobile|worker] [--os auto|windows|macos|linux] [--ttl <seconds>]", "nola relay revoke <id> | --rotate-room", "nola relay connect --stdin [--port <n>]", "nola relay account [--forget]"] },
        Command { name: "verify", aliases: &["nodes", "node"], text: ["Test on other computers", "在其他电脑上验证", "在其他電腦上驗證", "他のコンピューターで検証", "다른 컴퓨터에서 검증", "Auf anderen Computern prüfen", "Comprobar en otros equipos", "Vérifier sur d’autres ordinateurs", "Проверка на других компьютерах", "Testar em outros computadores", "الاختبار على أجهزة كمبيوتر أخرى", "Test su altri computer", "अन्य कंप्यूटरों पर परीक्षण करें", "Uji di komputer lain"],
            usage: &["nola verify [nodes] [--json]", "nola verify runs [--conversation <id>] [--limit <n>] [--json]", "nola verify show <run_id>", "nola verify cancel <run_id>", "nola verify pair [--relay | --lan] [--os auto|windows|macos|linux] [--cap default|gui|headless]", "                 [--model-source host|worker|delegated] [--name <id>] [--host <ip:port>]"] },
        Command { name: "worker", aliases: &["workers"], text: ["Let another Nola use this computer", "让另一台 Nola 使用这台电脑", "讓另一台 Nola 使用這台電腦", "別の Nola にこの PC を使わせる", "다른 Nola 가 이 컴퓨터를 사용하도록 허용", "Diesen Computer einem anderen Nola überlassen", "Prestar este equipo a otro Nola", "Prêter cet ordinateur à un autre Nola", "Отдать компьютер другому Nola", "Permitir que outro Nola use este computador", "السماح لـ Nola آخر باستخدام هذا الكمبيوتر", "Consenti a un altro Nola di usare questo computer", "किसी अन्य Nola को इस कंप्यूटर का उपयोग करने दें", "Izinkan Nola lain menggunakan komputer ini"],
            usage: &[
                "nola worker [install] --pair <ip:port> [--model-source host|worker|delegated]",
                "nola worker --host <https-url> --token <nola_wrk_…> [--cap <cap>] [--slots <n>]",
                "nola worker --relay-stdin [--model-source host|worker]",
                "nola worker <start | stop | status | uninstall>",
            ] },
    ]),
    (["Nola itself", "Nola 本身", "Nola 本身", "Nola 本体", "Nola 자체", "Nola selbst", "Nola", "Nola", "Nola", "O próprio Nola", "Nola نفسه", "Nola stesso", "स्वयं Nola", "Nola sendiri"], &[
        Command { name: "doctor", aliases: &[], text: ["Check what Nola needs on this computer", "检查这台电脑的运行环境", "檢查這台電腦的執行環境", "このコンピューターの環境を確認", "이 컴퓨터의 환경 확인", "Umgebung auf diesem Computer prüfen", "Comprobar el entorno de este equipo", "Vérifier l’environnement de cet ordinateur", "Проверить окружение на этом компьютере", "Verifique o que a Nola precisa neste computador", "تحقق مما تحتاجه Nola على هذا الكمبيوتر", "Controlla ciò di cui Nola ha bisogno su questo computer", "जाँचें कि इस कंप्यूटर पर Nola को क्या चाहिए", "Periksa apa yang dibutuhkan Nola di komputer ini"],
            usage: &["nola doctor [--json]"] },
        Command { name: "completion", aliases: &["completions"], text: ["Complete commands with the Tab key", "用 Tab 键补全命令", "用 Tab 鍵補全命令", "Tab キーでコマンドを補完", "Tab 키로 명령어 완성", "Befehle mit der Tabulatortaste ergänzen", "Completar comandos con la tecla Tab", "Compléter les commandes avec Tab", "Дополнять команды клавишей Tab", "Complete comandos com a tecla Tab", "أكمل الأوامر بمفتاح Tab", "Completa i comandi con il tasto Tab", "Tab कुंजी से कमांड पूरे करें", "Lengkapi perintah dengan tombol Tab"],
            usage: &["nola completion <bash | zsh | fish>"] },
        Command { name: "update", aliases: &["upgrade"], text: ["Look for a new version", "检查新版本", "檢查新版本", "新しいバージョンを確認", "새 버전 확인", "Nach einer neuen Version suchen", "Buscar una versión nueva", "Rechercher une nouvelle version", "Проверить обновления", "Procurar uma nova versão", "البحث عن إصدار جديد", "Cerca una nuova versione", "नया संस्करण खोजें", "Cari versi baru"],
            usage: &["nola update [check [manifest_url]]", "nola update download <dir>"] },
        Command { name: "version", aliases: &[], text: ["Show the version", "显示版本", "顯示版本", "バージョンを表示", "버전 표시", "Version anzeigen", "Mostrar la versión", "Afficher la version", "Показать версию", "Mostrar a versão", "عرض الإصدار", "Mostra la versione", "संस्करण दिखाएँ", "Tampilkan versi"],
            usage: &["nola version [--json]"] },
        Command { name: "help", aliases: &["man"], text: ["Show the help of a command", "查看某个命令的帮助", "檢視某個命令的說明", "コマンドのヘルプを表示", "명령어 도움말 표시", "Hilfe zu einem Befehl anzeigen", "Mostrar la ayuda de un comando", "Afficher l’aide d’une commande", "Справка по команде", "Mostrar a ajuda de um comando", "عرض تعليمات أمر معين", "Mostra la guida di un comando", "किसी कमांड की सहायता दिखाएँ", "Tampilkan bantuan untuk suatu perintah"],
            usage: &["nola help [command]"] },
    ]),
];

const OPTIONS: &[(&str, Text)] = &[
    ("-m, --model <id>", ["Model for this run", "本次使用的模型", "本次使用的模型", "使用するモデル", "이번에 사용할 모델", "Modell für diesen Lauf", "Modelo para esta ejecución", "Modèle pour cette exécution", "Модель для этого запуска", "Modelo para esta execução", "نموذج هذا التشغيل", "Modello per questa esecuzione", "इस रन के लिए मॉडल", "Model untuk proses ini"]),
    ("--backend <agent>", ["External agent (codex, claude_code, opencode…)", "外部代理（codex、claude_code、antigravity 等）", "外部代理（codex、claude_code、antigravity 等）", "外部エージェント（codex・claude_code 等）", "외부 에이전트 (codex, claude_code, opencode 등)", "Externer Agent (codex, claude_code, opencode…)", "Agente externo (codex, claude_code, opencode…)", "Agent externe (codex, claude_code, opencode…)", "Внешний агент (codex, claude_code, opencode…)", "Agente externo (codex, claude_code, opencode…)", "وكيل خارجي (codex, claude_code, opencode…)", "Agente esterno (codex, claude_code, opencode…)", "बाहरी एजेंट (codex, claude_code, opencode…)", "Agen eksternal (codex, claude_code, opencode…)"]),
    ("--endpoint <url>", ["Override API endpoint URL for this run", "覆盖本次运行的 API 接口地址", "覆寫本次執行的 API 端點位址", "この実行の API エンドポイントを上書き", "이번 실행의 API 엔드포인트 재정의", "API-Endpunkt für diesen Lauf überschreiben", "Sobrescribir URL de API para esta ejecución", "Remplacer l’URL d’API pour cette exécution", "Переопределить URL API для этого запуска", "Substituir URL do endpoint da API para esta execução", "تجاوز عنوان URL لنقطة نهاية API لهذا التشغيل", "Sostituisci URL endpoint API per questa esecuzione", "इस रन के लिए API एंडपॉइंट URL ओवरराइड करें", "Timpa URL endpoint API untuk eksekusi ini"]),
    ("--reasoning-effort <lvl>", ["Thinking: auto, none, low, medium, high, xhigh…", "思考强度：auto、none、low、medium、high 等", "思考強度：auto、none、low、medium、high 等", "思考強度：auto・none・low・medium・high など", "추론 강도: auto, none, low, medium, high 등", "Denktiefe: auto, none, low, medium, high usw.", "Razonamiento: auto, none, low, medium, high…", "Réflexion : auto, none, low, medium, high…", "Глубина мысли: auto, none, low, medium, high…", "Pensamento: auto, none, low, medium, high, xhigh…", "التفكير: auto, none, low, medium, high, xhigh…", "Pensiero: auto, none, low, medium, high, xhigh…", "सोचने का स्तर: auto, none, low, medium, high, xhigh…", "Pemikiran: auto, none, low, medium, high, xhigh…"]),
    ("-r, --resume", ["Continue the last chat of this folder", "继续当前目录的上次会话", "繼續目前目錄的上次工作階段", "このフォルダーの前回の会話を続ける", "이 폴더의 마지막 대화 계속", "Letzten Chat dieses Ordners fortsetzen", "Continuar el último chat de esta carpeta", "Reprendre la dernière discussion du dossier", "Продолжить последний чат этой папки", "Continuar o último chat desta pasta", "متابعة آخر محادثة في هذا المجلد", "Continua l'ultima chat di questa cartella", "इस फ़ोल्डर की पिछली चैट जारी रखें", "Lanjutkan obrolan terakhir di folder ini"]),
    ("-c, --continue", ["Continue the last chat in `nola run`", "在 `nola run` 中继续当前目录上次会话", "在 `nola run` 中繼續目前目錄上次對話", "`nola run` で前回の会話を続ける", "`nola run`에서 마지막 대화 계속", "Letzten Chat in `nola run` fortsetzen", "Continuar el último chat en `nola run`", "Reprendre la dernière discussion dans `nola run`", "Продолжить последний чат в `nola run`", "Continuar o último chat em `nola run`", "متابعة آخر محادثة في `nola run`", "Continua l'ultima chat in `nola run`", "`nola run` में पिछली चैट जारी रखें", "Lanjutkan obrolan terakhir di `nola run`"]),
    ("--session <id>", ["Continue one chat", "继续指定会话", "繼續指定工作階段", "指定した会話を続ける", "지정한 대화 계속", "Einen bestimmten Chat fortsetzen", "Continuar un chat concreto", "Reprendre une discussion précise", "Продолжить указанный чат", "Continuar um chat", "متابعة محادثة واحدة", "Continua una chat", "एक चैट जारी रखें", "Lanjutkan satu obrolan"]),
    ("-C, --project <dir>", ["Folder to work in", "工作目录", "工作目錄", "作業フォルダー", "작업 폴더", "Arbeitsordner", "Carpeta de trabajo", "Dossier de travail", "Рабочая папка", "Pasta de trabalho", "المجلد للعمل فيه", "Cartella in cui lavorare", "कार्य करने के लिए फ़ोल्डर", "Folder kerja"]),
    ("--config <file>", ["Configuration file (.jsonc / .json)", "指定配置文件（.jsonc / .json）", "指定設定檔（.jsonc / .json）", "設定ファイル（.jsonc / .json）", "구성 파일 (.jsonc / .json)", "Konfigurationsdatei (.jsonc / .json)", "Archivo de configuración (.jsonc / .json)", "Fichier de configuration (.jsonc / .json)", "Файл конфигурации (.jsonc / .json)", "Arquivo de configuração (.jsonc / .json)", "ملف الإعدادات (.jsonc / .json)", "File di configurazione (.jsonc / .json)", "कॉन्फ़िगरेशन फ़ाइल (.jsonc / .json)", "File konfigurasi (.jsonc / .json)"]),
    ("--permission-profile <mode>", ["workspace_auto, cautious or allow_all", "权限模式：workspace_auto、cautious 或 allow_all", "權限模式：workspace_auto、cautious 或 allow_all", "権限モード：workspace_auto・cautious・allow_all", "권한 모드: workspace_auto, cautious, allow_all", "Berechtigungen: workspace_auto, cautious oder allow_all", "Permisos: workspace_auto, cautious o allow_all", "Permissions : workspace_auto, cautious ou allow_all", "Разрешения: workspace_auto, cautious или allow_all", "workspace_auto, cautious ou allow_all", "workspace_auto أو cautious أو allow_all", "workspace_auto, cautious o allow_all", "workspace_auto, cautious या allow_all", "workspace_auto, cautious atau allow_all"]),
    ("-y, --yes", ["Shortcut for --permission-profile allow_all", "等同于 --permission-profile allow_all", "等同於 --permission-profile allow_all", "--permission-profile allow_all の短縮形", "--permission-profile allow_all 단축 옵션", "Kurzform für --permission-profile allow_all", "Atajo para --permission-profile allow_all", "Raccourci pour --permission-profile allow_all", "Сокращение для --permission-profile allow_all", "Atalho para --permission-profile allow_all", "اختصار لـ --permission-profile allow_all", "Scorciatoia per --permission-profile allow_all", "--permission-profile allow_all के लिए शॉर्टकट", "Pintasan untuk --permission-profile allow_all"]),
    ("--network-policy <mode>", ["Outbound network access: allow or deny", "出站网络策略：allow 或 deny", "出站網路策略：allow 或 deny", "外部ネットワーク通信：allow または deny", "외부 네트워크 정책: allow 또는 deny", "Netzwerkzugriff: allow oder deny", "Acceso de red: allow o deny", "Accès réseau : allow ou deny", "Доступ к сети: allow или deny", "Acesso de rede de saída: permitir ou negar", "الوصول الصادر إلى الشبكة: سماح أو رفض", "Accesso di rete in uscita: consenti o nega", "आउटबाउंड नेटवर्क एक्सेस: अनुमति दें या अस्वीकार करें", "Akses jaringan keluar: izinkan atau tolak"]),
    ("--no-tools", ["Disable tool calls for a pure text reply", "禁用工具调用，仅做纯文本问答", "停用工具呼叫，僅做純文字問答", "ツール呼び出しを無効化（テキスト応答のみ）", "도구 호출 비활성화 (텍스트 응답만)", "Werkzeuge deaktivieren (reine Textantwort)", "Desactivar herramientas (solo texto)", "Désactiver les outils (texte seul)", "Отключить инструменты (только текст)", "Desativar chamadas de ferramentas para uma resposta apenas em texto", "تعطيل استدعاءات الأدوات للحصول على رد نصي خالص", "Disabilita le chiamate agli strumenti per una risposta di solo testo", "शुद्ध टेक्स्ट उत्तर के लिए टूल कॉल अक्षम करें", "Nonaktifkan pemanggilan alat untuk balasan teks murni"]),
    ("--max-steps <n>", ["Maximum tool-calling steps in one turn", "单轮最大工具调用步数", "單輪最大工具呼叫步數", "1ターンの最大ツール実行ステップ数", "단일 턴 최대 도구 실행 단계 수", "Maximale Werkzeugschritte pro Lauf", "Máximo de pasos por ejecución", "Nombre maximal d’étapes par tour", "Максимум шагов за один запуск", "Máximo de etapas de chamada de ferramentas em um turno", "الحد الأقصى لخطوات استدعاء الأدوات في دور واحد", "Numero massimo di chiamate agli strumenti in un turno", "एक टर्न में टूल कॉल करने के अधिकतम चरण", "Langkah pemanggilan alat maksimum dalam satu giliran"]),
    ("-o, --output <file>", ["Write final reply text to a file", "将最终回复写入文件", "將最終回覆寫入檔案", "最終回答をファイルに書き出す", "최종 답변을 파일로 저장", "Antwort in Datei schreiben", "Guardar respuesta final en un archivo", "Écrire la réponse finale dans un fichier", "Записать итоговый ответ в файл", "Gravar texto da resposta final em um arquivo", "كتابة نص الرد النهائي في ملف", "Scrivi il testo della risposta finale su un file", "अंतिम उत्तर का टेक्स्ट किसी फ़ाइल में लिखें", "Tulis teks balasan akhir ke file"]),
    ("--lang <code>", ["Language of the interface", "界面语言", "介面語言", "表示言語", "화면 언어", "Sprache der Oberfläche", "Idioma de la interfaz", "Langue de l’interface", "Язык интерфейса", "Idioma da interface", "لغة الواجهة", "Lingua dell'interfaccia", "इंटरफ़ेस की भाषा", "Bahasa antarmuka"]),
    ("--db <file>", ["Database file", "数据库文件", "資料庫檔案", "データベースファイル", "데이터베이스 파일", "Datenbankdatei", "Archivo de base de datos", "Fichier de base de données", "Файл базы данных", "Arquivo de banco de dados", "ملف قاعدة البيانات", "File del database", "डेटाबेस फ़ाइल", "File database"]),
    ("--json", ["Output for programs", "输出供程序读取的 JSON", "輸出供程式讀取的 JSON", "プログラム向けの JSON 出力", "프로그램용 JSON 출력", "Ausgabe für Programme", "Salida para programas", "Sortie pour les programmes", "Вывод для программ", "Saída para programas", "مخرجات للبرامج", "Output per programmi", "प्रोग्राम के लिए आउटपुट", "Output untuk program"]),
    ("--debug", ["Print resolved route & policy diagnostics", "输出模型路由与策略调试信息", "輸出模型路由與策略除錯資訊", "モデルルートとポリシーの診断情報を出力", "모델 라우팅 및 정책 디버그 정보 출력", "Diagnose zu Modellroute & Richtlinien ausgeben", "Mostrar diagnóstico de ruta y permisos", "Afficher le diagnostic de route et permissions", "Вывести диагностику маршрута и прав", "Imprimir diagnósticos de rota e política resolvidos", "طباعة تشخيصات المسار والسياسة المحلولة", "Stampa la diagnostica di routing e policy risolta", "रिज़ॉल्व किए गए रूट और पॉलिसी डायग्नोस्टिक्स प्रिंट करें", "Cetak diagnostik rute & kebijakan yang diselesaikan"]),
];

fn commands() -> impl Iterator<Item = &'static Command> { GROUPS.iter().flat_map(|(_, commands)| commands.iter()) }

fn find(name: &str) -> Option<&'static Command> { commands().find(|c| c.name == name || c.aliases.contains(&name)) }

/// Commands without options of their own: they take those of a task.
const TASK_OPTIONS: &[&str] = &["tui", "run", "review", "scheduler", "mcp-serve", "doctor", "completion", "version", "help"];
/// What the apps call. The help does not show them.
const INTERNAL: &[&str] = &["model-import-bridge", "model-siwc-bridge"];

pub(super) fn exists(name: &str) -> bool { find(name).is_some() || INTERNAL.contains(&name) }

pub(super) fn has_own_options(name: &str) -> bool { exists(name) && !TASK_OPTIONS.contains(&name) }

/// The words that a first word stands for: `ask` means `run`.
pub(super) fn expand(typed: &str) -> Vec<&str> {
    match typed {
        "bot" | "bots" => vec!["agent", "bots"],
        "expert" | "experts" => vec!["agent", "experts"],
        "pair" => vec!["relay", "pair"],
        "resume" => vec!["tui", "--resume"],
        // Without a port it serves the socket of the desktop app.
        "daemon" => vec![typed],
        _ => vec![find(typed).map_or(typed, |command| command.name)],
    }
}

/// Bold and dim text on a terminal, plain text elsewhere.
fn style(code: &str, text: &str) -> String {
    let styled = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    if styled { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() }
}

pub(super) fn overview(locale: TuiLocale) -> String {
    let tagline = locale.pick([
        "Your local-first AI assistant", "本地优先的 AI 助理", "本地優先的 AI 助理", "ローカルファーストの AI アシスタント", "로컬 우선 AI 비서",
        "Dein lokaler KI-Assistent", "Tu asistente de IA local", "Votre assistant IA local", "Локальный ИИ-помощник", "Seu assistente de IA local-first", "مساعدك الذكي المحلي أولاً", "Il tuo assistente AI local-first", "आपका लोकल-फ़र्स्ट AI सहायक", "Asisten AI lokal-utama Anda",
    ]);
    let start = locale.pick([
        "Open the terminal interface", "打开终端界面", "開啟終端介面", "ターミナル画面を開く", "터미널 화면 열기",
        "Terminaloberfläche öffnen", "Abrir la interfaz de terminal", "Ouvrir l’interface du terminal", "Открыть интерфейс терминала", "Abrir a interface de terminal", "افتح واجهة الطرفية", "Apri l'interfaccia del terminale", "टर्मिनल इंटरफ़ेस खोलें", "Buka antarmuka terminal",
    ]);
    let options = locale.pick(["Options", "选项", "選項", "オプション", "옵션", "Optionen", "Opciones", "Options", "Параметры", "Opções", "الخيارات", "Opzioni", "विकल्प", "Opsi"]);
    let more = locale.pick([
        "Details of a command: nola help <command>", "查看命令详情：nola help <命令>", "檢視命令詳情：nola help <命令>", "コマンドの詳細：nola help <コマンド>",
        "명령어 자세히 보기: nola help <명령어>", "Mehr zu einem Befehl: nola help <Befehl>", "Detalles de un comando: nola help <comando>",
        "Détails d’une commande : nola help <commande>", "Подробнее о команде: nola help <команда>", "Detalhes de um comando: nola help <command>", "تفاصيل أمر: nola help <command>", "Dettagli di un comando: nola help <command>", "कमांड का विवरण: nola help <command>", "Detail perintah: nola help <command>",
    ]);
    let row = |name: &str, width: usize, text: &str| format!("  {}{}  {text}\n", style("36", name), " ".repeat(width.saturating_sub(name.len())));
    let mut out = format!("{} · {tagline}\n\n{}", style("1", "Nola"), row("nola", 10, start));
    for (title, commands) in GROUPS {
        out.push_str(&format!("\n{}\n", style("1", locale.pick(*title))));
        for command in *commands { out.push_str(&row(command.name, 10, locale.pick(command.text))); }
    }
    out.push_str(&format!("\n{}\n", style("1", options)));
    for (name, text) in OPTIONS { out.push_str(&row(name, 27, locale.pick(*text))); }
    out.push_str(&format!("\n{}\n", style("2", more)));
    out
}

pub(super) fn command(name: &str, locale: TuiLocale) -> Option<String> {
    let command = find(name)?;
    let usage: String = command.usage.iter().map(|line| format!("  {line}\n")).collect();
    let also = if command.aliases.is_empty() { String::new() } else {
        let label = locale.pick(["Also", "也可以输入", "也可以輸入", "別名", "다른 이름", "Auch", "También", "Aussi", "Также", "Também", "أيضًا", "Inoltre", "साथ ही", "Juga"]);
        format!("\n{label}: {}\n", command.aliases.join(", "))
    };
    Some(format!("{}\n\n{usage}{also}", locale.pick(command.text)))
}

/// What to say about a command that does not exist.
pub(super) fn unknown(name: &str, locale: TuiLocale) -> String {
    let unknown = locale.fmt([
        "Unknown command '{0}'.", "没有「{0}」这个命令。", "沒有「{0}」這個命令。", "「{0}」というコマンドはありません。", "'{0}' 명령어가 없습니다.",
        "Unbekannter Befehl „{0}“.", "Comando desconocido «{0}».", "Commande inconnue « {0} ».", "Неизвестная команда «{0}».", "Comando desconhecido '{0}'.", "أمر غير معروف '{0}'.", "Comando sconosciuto '{0}'.", "अज्ञात कमांड '{0}'।", "Perintah tidak dikenal '{0}'.",
    ], &[("{0}", name)]);
    let lower = name.to_ascii_lowercase();
    let near = find(&lower).or_else(|| commands().filter(|c| distance(c.name, &lower) <= 2).min_by_key(|c| distance(c.name, &lower)));
    let slash = find_slash_command(&format!("/{lower}"), TERMINAL).filter(|_| find(&lower).is_none());
    let hint = if let Some(slash) = slash {
        locale.fmt([
            "Open `nola` and type {0}.", "请运行 nola，然后输入 {0}。", "請執行 nola，然後輸入 {0}。", "nola を開いて {0} と入力してください。", "nola 를 열고 {0} 를 입력하세요.",
            "Öffne `nola` und gib {0} ein.", "Abre `nola` y escribe {0}.", "Ouvrez `nola` et tapez {0}.", "Откройте `nola` и введите {0}.", "Abra `nola` e digite {0}.", "افتح `nola` واكتب {0}.", "Apri `nola` e digita {0}.", "`nola` खोलें और {0} टाइप करें।", "Buka `nola` dan ketik {0}.",
        ], &[("{0}", slash.name)])
    } else if let Some(command) = near {
        locale.fmt([
            "Did you mean `nola {0}`?", "你要找的是 nola {0} 吗？", "你要找的是 nola {0} 嗎？", "nola {0} のことですか？", "nola {0} 을(를) 찾으셨나요?",
            "Meintest du `nola {0}`?", "¿Querías decir `nola {0}`?", "Vouliez-vous dire `nola {0}` ?", "Возможно, вы имели в виду `nola {0}`?", "Você quis dizer `nola {0}`?", "هل قصدت `nola {0}`؟", "Intendevi `nola {0}`?", "क्या आपका मतलब `nola {0}` था?", "Apakah maksud Anda `nola {0}`?",
        ], &[("{0}", command.name)])
    } else {
        locale.pick([
            "To give Nola a task, run: nola run \"<task>\"", "要交给 Nola 任务，请运行：nola run \"<任务>\"", "要交給 Nola 任務，請執行：nola run \"<任務>\"", "Nola に頼むには：nola run \"<タスク>\"",
            "Nola 에게 작업을 맡기려면: nola run \"<작업>\"", "Für eine Aufgabe: nola run \"<Aufgabe>\"", "Para darle una tarea: nola run \"<tarea>\"",
            "Pour confier une tâche : nola run \"<tâche>\"", "Чтобы дать задачу: nola run \"<задача>\"", "Para passar uma tarefa ao Nola, execute: nola run \"<task>\"", "لإعطاء Nola مهمة، شغّل: nola run \"<task>\"", "Per assegnare un'attività a Nola, esegui: nola run \"<task>\"", "Nola को कार्य देने के लिए, यह चलाएं: nola run \"<task>\"", "Untuk memberi tugas kepada Nola, jalankan: nola run \"<task>\"",
        ]).to_owned()
    };
    let all = locale.pick(["All commands: nola --help", "全部命令：nola --help", "全部命令：nola --help", "すべてのコマンド：nola --help", "모든 명령어: nola --help",
        "Alle Befehle: nola --help", "Todos los comandos: nola --help", "Toutes les commandes : nola --help", "Все команды: nola --help", "Todos os comandos: nola --help", "جميع الأوامر: nola --help", "Tutti i comandi: nola --help", "सभी कमांड: nola --help", "Semua perintah: nola --help"]);
    let gap = if unknown.ends_with('。') { "" } else { " " };
    format!("{unknown}{gap}{hint}\n{all}")
}

/// Letters to add, remove or change to get from one word to the other.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.bytes().enumerate() {
            let next = (corner + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

/// The words that can follow a command, taken from its usage.
fn subcommands(command: &Command) -> Vec<&'static str> {
    let mut words: Vec<&str> = Vec::new();
    for line in command.usage {
        let rest = line.strip_prefix("nola ").and_then(|l| l.strip_prefix(command.name)).unwrap_or("").trim_start();
        let group = rest.strip_prefix(['[', '<']).and_then(|r| r.split_once([']', '>'])).map(|(inner, _)| inner);
        let found: Vec<&str> = match group {
            Some(inner) if inner.contains('|') || rest.starts_with('[') => inner.split('|').map(str::trim).collect(),
            Some(_) => Vec::new(),
            None => rest.split_whitespace().take(1).collect(),
        };
        for word in found.into_iter().filter(|w| !w.is_empty() && w.bytes().all(|c| c.is_ascii_lowercase() || c == b'-') && !w.starts_with('-')) {
            if !words.contains(&word) { words.push(word); }
        }
    }
    words
}

/// A script that completes commands. It comes from the same table as the help.
pub(super) fn completion(shell: &str) -> Option<String> {
    let names = commands().map(|c| c.name).collect::<Vec<_>>().join(" ");
    let flags = OPTIONS.iter().flat_map(|(name, _)| name.split([',', ' '])).filter(|w| w.starts_with('-')).collect::<Vec<_>>().join(" ");
    let nested: Vec<(&str, String)> = commands().map(|c| (c.name, subcommands(c).join(" "))).filter(|(_, words)| !words.is_empty()).collect();
    let cases = |line: &dyn Fn(&str, &str) -> String| nested.iter().map(|(name, words)| line(name, words)).collect::<String>();
    Some(match shell {
        "bash" => format!(
            "_nola() {{\n  local cur=\"${{COMP_WORDS[COMP_CWORD]}}\" words=\"\"\n  COMPREPLY=()\n  if [[ $cur == -* ]]; then words=\"{flags}\"\n  \
             elif [[ $COMP_CWORD -eq 1 ]]; then words=\"{names}\"\n  elif [[ $COMP_CWORD -eq 2 ]]; then\n    case \"${{COMP_WORDS[1]}}\" in\n{}    esac\n  fi\n  \
             [[ -n $words ]] && COMPREPLY=($(compgen -W \"$words\" -- \"$cur\"))\n}}\ncomplete -o default -F _nola nola\n",
            cases(&|name, words| format!("      {name}) words=\"{words}\" ;;\n")),
        ),
        "zsh" => format!(
            "#compdef nola\n_nola() {{\n  if [[ $PREFIX == -* ]]; then compadd -- {flags}\n  elif (( CURRENT == 2 )); then compadd -- {names}\n  \
             elif (( CURRENT == 3 )); then\n    case $words[2] in\n{}      *) _files ;;\n    esac\n  else _files\n  fi\n}}\n\
             if [[ $funcstack[1] == _nola ]]; then _nola \"$@\"; else compdef _nola nola; fi\n",
            cases(&|name, words| format!("      {name}) compadd -- {words} ;;\n")),
        ),
        "fish" => format!(
            "{}{}",
            commands().map(|c| format!("complete -c nola -n __fish_use_subcommand -f -a {} -d '{}'\n", c.name, c.text[0].replace('\'', "\\'"))).collect::<String>(),
            cases(&|name, words| format!("complete -c nola -n '__fish_seen_subcommand_from {name}' -f -a '{words}'\n")),
        ),
        _ => return None,
    })
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Every slash command, defined once.
//!
//! The menus, the help, completion and the check whether a command may run
//! during a reply all come from this table: in Core, in the terminal, in
//! messaging channels, and, through `scripts/generate_command_contract.py`, in
//! the Web, Windows, Apple and Android clients. The script reads this file, so
//! keep one command per row and the text in the order of `Text`.

/// English, zh-Hans, zh-Hant, Japanese, Korean, German, Spanish, French, Russian.
pub type Text = [&'static str; 9];

/// The Web, Windows, Mac, iPhone and Android clients.
pub const APP: u8 = 1;
pub const TERMINAL: u8 = 2;
/// Telegram, Feishu and Weixin.
pub const MESSAGES: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group { Chat, Model, Reply, Project, Experts, Knowledge, Terminal }

impl Group {
    pub const ALL: [Group; 7] = [Group::Chat, Group::Model, Group::Reply, Group::Project, Group::Experts, Group::Knowledge, Group::Terminal];

    /// The name clients receive.
    pub fn id(self) -> &'static str {
        match self {
            Group::Chat => "session",
            Group::Model => "control",
            Group::Reply => "runtime",
            Group::Project => "workspace",
            Group::Experts => "agents",
            Group::Knowledge => "modules",
            Group::Terminal => "terminal",
        }
    }

    pub fn title(self) -> Text {
        match self {
            Group::Chat => ["Conversation", "会话", "對話", "会話", "대화", "Gespräch", "Conversación", "Conversation", "Диалог"],
            Group::Model => ["Model and permissions", "模型与权限", "模型與權限", "モデルと権限", "모델 및 권한", "Modell und Rechte", "Modelo y permisos", "Modèle et autorisations", "Модель и права"],
            Group::Reply => ["While Nola works", "运行中的操作", "執行中的操作", "実行中の操作", "실행 중 작업", "Während Nola arbeitet", "Mientras Nola trabaja", "Pendant que Nola travaille", "Во время работы"],
            Group::Project => ["Project and Git", "项目与 Git", "專案與 Git", "プロジェクトと Git", "프로젝트 및 Git", "Projekt und Git", "Proyecto y Git", "Projet et Git", "Проект и Git"],
            Group::Experts => ["Experts and goals", "专家与目标", "專家與目標", "エキスパートと目標", "전문가 및 목표", "Experten und Ziele", "Expertos y objetivos", "Experts et objectifs", "Эксперты и цели"],
            Group::Knowledge => ["Knowledge and tools", "知识与工具", "知識與工具", "知識とツール", "지식 및 도구", "Wissen und Werkzeuge", "Conocimiento y herramientas", "Connaissances et outils", "Знания и инструменты"],
            Group::Terminal => ["Terminal", "终端", "終端", "ターミナル", "터미널", "Terminal", "Terminal", "Terminal", "Терминал"],
        }
    }
}

/// How much of a command works in one situation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    Never,
    /// Only the command alone, which shows something without changing it.
    Alone,
    Always,
}

impl Extent {
    pub fn covers(self, argument: &str) -> bool {
        self == Extent::Always || (self == Extent::Alone && matches!(argument.trim(), "" | "list"))
    }
}

#[derive(Debug)]
pub struct SlashCommand {
    pub name: &'static str,
    /// Other names that work when typed. Menus show only `name`.
    pub aliases: &'static [&'static str],
    pub group: Group,
    pub places: u8,
    pub text: Text,
    pub during_reply: Extent,
    pub needs_chat: bool,
    /// Whether an app shows a screen of its own instead of asking Core.
    pub opens_screen: Extent,
    /// The words that may follow the name, where the usage does not list them.
    words: &'static [&'static str],
    /// What may follow the name: `<…>` is needed, `[…]` is not. The first row
    /// for a place counts, and a row for every place comes last.
    usage: [(u8, Text); 3],
}

const EVERYWHERE: u8 = APP | TERMINAL | MESSAGES;
const fn same(text: &'static str) -> Text { [text; 9] }
const NOTHING: Text = same("");

const fn command(name: &'static str, group: Group, places: u8, text: Text) -> SlashCommand {
    SlashCommand {
        name, aliases: &[], group, places, text, during_reply: Extent::Never, needs_chat: false,
        opens_screen: Extent::Never, words: &[], usage: [(0, NOTHING), (0, NOTHING), (EVERYWHERE, NOTHING)],
    }
}

impl SlashCommand {
    const fn aliases(mut self, names: &'static [&'static str]) -> Self { self.aliases = names; self }
    const fn during_reply(mut self) -> Self { self.during_reply = Extent::Always; self }
    const fn during_reply_alone(mut self) -> Self { self.during_reply = Extent::Alone; self }
    const fn needs_chat(mut self) -> Self { self.needs_chat = true; self }
    const fn opens_screen(mut self) -> Self { self.opens_screen = Extent::Always; self }
    const fn opens_screen_alone(mut self) -> Self { self.opens_screen = Extent::Alone; self }
    const fn words(mut self, words: &'static [&'static str]) -> Self { self.words = words; self }
    const fn takes(mut self, usage: Text) -> Self { self.usage[2] = (EVERYWHERE, usage); self }
    const fn takes_in(mut self, place: u8, usage: Text) -> Self {
        let free = if self.usage[0].0 == 0 { 0 } else { 1 };
        self.usage[free] = (place, usage);
        self
    }

    pub fn answers_to(&self, name: &str) -> bool { self.name == name || self.aliases.contains(&name) }

    /// Whether what was typed so far can become this command.
    pub fn starts_with(&self, typed: &str) -> bool {
        self.name.starts_with(typed) || self.aliases.iter().any(|name| name.starts_with(typed))
    }

    /// What may follow the name in one place, or nothing.
    pub fn arguments(&self, place: u8) -> Text {
        self.usage.iter().find(|(places, _)| places & place != 0).map_or(NOTHING, |(_, text)| *text)
    }

    pub fn takes_arguments(&self, place: u8) -> bool { !self.arguments(place)[0].is_empty() }

    /// The fixed words that may follow the name: `on` and `off`, but not `<id>`.
    pub fn choices(&self, place: u8) -> Vec<&'static str> {
        if !self.words.is_empty() { return self.words.to_vec(); }
        let usage = self.arguments(place)[0].trim_matches(['[', ']']);
        let mut depth = 0;
        let options: Vec<&str> = usage.split(|c| {
            depth += i32::from(c == '<') - i32::from(c == '>');
            c == '|' && depth == 0
        }).filter_map(|option| option.split_whitespace().next()).collect();
        if options.len() == 1 && !options[0].starts_with('-') { return Vec::new(); }
        options.into_iter().filter(|word| !word.starts_with('<')).collect()
    }
}

/// The commands of one place, in the order of its menu.
pub fn slash_commands(place: u8) -> impl Iterator<Item = &'static SlashCommand> {
    SLASH_COMMANDS.iter().filter(move |command| command.places & place != 0)
}

/// The command that a typed name means in one place.
pub fn find_slash_command(name: &str, place: u8) -> Option<&'static SlashCommand> {
    slash_commands(place).find(|command| command.answers_to(name))
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    command("/new", Group::Chat, APP | TERMINAL | MESSAGES, ["Start a fresh conversation", "开启新会话", "開啟新工作階段", "新しい会話を開始", "새 대화 시작", "Neue Sitzung starten", "Iniciar nueva conversación", "Démarrer une nouvelle session", "Начать новую сессию"]).aliases(&["/clear"]),
    command("/resume", Group::Chat, TERMINAL | MESSAGES, ["Go back to an earlier conversation", "回到以前的会话", "回到以前的對話", "以前の会話に戻る", "이전 대화로 돌아가기", "Zu einem früheren Gespräch zurückkehren", "Volver a una conversación anterior", "Revenir à une conversation précédente", "Вернуться к прошлому диалогу"]).aliases(&["/sessions", "/use"]).during_reply().takes(same("[id]")).words(&["latest"]),
    command("/continue", Group::Chat, APP | TERMINAL, ["Continue the current session", "继续当前会话", "繼續目前工作階段", "現在のセッションを続行", "현재 세션 계속하기", "Aktuelle Sitzung fortsetzen", "Continuar la sesión actual", "Continuer la session en cours", "Продолжить текущую сессию"]).takes(["[note]", "[补充说明]", "[補充說明]", "[補足]", "[메모]", "[Hinweis]", "[nota]", "[note]", "[примечание]"]),
    command("/fork", Group::Chat, APP | TERMINAL, ["Copy this conversation and go on in the copy", "复制当前会话，在副本里继续", "複製目前對話，在副本裡繼續", "この会話をコピーして続ける", "이 대화를 복사하여 사본에서 계속", "Gespräch kopieren und in der Kopie weiterarbeiten", "Copiar la conversación y seguir en la copia", "Copier la conversation et continuer dans la copie", "Скопировать диалог и продолжить в копии"]).needs_chat().takes(["[title]", "[标题]", "[標題]", "[タイトル]", "[제목]", "[Titel]", "[título]", "[titre]", "[название]"]),
    command("/rename", Group::Chat, APP | TERMINAL, ["Rename this conversation", "重命名当前会话", "重新命名目前對話", "この会話の名前を変更", "이 대화의 이름 변경", "Dieses Gespräch umbenennen", "Cambiar el nombre de la conversación", "Renommer cette conversation", "Переименовать этот диалог"]).during_reply().needs_chat().takes(["<title>", "<标题>", "<標題>", "<タイトル>", "<제목>", "<Titel>", "<título>", "<titre>", "<название>"]),
    command("/archive", Group::Chat, APP | TERMINAL, ["Archive this conversation", "归档当前会话", "封存目前對話", "この会話をアーカイブ", "이 대화 보관", "Dieses Gespräch archivieren", "Archivar esta conversación", "Archiver cette conversation", "Архивировать этот диалог"]).needs_chat(),
    command("/btw", Group::Chat, APP | TERMINAL, ["Ask a side question without changing this conversation", "临时提问，不打断当前任务，也不写入会话", "臨時提問，不打斷目前工作，也不寫入對話", "会話に残さず、作業を中断せずに質問する", "작업을 중단하거나 대화에 남기지 않고 질문하기", "Eine Zwischenfrage stellen, ohne den Chat zu ändern", "Haz una pregunta aparte sin modificar la conversación", "Poser une question en aparté sans modifier la conversation", "Задать вопрос отдельно, не меняя беседу"]).during_reply().needs_chat().takes(["<question>", "<问题>", "<問題>", "<質問>", "<질문>", "<Frage>", "<pregunta>", "<question>", "<вопрос>"]),
    command("/compact", Group::Chat, APP | TERMINAL | MESSAGES, ["Compact model context while preserving full history", "压缩模型上下文，同时保留完整历史", "壓縮模型上下文並保留完整歷史", "履歴を保持してコンテキストを圧縮", "전체 기록을 유지하며 컨텍스트 압축", "Kontext komprimieren (Verlauf bleibt erhalten)", "Compactar contexto conservando historial", "Compacter le contexte en gardant l'historique", "Сжать контекст с сохранением истории"]).needs_chat(),
    command("/search", Group::Chat, APP, ["Search messages in the current conversation", "搜索当前会话中的消息", "搜尋目前對話中的訊息", "現在の会話内のメッセージを検索", "현재 대화에서 메시지 검색", "Nachrichten im aktuellen Gespräch suchen", "Buscar mensajes en la conversación actual", "Rechercher des messages dans la conversation", "Поиск сообщений в текущем диалоге"]).during_reply().opens_screen().takes(["[query]", "[关键词]", "[關鍵字]", "[検索語]", "[검색어]", "[Suchbegriff]", "[consulta]", "[recherche]", "[запрос]"]),
    command("/history", Group::Chat, MESSAGES, ["Show the latest messages of this conversation", "查看当前会话最近的消息", "檢視目前對話最近的訊息", "この会話の最近のメッセージを表示", "이 대화의 최근 메시지 보기", "Letzte Nachrichten dieses Gesprächs anzeigen", "Ver los últimos mensajes de esta conversación", "Voir les derniers messages de cette conversation", "Показать последние сообщения этого диалога"]).during_reply().takes(same("[1–30]")),
    command("/status", Group::Chat, APP | TERMINAL | MESSAGES, ["Show the conversation, model, permissions and status", "查看会话、模型、权限与状态", "檢視對話、模型、權限與狀態", "会話、モデル、権限、状態を表示", "대화, 모델, 권한 및 상태 보기", "Unterhaltung, Modell, Berechtigungen und Status anzeigen", "Ver conversación, modelo, permisos y estado", "Voir la conversation, le modèle, les autorisations et l’état", "Показать диалог, модель, разрешения и состояние"]).aliases(&["/config"]).during_reply(),
    command("/help", Group::Chat, APP | TERMINAL | MESSAGES, ["Show all slash commands", "查看所有斜杠命令", "查看所有斜線命令", "全スラッシュコマンドを表示", "모든 슬래시 명령어 보기", "Alle Slash-Befehle anzeigen", "Mostrar todos los comandos", "Afficher toutes les commandes", "Показать все команды"]).aliases(&["/commands", "/command", "/cmd"]).during_reply(),

    command("/model", Group::Model, APP | TERMINAL | MESSAGES, ["Choose a model and reasoning effort", "选择模型和思考强度", "選擇模型和思考強度", "モデルと思考強度を選択", "모델 및 추론 강도 선택", "Modell und Denktiefe wählen", "Elegir modelo e intensidad de razonamiento", "Choisir le modèle et l’intensité de réflexion", "Выбрать модель и глубину рассуждения"]).during_reply().opens_screen_alone().takes(["[id] [effort]", "[模型 ID] [推理强度]", "[模型 ID] [推理強度]", "[モデル ID] [推論強度]", "[모델 ID] [추론 강도]", "[ID] [Denkaufwand]", "[id] [esfuerzo]", "[ID] [effort]", "[идентификатор] [уровень]"]).takes_in(MESSAGES, ["[id]", "[模型 ID]", "[模型 ID]", "[モデル ID]", "[모델 ID]", "[ID]", "[id]", "[ID]", "[идентификатор]"]),
    command("/thinking", Group::Model, APP | TERMINAL, ["View or change reasoning effort", "查看或调整推理强度", "檢視或調整推理強度", "推論の強度を表示・変更", "추론 강도 확인 및 변경", "Denkaufwand anzeigen oder ändern", "Ver o cambiar el esfuerzo de razonamiento", "Voir ou régler l’effort de raisonnement", "Посмотреть или изменить глубину рассуждений"]).during_reply().needs_chat().takes(["[effort]", "[推理强度]", "[推理強度]", "[推論強度]", "[추론 강도]", "[Denkaufwand]", "[esfuerzo]", "[effort]", "[уровень]"]).words(&["auto", "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]),
    command("/permissions", Group::Model, APP | TERMINAL, ["Inspect or change permission mode and approvals", "查看或修改权限模式与审批设置", "檢視或修改權限模式與核准設定", "権限モードと承認設定を確認・変更", "권한 모드 및 승인 설정 확인/변경", "Berechtigungsmodus und Freigaben verwalten", "Ver o cambiar modo de permisos y aprobaciones", "Voir ou modifier les permissions et approbations", "Просмотр и настройка прав и подтверждений"]).aliases(&["/allow"]).during_reply_alone().opens_screen_alone().takes(["[profile]", "[权限模式]", "[權限模式]", "[権限モード]", "[권한 모드]", "[Berechtigungsprofil]", "[perfil]", "[profil]", "[профиль]"]).words(&["workspace_auto", "cautious", "allow_all"]),
    command("/plan", Group::Model, APP | TERMINAL, ["Toggle, inspect, or approve Plan Mode", "开关、查看或批准计划模式", "開關、檢視或核准計畫模式", "プランモードの切替・確認・承認", "플랜 모드 전환, 확인 또는 승인", "Planmodus umschalten, prüfen oder freigeben", "Alternar, ver o aprobar el Modo Plan", "Basculer, voir ou approuver le Mode Plan", "Переключить, открыть или утвердить план"]).during_reply().opens_screen_alone().takes(["[on | off | show | approve | <task>]", "[on | off | show | approve | <任务>]", "[on | off | show | approve | <任務>]", "[on | off | show | approve | <タスク>]", "[on | off | show | approve | <작업>]", "[on | off | show | approve | <Aufgabe>]", "[on | off | show | approve | <tarea>]", "[on | off | show | approve | <tâche>]", "[on | off | show | approve | <задача>]"]),
    command("/lang", Group::Model, TERMINAL | MESSAGES, ["Change the language", "切换语言", "切換語言", "言語を切り替える", "언어 변경", "Sprache wechseln", "Cambiar el idioma", "Changer de langue", "Сменить язык"]).aliases(&["/language"]).during_reply().takes(["[code]", "[语言代码]", "[語言代碼]", "[言語コード]", "[언어 코드]", "[Sprachcode]", "[código]", "[code]", "[код]"]).words(&["en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru"]),

    command("/guide", Group::Reply, APP | TERMINAL, ["Add instructions for the next step of this reply", "为当前回复补充指令，下一步生效", "為目前回覆補充指令，下一步生效", "この応答の次のステップに指示を追加", "현재 응답의 다음 단계에 지침 추가", "Hinweise für den nächsten Schritt hinzufügen", "Añadir instrucciones para el próximo paso de la respuesta", "Ajouter une consigne pour la suite de cette réponse", "Добавить указания для следующего шага ответа"]).during_reply().takes(["<instruction>", "<指令>", "<指令>", "<指示>", "<지시>", "<Anweisung>", "<instrucción>", "<instruction>", "<указание>"]),
    command("/now", Group::Reply, APP | TERMINAL, ["Send text or the first queued message, interrupting any reply", "立即发送指定消息或队首消息，会中断当前回复", "立即傳送指定訊息或佇列首則訊息，會中斷目前回覆", "応答を中断し、指定した本文か先頭の待機メッセージを送信", "답변을 중단하고 지정한 내용이나 첫 대기 메시지 전송", "Antwort unterbrechen und Text oder erste wartende Nachricht senden", "Interrumpir y enviar texto o el primer mensaje de la cola", "Interrompre et envoyer le texte ou le premier message en attente", "Прервать ответ и отправить текст или первое сообщение из очереди"]).during_reply().takes(["[message]", "[消息]", "[訊息]", "[メッセージ]", "[메시지]", "[Nachricht]", "[mensaje]", "[message]", "[сообщение]"]),
    command("/stop", Group::Reply, APP | TERMINAL, ["Stop the current reply", "停止当前回复", "停止目前回覆", "現在の応答を停止", "현재 응답 중지", "Aktuelle Antwort stoppen", "Detener la respuesta actual", "Arrêter la réponse en cours", "Остановить текущий ответ"]).during_reply().opens_screen().takes_in(TERMINAL, same("[id]")),
    command("/tasks", Group::Reply, APP | TERMINAL, ["Show background tasks in this conversation", "查看本会话的后台任务", "檢視此對話的背景任務", "この会話のバックグラウンドタスクを表示", "이 대화의 백그라운드 작업 보기", "Hintergrundaufgaben der Unterhaltung anzeigen", "Ver las tareas en segundo plano de la conversación", "Voir les tâches de fond de la conversation", "Показать фоновые задачи диалога"]).aliases(&["/jobs"]).during_reply().needs_chat().takes_in(TERMINAL, same("[<id> | wait <id> | stop <id> | merge <id> | diff <id> | continue <id> <text> | discard <id>]")),
    command("/questions", Group::Reply, TERMINAL, ["Inspect pending user questions", "查看待回答提问", "查看待回答提問", "未回答の質問を確認", "대기 중인 질문 확인", "Offene Rückfragen prüfen", "Ver preguntas pendientes", "Voir les questions en attente", "Просмотр ожидающих вопросов"]).during_reply(),

    command("/review", Group::Project, APP | TERMINAL, ["Review code changes and list real problems", "审查代码改动，列出真实问题", "審查程式碼變更，列出真實問題", "コードの変更をレビューして問題点を挙げる", "코드 변경을 검토하고 실제 문제를 나열", "Codeänderungen prüfen und echte Probleme nennen", "Revisar cambios de código y listar problemas reales", "Relire les modifications et lister les vrais problèmes", "Проверить изменения кода и перечислить проблемы"]).takes(["[base <branch> | commit <id> | <focus>]", "[base <分支> | commit <提交> | <审查重点>]", "[base <分支> | commit <提交> | <審查重點>]", "[base <ブランチ> | commit <ID> | <観点>]", "[base <브랜치> | commit <ID> | <중점>]", "[base <Branch> | commit <ID> | <Schwerpunkt>]", "[base <rama> | commit <id> | <enfoque>]", "[base <branche> | commit <id> | <priorité>]", "[base <ветка> | commit <id> | <акцент>]"]),
    command("/init", Group::Project, APP | TERMINAL, ["Write an AGENTS.md for this project", "为这个项目编写 AGENTS.md", "為這個專案撰寫 AGENTS.md", "このプロジェクトの AGENTS.md を作成", "이 프로젝트의 AGENTS.md 작성", "AGENTS.md für dieses Projekt schreiben", "Escribir un AGENTS.md para este proyecto", "Écrire un AGENTS.md pour ce projet", "Написать AGENTS.md для этого проекта"]),
    command("/diff", Group::Project, APP | TERMINAL, ["Show git status and diff summary", "查看 Git 变更状态与差异", "查看 Git 變更狀態與差異", "Gitステータスと差分サマリーを表示", "Git 상태 및 diff 요약 보기", "Git-Status und Diff anzeigen", "Ver estado y resumen diff de Git", "Afficher l'état et le diff Git", "Показать git status и diff"]).during_reply().takes(same("[--staged]")).words(&["--staged", "--cached"]),
    command("/checkpoints", Group::Project, APP | TERMINAL, ["List checkpoints of the project, or save one", "查看项目检查点，或保存一个新的", "檢視專案檢查點，或儲存一個新的", "プロジェクトのチェックポイントを表示・保存", "프로젝트 체크포인트 보기 또는 저장", "Prüfpunkte des Projekts anzeigen oder speichern", "Ver los puntos de control del proyecto o guardar uno", "Voir les points de contrôle du projet ou en créer un", "Показать точки восстановления проекта или сохранить новую"]).aliases(&["/checkpoint"]).during_reply_alone().needs_chat().takes(["[name]", "[名称]", "[名稱]", "[名前]", "[이름]", "[Name]", "[nombre]", "[nom]", "[название]"]),
    command("/undo", Group::Project, TERMINAL, ["Undo last workspace checkpoint changes", "撤销上次检查点修改", "復原上次檢查點修改", "直前のチェックポイント変更を元に戻す", "마지막 체크포인트 변경 실행 취소", "Letzte Prüfpunkt-Änderung rückgängig", "Deshacer cambios del último punto de control", "Annuler les modifications du dernier point", "Отменить изменения последней точки"]),
    command("/redo", Group::Project, TERMINAL, ["Redo undone workspace checkpoint changes", "重做已撤销的检查点修改", "重做已復原的檢查點修改", "取り消したチェックポイント変更をやり直す", "취소한 체크포인트 변경 다시 실행", "Änderung wiederherstellen", "Rehacer cambios deshechos", "Rétablir les modifications annulées", "Повторить отменённые изменения"]),
    command("/worktree", Group::Project, TERMINAL, ["Manage and integrate Git worktrees", "管理与集成 Git worktree", "管理與整合 Git worktree", "Git worktreeの管理と統合", "Git worktree 관리 및 통합", "Git-Worktrees verwalten & integrieren", "Gestionar e integrar Git worktrees", "Gérer et intégrer les Git worktrees", "Управление Git worktree"]).during_reply_alone().takes(same("[create <path> [branch] | remove <path> | integrate <path>]")),
    command("/workspace", Group::Project, MESSAGES, ["Show or change the project folder", "查看或切换项目目录", "檢視或切換專案目錄", "プロジェクトフォルダーを表示・変更", "프로젝트 폴더 보기 또는 변경", "Projektordner anzeigen oder wechseln", "Ver o cambiar la carpeta del proyecto", "Voir ou changer le dossier du projet", "Показать или сменить папку проекта"]).takes(["[path]", "[路径]", "[路徑]", "[パス]", "[경로]", "[Pfad]", "[ruta]", "[chemin]", "[путь]"]),

    command("/experts", Group::Experts, APP | TERMINAL, ["Choose an expert for this conversation", "为本会话选择专家", "為此對話選擇專家", "この会話のエキスパートを選択", "이 대화의 전문가 선택", "Experten für dieses Gespräch wählen", "Elegir un experto para esta conversación", "Choisir un expert pour cette conversation", "Выбрать эксперта для этого диалога"]).aliases(&["/agent"]).during_reply_alone().opens_screen_alone().takes(["[<name> | clear]", "[<名称> | clear]", "[<名稱> | clear]", "[<名前> | clear]", "[<이름> | clear]", "[<Name> | clear]", "[<nombre> | clear]", "[<nom> | clear]", "[<имя> | clear]"]),
    command("/delegate", Group::Experts, TERMINAL, ["Delegate a background task directly to an @expert", "直接向 @专家 委派后台子智能体任务", "直接向 @專家 委派背景子智慧體任務", "@エキスパートにバックグラウンドタスクを委任", "@전문가에게 백그라운드 작업 직접 위임", "Hintergrundaufgabe an @Experten delegieren", "Delegar tarea en segundo plano a un @experto", "Déléguer une tâche en arrière-plan à @expert", "Делегировать фоновую задачу @эксперту"]).during_reply().takes(same("<@expert> <task>")),
    command("/rooms", Group::Experts, APP | TERMINAL, ["Show the rooms in which experts work together", "查看专家协作房间", "檢視專家協作房間", "エキスパートの共同ルームを表示", "전문가 협업 방 보기", "Räume zeigen, in denen Experten zusammenarbeiten", "Ver las salas donde colaboran los expertos", "Voir les salles où les experts travaillent ensemble", "Показать комнаты совместной работы экспертов"]).aliases(&["/room"]).during_reply().takes_in(TERMINAL, same("[<id> <message>]")),
    command("/goal", Group::Experts, APP | TERMINAL | MESSAGES, ["Set a goal, or see the goals so far", "设定目标，或查看已有目标", "設定目標，或檢視已有目標", "目標を設定、または一覧を表示", "목표 설정 또는 목록 보기", "Ein Ziel setzen oder die Ziele ansehen", "Fijar un objetivo o ver los actuales", "Fixer un objectif ou voir ceux en cours", "Поставить цель или посмотреть текущие"]).aliases(&["/goals"]).during_reply().opens_screen().takes(["[objective]", "[目标]", "[目標]", "[目標]", "[목표]", "[Ziel]", "[objetivo]", "[objectif]", "[цель]"]).takes_in(TERMINAL, same("[<objective> | run <id> | pause <id> | cancel <id> | status <id>]")).takes_in(MESSAGES, NOTHING),
    command("/sidebar", Group::Experts, TERMINAL, ["Toggle right Mission Control sidebar (Ctrl+B)", "开关右侧任务与委派边栏（Ctrl+B）", "開關右側任務與委派邊欄（Ctrl+B）", "右側タスク・委任サイドバー切替（Ctrl+B）", "오른쪽 작업 및 위임 사이드바 전환 (Ctrl+B)", "Rechte Aufgaben-Seitenleiste umschalten (Ctrl+B)", "Alternar barra lateral de tareas (Ctrl+B)", "Afficher/masquer le panneau latéral (Ctrl+B)", "Показать/скрыть боковую панель (Ctrl+B)"]).during_reply().takes(same("[on | off]")),
    command("/focus", Group::Experts, TERMINAL, ["Focus main session or a subagent task (Ctrl+J/P)", "聚焦主会话或指定子智能体（Ctrl+J/P）", "聚焦主工作階段或指定子智慧體（Ctrl+J/P）", "メインまたはサブエージェントにフォーカス（Ctrl+J/P）", "메인 세션 또는 서브에이전트 포커스 (Ctrl+J/P)", "Fokus auf Haupt- oder Subagent (Ctrl+J/P)", "Enfocar sesión principal o subagente (Ctrl+J/P)", "Cibler la session ou un sous-agent (Ctrl+J/P)", "Фокус на сессию или субагента (Ctrl+J/P)"]).during_reply().takes(same("[main | <id>]")),

    command("/resources", Group::Knowledge, APP, ["Open workspace files, memory, and context resources", "打开工作区文件、记忆与上下文资源", "開啟工作區檔案、記憶與上下文資源", "ワークスペース・メモリ・リソースを開く", "워크스페이스 파일, 메모리 및 리소스 열기", "Workspace-Dateien, Speicher und Ressourcen öffnen", "Abrir archivos, memoria y recursos del espacio", "Ouvrir les fichiers, la mémoire et les ressources", "Открыть файлы, память и ресурсы"]).during_reply().opens_screen(),
    command("/sources", Group::Knowledge, APP | TERMINAL, ["List configured data sources", "列出已配置的数据源", "列出已設定的資料來源", "設定済みのデータソースを一覧表示", "구성된 데이터 소스 보기", "Konfigurierte Datenquellen anzeigen", "Ver las fuentes de datos configuradas", "Lister les sources de données configurées", "Показать настроенные источники данных"]).during_reply().takes_in(TERMINAL, same("[add <name> <dir|file|url> <path> | index <id> | search <words> | enable <id> | disable <id>]")),
    command("/mcp", Group::Knowledge, APP | TERMINAL | MESSAGES, ["List MCP servers", "查看 MCP 服务", "檢視 MCP 服務", "MCP サーバーを一覧表示", "MCP 서버 목록 보기", "MCP-Server anzeigen", "Ver servidores MCP", "Lister les serveurs MCP", "Показать серверы MCP"]).during_reply().takes_in(TERMINAL, same("[tools [id] | auth <id>]")),
    command("/memory", Group::Knowledge, APP | TERMINAL | MESSAGES, ["List, search or save memories", "查看、搜索或保存记忆", "檢視、搜尋或儲存記憶", "記憶の一覧・検索・保存", "기억 보기, 검색 또는 저장", "Erinnerungen anzeigen, suchen oder speichern", "Ver, buscar o guardar recuerdos", "Voir, chercher ou enregistrer des souvenirs", "Просмотр, поиск и сохранение памяти"]).during_reply().takes(["[<words> | save <text>]", "[<关键词> | save <内容>]", "[<關鍵字> | save <內容>]", "[<検索語> | save <本文>]", "[<검색어> | save <내용>]", "[<Suchbegriff> | save <Text>]", "[<palabras> | save <texto>]", "[<mots> | save <texte>]", "[<слова> | save <текст>]"]).takes_in(MESSAGES, ["[query]", "[关键词]", "[關鍵字]", "[検索語]", "[검색어]", "[Suchbegriff]", "[consulta]", "[recherche]", "[запрос]"]),
    command("/skills", Group::Knowledge, APP | TERMINAL | MESSAGES, ["List available skills", "查看可用技能列表", "查看可用技能列表", "利用可能なスキル一覧", "사용 가능한 스킬 목록", "Verfügbare Skills auflisten", "Listar habilidades disponibles", "Lister les compétences disponibles", "Список доступных навыков"]).during_reply(),
    command("/tools", Group::Knowledge, APP | TERMINAL | MESSAGES, ["Inspect registered tools", "查看已注册工具", "查看已註冊工具", "登録済みツールを確認", "등록된 도구 확인", "Registrierte Werkzeuge prüfen", "Ver herramientas registradas", "Inspecter les outils enregistrés", "Просмотр доступных инструментов"]).during_reply().takes(["[query]", "[关键词]", "[關鍵字]", "[検索語]", "[검색어]", "[Suchbegriff]", "[consulta]", "[recherche]", "[запрос]"]),

    command("/attach", Group::Terminal, TERMINAL, ["Attach local file or image", "附加本地文件或图片", "附加本機檔案或圖片", "ローカルファイルや画像を添付", "로컬 파일 또는 이미지 첨부", "Lokale Datei oder Bild anhängen", "Adjuntar archivo o imagen local", "Joindre un fichier ou une image", "Прикрепить локальный файл или изображение"]).takes(same("[<path> | list | clear]")),
    command("/paste", Group::Terminal, TERMINAL, ["Attach image or text from clipboard", "粘贴剪贴板图片或文本", "貼上剪貼簿圖片或文字", "クリップボードの画像やテキストを添付", "클립보드 이미지 또는 텍스트 붙여넣기", "Bild/Text aus Zwischenablage einfügen", "Pegar imagen o texto del portapapeles", "Coller image ou texte du presse-papiers", "Вставить изображение или текст из буфера"]),
    command("/copy", Group::Terminal, TERMINAL, ["Copy latest assistant reply to clipboard (OSC 52)", "复制最新助手回复到剪贴板（OSC 52）", "複製最新助手回覆到剪貼簿（OSC 52）", "最新の回答をクリップボードにコピー（OSC 52）", "최신 어시스턴트 답변을 클립보드에 복사 (OSC 52)", "Letzte Antwort in Zwischenablage kopieren (OSC 52)", "Copiar última respuesta al portapapeles (OSC 52)", "Copier la dernière réponse (OSC 52)", "Скопировать последний ответ в буфер (OSC 52)"]).during_reply(),
    command("/edit", Group::Terminal, TERMINAL, ["Change a message you sent and ask again", "修改已发送的消息并重新提问", "修改已傳送的訊息並重新提問", "送信したメッセージを直して聞き直す", "보낸 메시지를 고쳐 다시 묻기", "Eine gesendete Nachricht ändern und neu fragen", "Cambiar un mensaje enviado y volver a preguntar", "Modifier un message envoyé et redemander", "Изменить отправленное сообщение и спросить снова"]).takes(same("[seq]")),
    command("/export", Group::Terminal, TERMINAL, ["Export as text (.txt) or Markdown (.md)", "导出会话为文本（.txt）或 Markdown（.md）", "匯出對話為文字（.txt）或 Markdown（.md）", "テキスト（.txt）または Markdown（.md）で書き出す", "텍스트(.txt) 또는 Markdown(.md)으로 내보내기", "Als Text (.txt) oder Markdown (.md) exportieren", "Exportar a texto (.txt) o Markdown (.md)", "Exporter en texte (.txt) ou Markdown (.md)", "Экспорт в текст (.txt) или Markdown (.md)"]).takes(same("[path]")),
    command("/verbose", Group::Terminal, TERMINAL, ["Toggle full reasoning & detailed tool arguments", "开关完整思考过程与工具详情", "開關完整思考過程與工具詳情", "詳細な思考過程とツール引数の表示切替", "전체 사고 과정 및 도구 상세 표시 전환", "Ausführliches Denken & Tool-Details umschalten", "Alternar razonamiento y detalles de herramientas", "Afficher/masquer la réflexion détaillée", "Подробный вывод мышления и инструментов"]).during_reply().takes(same("[on | off]")),
    command("/mouse", Group::Terminal, TERMINAL, ["Toggle mouse capture on/off for native text selection", "开关鼠标捕获以便终端原生选中复制", "開關滑鼠擷取以便終端原生選取複製", "ネイティブ選択のためマウス捕捉を切替", "기본 텍스트 선택을 위해 마우스 캡처 전환", "Maus-Erfassung für Textauswahl umschalten", "Alternar captura de ratón para seleccionar texto", "Activer/désactiver la capture souris", "Вкл/выкл захват мыши для выделения текста"]).during_reply().takes(same("[on | off]")),
    command("/exit", Group::Terminal, TERMINAL, ["Leave Nola", "退出 Nola", "離開 Nola", "Nola を終了", "Nola 종료", "Nola beenden", "Salir de Nola", "Quitter Nola", "Выйти из Nola"]).aliases(&["/quit"]).during_reply(),
];

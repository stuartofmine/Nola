// SPDX-License-Identifier: AGPL-3.0-only
//! Command copy in TuiLocale order.

pub(super) const BUSY: [&str; 9] = [
    "Wait for the current reply to finish before using this command.",
    "请等当前回复结束后再执行这条命令。",
    "請等目前回覆結束後再執行這個指令。",
    "応答が完了してからこのコマンドを実行してください。",
    "현재 응답이 끝난 후 이 명령을 실행하세요.",
    "Warte mit diesem Befehl, bis die aktuelle Antwort fertig ist.",
    "Espera a que termine la respuesta antes de usar este comando.",
    "Attendez la fin de la réponse avant d’utiliser cette commande.",
    "Дождитесь окончания ответа перед выполнением команды.",
];

pub(super) const USAGE_BTW: [&str; 9] = [
    "/btw <question>",
    "/btw <问题>",
    "/btw <問題>",
    "/btw <質問>",
    "/btw <질문>",
    "/btw <Frage>",
    "/btw <pregunta>",
    "/btw <question>",
    "/btw <вопрос>",
];

pub(super) const USAGE: [&str; 9] = [
    "Usage",
    "用法",
    "用法",
    "使い方",
    "사용법",
    "Verwendung",
    "Uso",
    "Utilisation",
    "Использование",
];

pub(super) const SELECT_CONVERSATION: [&str; 9] = [
    "Select a conversation first.",
    "请先选择会话。",
    "請先選取對話。",
    "先に会話を選択してください。",
    "먼저 대화를 선택하세요.",
    "Wähle zuerst eine Unterhaltung aus.",
    "Selecciona una conversación primero.",
    "Sélectionnez d’abord une conversation.",
    "Сначала выберите диалог.",
];

pub(super) const GUIDED: [&str; 9] = [
    "Guidance queued for the next step.",
    "已收到补充指令，将在下一步使用。",
    "已收到補充指令，將在下一步使用。",
    "次のステップで使用する指示を受け付けました。",
    "다음 단계에서 사용할 지침을 받았습니다.",
    "Der Hinweis wurde für den nächsten Schritt vorgemerkt.",
    "Se ha recibido la instrucción para el paso siguiente.",
    "La consigne a été reçue pour l’étape suivante.",
    "Указание принято для следующего шага.",
];

pub(super) const GUIDE_CLOSED: [&str; 9] = [
    "This turn can’t accept guidance right now. Try again later.",
    "当前回复暂时无法接收补充指令，请稍后重试。",
    "目前回覆暫時無法接收補充指令，請稍後再試。",
    "現在は追加の指示を受け付けられません。後でもう一度お試しください。",
    "지금은 추가 지침을 받을 수 없습니다. 잠시 후 다시 시도하세요.",
    "Dieser Durchlauf kann gerade keine Hinweise annehmen. Versuche es später erneut.",
    "Esta respuesta no admite instrucciones adicionales ahora. Inténtalo más tarde.",
    "Cette réponse ne peut pas recevoir de consignes pour le moment. Réessayez plus tard.",
    "Сейчас нельзя добавить указания к этому ответу. Повторите попытку позже.",
];

pub(super) const GUIDE_FULL: [&str; 9] = [
    "The guidance queue is full. Shorten the instruction or try again later.",
    "待处理的补充指令已达上限，请缩短内容或稍后再试。",
    "待處理的補充指令已達上限，請縮短內容或稍後再試。",
    "追加指示の上限です。短くするか、後でお試しください。",
    "추가 지침 대기열이 가득 찼습니다. 내용을 줄이거나 나중에 다시 시도하세요.",
    "Die Warteschlange ist voll. Kürze den Hinweis oder versuche es später erneut.",
    "La cola está llena. Acorta la instrucción o vuelve a intentarlo más tarde.",
    "La file est pleine. Raccourcissez la consigne ou réessayez plus tard.",
    "Очередь заполнена. Сократите указание или повторите попытку позже.",
];

pub(super) const CONTINUE: [&str; 9] = [
    "Continue from where you left off.",
    "请从刚才停下的地方继续。",
    "請從剛才停下的地方繼續。",
    "前回の続きから進めてください。",
    "중단한 부분부터 계속해 주세요.",
    "Fahre dort fort, wo du aufgehört hast.",
    "Continúa desde donde lo dejaste.",
    "Reprenez là où vous vous étiez arrêté.",
    "Продолжите с того места, где остановились.",
];

pub(super) const CONTINUE_WITH: [&str; 9] = [
    "Continue with these instructions.",
    "请继续，补充要求如下。",
    "請繼續，補充要求如下。",
    "次の指示に従って続けてください。",
    "다음 지침에 따라 계속해 주세요.",
    "Fahre mit den folgenden Anweisungen fort.",
    "Continúa con estas instrucciones.",
    "Continuez en suivant ces instructions.",
    "Продолжите с учётом следующих указаний.",
];

pub(super) const PLAN_APPROVED: [&str; 9] = [
    "The plan is approved. Please proceed with implementation.",
    "计划已批准，请开始执行。",
    "計畫已核准，請開始執行。",
    "計画を承認しました。実装を進めてください。",
    "계획이 승인되었습니다. 구현을 진행하세요.",
    "Der Plan ist genehmigt. Bitte setze ihn um.",
    "El plan está aprobado. Procede con la implementación.",
    "Le plan est approuvé. Passez à la mise en œuvre.",
    "План одобрен. Приступите к реализации.",
];

pub(super) const INVALID: [&str; 9] = [
    "Unknown command. Use /help to see commands or // to send text starting with a slash.",
    "未知指令。输入 /help 查看可用指令，或用 // 发送以斜杠开头的文字。",
    "未知指令。輸入 /help 檢視可用指令，或用 // 傳送以斜線開頭的文字。",
    "不明なコマンドです。/help で一覧を表示するか、// でスラッシュから始まる文を送信できます。",
    "알 수 없는 명령입니다. /help 로 명령을 확인하거나 // 로 슬래시로 시작하는 글을 보내세요.",
    "Unbekannter Befehl. /help zeigt alle Befehle. Mit // sendest du Text mit führendem Schrägstrich.",
    "Comando desconocido. Usa /help para ver los comandos o // para enviar texto que comienza con una barra.",
    "Commande inconnue. Utilisez /help pour voir les commandes ou // pour envoyer du texte commençant par une barre oblique.",
    "Неизвестная команда. Введите /help для списка команд или // для отправки текста с косой чертой в начале.",
];

pub(super) const DESC_STATUS: [&str; 9] = [
    "Show the conversation, model, permissions and status",
    "查看会话、模型、权限与状态",
    "檢視對話、模型、權限與狀態",
    "会話、モデル、権限、状態を表示",
    "대화, 모델, 권한 및 상태 보기",
    "Unterhaltung, Modell, Berechtigungen und Status anzeigen",
    "Ver conversación, modelo, permisos y estado",
    "Voir la conversation, le modèle, les autorisations et l’état",
    "Показать диалог, модель, разрешения и состояние",
];

pub(super) const DESC_CLEAR: [&str; 9] = [
    "Start a new conversation and keep this history",
    "开启新会话，保留当前历史",
    "開啟新對話，保留目前記錄",
    "履歴を残して新しい会話を開始",
    "기록을 유지하고 새 대화 시작",
    "Neue Unterhaltung starten und Verlauf behalten",
    "Iniciar una conversación sin borrar el historial",
    "Démarrer une conversation en conservant l’historique",
    "Начать новый диалог с сохранением истории",
];

pub(super) const DESC_CONFIG: [&str; 9] = [
    "Show conversation settings and workspace",
    "查看会话配置与工作区",
    "檢視對話設定與工作區",
    "会話の設定とワークスペースを表示",
    "대화 설정 및 작업 공간 보기",
    "Einstellungen und Arbeitsbereich anzeigen",
    "Ver ajustes y espacio de trabajo",
    "Voir les réglages et l’espace de travail",
    "Показать настройки диалога и рабочую область",
];

pub(super) const DESC_THINKING: [&str; 9] = [
    "View or change reasoning effort",
    "查看或调整推理强度",
    "檢視或調整推理強度",
    "推論の強度を表示・変更",
    "추론 강도 확인 및 변경",
    "Denkaufwand anzeigen oder ändern",
    "Ver o cambiar el esfuerzo de razonamiento",
    "Voir ou régler l’effort de raisonnement",
    "Посмотреть или изменить глубину рассуждений",
];

pub(super) const DESC_STOP: [&str; 9] = [
    "Stop the current reply",
    "停止当前回复",
    "停止目前回覆",
    "現在の応答を停止",
    "현재 응답 중지",
    "Aktuelle Antwort stoppen",
    "Detener la respuesta actual",
    "Arrêter la réponse en cours",
    "Остановить текущий ответ",
];

pub(super) const DESC_GUIDE: [&str; 9] = [
    "Add instructions for the next step of this reply",
    "为当前回复补充指令，下一步生效",
    "為目前回覆補充指令，下一步生效",
    "この応答の次のステップに指示を追加",
    "현재 응답의 다음 단계에 지침 추가",
    "Hinweise für den nächsten Schritt hinzufügen",
    "Añadir instrucciones para el próximo paso de la respuesta",
    "Ajouter une consigne pour la suite de cette réponse",
    "Добавить указания для следующего шага ответа",
];

pub(super) const DESC_TASKS: [&str; 9] = [
    "Show background tasks in this conversation",
    "查看本会话的后台任务",
    "檢視此對話的背景任務",
    "この会話のバックグラウンドタスクを表示",
    "이 대화의 백그라운드 작업 보기",
    "Hintergrundaufgaben der Unterhaltung anzeigen",
    "Ver las tareas en segundo plano de la conversación",
    "Voir les tâches de fond de la conversation",
    "Показать фоновые задачи диалога",
];

pub(super) const DESC_SOURCES: [&str; 9] = [
    "List configured data sources",
    "列出已配置的数据源",
    "列出已設定的資料來源",
    "設定済みのデータソースを一覧表示",
    "구성된 데이터 소스 보기",
    "Konfigurierte Datenquellen anzeigen",
    "Ver las fuentes de datos configuradas",
    "Lister les sources de données configurées",
    "Показать настроенные источники данных",
];

pub(super) const DESC_MCP: [&str; 9] = [
    "List MCP servers",
    "查看 MCP 服务",
    "檢視 MCP 服務",
    "MCP サーバーを一覧表示",
    "MCP 서버 목록 보기",
    "MCP-Server anzeigen",
    "Ver servidores MCP",
    "Lister les serveurs MCP",
    "Показать серверы MCP",
];

pub(super) const DESC_MEMORY: [&str; 9] = [
    "List or search long-term memory",
    "查看或搜索长期记忆",
    "檢視或搜尋長期記憶",
    "長期記憶を表示・検索",
    "장기 기억 확인 및 검색",
    "Langzeitgedächtnis anzeigen oder durchsuchen",
    "Ver o buscar en la memoria a largo plazo",
    "Afficher ou rechercher dans la mémoire à long terme",
    "Просмотреть долгосрочную память или найти запись",
];

pub(super) const DESC_COMMAND: [&str; 9] = [
    "Open the command palette",
    "打开命令面板",
    "開啟指令面板",
    "コマンドパレットを開く",
    "명령 팔레트 열기",
    "Befehlspalette öffnen",
    "Abrir la paleta de comandos",
    "Ouvrir la palette de commandes",
    "Открыть палитру команд",
];

pub(super) const CONVERSATION: [&str; 9] = [
    "Conversation",
    "会话",
    "對話",
    "会話",
    "대화",
    "Unterhaltung",
    "Conversación",
    "Conversation",
    "Диалог",
];

pub(super) const STATUS: [&str; 9] = [
    "Status",
    "状态",
    "狀態",
    "状態",
    "상태",
    "Status",
    "Estado",
    "État",
    "Состояние",
];

pub(super) const MODEL: [&str; 9] = [
    "Model",
    "模型",
    "模型",
    "モデル",
    "모델",
    "Modell",
    "Modelo",
    "Modèle",
    "Модель",
];

pub(super) const REASONING: [&str; 9] = [
    "Reasoning effort",
    "推理强度",
    "推理強度",
    "推論の強度",
    "추론 강도",
    "Denkaufwand",
    "Esfuerzo de razonamiento",
    "Effort de raisonnement",
    "Глубина рассуждений",
];

pub(super) const PERMISSION: [&str; 9] = [
    "Permission mode",
    "权限模式",
    "權限模式",
    "権限モード",
    "권한 모드",
    "Berechtigungsmodus",
    "Modo de permisos",
    "Mode d’autorisation",
    "Режим разрешений",
];

pub(super) const PLAN: [&str; 9] = [
    "Plan mode",
    "计划模式",
    "計畫模式",
    "計画モード",
    "계획 모드",
    "Planungsmodus",
    "Modo de planificación",
    "Mode plan",
    "Режим планирования",
];

pub(super) const EVENTS: [&str; 9] = [
    "Latest event number",
    "最新事件编号",
    "最新事件編號",
    "最新のイベント番号",
    "마지막 이벤트 번호",
    "Letzte Ereignisnummer",
    "Último número de evento",
    "Dernier numéro d’événement",
    "Номер последнего события",
];

pub(super) const WORKSPACE: [&str; 9] = [
    "Workspace",
    "工作区",
    "工作區",
    "ワークスペース",
    "작업 공간",
    "Arbeitsbereich",
    "Espacio de trabajo",
    "Espace de travail",
    "Рабочая область",
];

pub(super) const NEW: [&str; 9] = [
    "New conversation",
    "新会话",
    "新對話",
    "新しい会話",
    "새 대화",
    "Neue Unterhaltung",
    "Nueva conversación",
    "Nouvelle conversation",
    "Новый диалог",
];

pub(super) const DEFAULT: [&str; 9] = [
    "Default",
    "默认",
    "預設",
    "既定",
    "기본값",
    "Standard",
    "Predeterminado",
    "Par défaut",
    "По умолчанию",
];

pub(super) const ON: [&str; 9] = [
    "On",
    "已开启",
    "已開啟",
    "オン",
    "켜짐",
    "Ein",
    "Activado",
    "Activé",
    "Включено",
];

pub(super) const OFF: [&str; 9] = [
    "Off",
    "已关闭",
    "已關閉",
    "オフ",
    "꺼짐",
    "Aus",
    "Desactivado",
    "Désactivé",
    "Отключено",
];

pub(super) const IDLE: [&str; 9] = [
    "Idle",
    "空闲",
    "閒置",
    "待機中",
    "대기 중",
    "Inaktiv",
    "En espera",
    "Au repos",
    "Ожидание",
];

pub(super) const RUNNING: [&str; 9] = [
    "Replying",
    "回复中",
    "回覆中",
    "応答中",
    "응답 중",
    "Antwort läuft",
    "Respondiendo",
    "Réponse en cours",
    "Идёт ответ",
];

pub(super) const WAITING: [&str; 9] = [
    "Waiting for input",
    "等待确认",
    "等待確認",
    "入力待ち",
    "입력 대기 중",
    "Wartet auf Eingabe",
    "Esperando respuesta",
    "En attente de saisie",
    "Ожидание ввода",
];

pub(super) const CANCELLING: [&str; 9] = [
    "Stopping",
    "正在停止",
    "正在停止",
    "停止中",
    "중지 중",
    "Wird gestoppt",
    "Deteniendo",
    "Arrêt en cours",
    "Остановка",
];

pub(super) const FAILED: [&str; 9] = [
    "Failed",
    "失败",
    "失敗",
    "失敗",
    "실패",
    "Fehlgeschlagen",
    "Error",
    "Échec",
    "Ошибка",
];

pub(super) const COMPACTED: [&str; 9] = [
    "Context compacted.",
    "已压缩上下文。",
    "已壓縮上下文。",
    "コンテキストを圧縮しました。",
    "컨텍스트를 압축했습니다.",
    "Kontext komprimiert.",
    "Contexto compactado.",
    "Contexte compacté.",
    "Контекст сжат.",
];

pub(super) const NO_PLAN: [&str; 9] = [
    "No saved plan in this conversation.",
    "此会话暂无已保存的计划。",
    "此對話尚無已儲存的計畫。",
    "この会話には保存済みの計画がありません。",
    "저장된 계획이 없습니다.",
    "Kein gespeicherter Plan für diese Unterhaltung.",
    "No hay planes guardados en esta conversación.",
    "Aucun plan enregistré dans cette conversation.",
    "В диалоге нет сохранённого плана.",
];

pub(super) const EXPERTS: [&str; 9] = [
    "Selected experts",
    "已选专家",
    "已選專家",
    "選択中のエキスパート",
    "선택한 전문가",
    "Ausgewählte Experten",
    "Expertos seleccionados",
    "Experts sélectionnés",
    "Выбранные эксперты",
];

pub(super) const NO_EXPERTS: [&str; 9] = [
    "No custom experts yet.",
    "暂无自定义专家。",
    "尚無自訂專家。",
    "カスタムエキスパートはありません。",
    "사용자 지정 전문가가 없습니다.",
    "Noch keine eigenen Experten.",
    "Todavía no hay expertos personalizados.",
    "Aucun expert personnalisé.",
    "Нет своих экспертов.",
];

pub(super) const NO_EXPERT: [&str; 9] = [
    "Expert not found. Use /experts to see available experts.",
    "未找到该专家，请用 /experts 查看可用专家。",
    "找不到該專家，請用 /experts 檢視可用專家。",
    "見つかりません。/experts で一覧を確認してください。",
    "전문가를 찾을 수 없습니다. /experts 로 목록을 확인하세요.",
    "Experte nicht gefunden. /experts zeigt die verfügbaren Experten.",
    "No se encontró al experto. Usa /experts para ver la lista.",
    "Expert introuvable. Utilisez /experts pour voir la liste.",
    "Эксперт не найден. Список доступен по /experts.",
];

pub(super) const NO_TASKS: [&str; 9] = [
    "No background tasks in this conversation.",
    "此会话暂无后台任务。",
    "此對話尚無背景任務。",
    "この会話にはバックグラウンドタスクがありません。",
    "대화에 백그라운드 작업이 없습니다.",
    "Keine Hintergrundaufgaben in dieser Unterhaltung.",
    "No hay tareas en segundo plano en esta conversación.",
    "Aucune tâche de fond dans cette conversation.",
    "В диалоге нет фоновых задач.",
];

pub(super) const NO_GOALS: [&str; 9] = [
    "No autonomous goals yet.",
    "暂无自主目标。",
    "尚無自主目標。",
    "自律目標はありません。",
    "자율 목표가 없습니다.",
    "Keine autonomen Ziele.",
    "No hay objetivos autónomos.",
    "Aucun objectif autonome.",
    "Нет автономных целей.",
];

pub(super) const NO_ROOMS: [&str; 9] = [
    "No collaboration rooms yet.",
    "暂无协作房间。",
    "尚無協作房間。",
    "共同作業ルームはありません。",
    "협업 방이 없습니다.",
    "Noch keine Arbeitsräume.",
    "No hay salas de colaboración.",
    "Aucun salon de collaboration.",
    "Нет комнат для совместной работы.",
];

pub(super) const NO_SOURCES: [&str; 9] = [
    "No data sources configured.",
    "暂无数据源。",
    "尚無資料來源。",
    "データソースが設定されていません。",
    "설정된 데이터 소스가 없습니다.",
    "Keine Datenquellen eingerichtet.",
    "No hay fuentes de datos configuradas.",
    "Aucune source de données configurée.",
    "Источники данных не настроены.",
];

pub(super) const NO_MCP: [&str; 9] = [
    "No MCP servers configured.",
    "暂无 MCP 服务。",
    "尚無 MCP 服務。",
    "MCP サーバーが設定されていません。",
    "설정된 MCP 서버가 없습니다.",
    "Keine MCP-Server eingerichtet.",
    "No hay servidores MCP configurados.",
    "Aucun serveur MCP configuré.",
    "Серверы MCP не настроены.",
];

pub(super) const NO_MEMORY: [&str; 9] = [
    "No matching memory entries.",
    "没有匹配的长期记忆。",
    "沒有符合的長期記憶。",
    "一致する記憶はありません。",
    "일치하는 장기 기억이 없습니다.",
    "Keine passenden Erinnerungen.",
    "No hay recuerdos coincidentes.",
    "Aucun souvenir correspondant.",
    "Нет подходящих записей памяти.",
];

pub(super) const NO_SKILLS: [&str; 9] = [
    "No skills available.",
    "暂无可用技能。",
    "尚無可用技能。",
    "利用可能なスキルはありません。",
    "사용 가능한 스킬이 없습니다.",
    "Keine Fähigkeiten verfügbar.",
    "No hay habilidades disponibles.",
    "Aucune compétence disponible.",
    "Нет доступных навыков.",
];

pub(super) const NO_TOOLS: [&str; 9] = [
    "No matching tools.",
    "没有匹配的工具。",
    "沒有符合的工具。",
    "一致するツールはありません。",
    "일치하는 도구가 없습니다.",
    "Keine passenden Werkzeuge.",
    "No hay herramientas coincidentes.",
    "Aucun outil correspondant.",
    "Нет подходящих инструментов.",
];

pub(super) const NO_HISTORY: [&str; 9] = [
    "No events in this conversation yet.",
    "此会话暂无事件。",
    "此對話尚無事件。",
    "この会話にイベントはありません。",
    "이 대화에 이벤트가 없습니다.",
    "Noch keine Ereignisse in dieser Unterhaltung.",
    "No hay eventos en esta conversación.",
    "Aucun événement dans cette conversation.",
    "Событий в этом диалоге пока нет.",
];

pub(super) const NO_CHECKPOINTS: [&str; 9] = [
    "No checkpoints in this workspace.",
    "此工作区暂无检查点。",
    "此工作區尚無檢查點。",
    "このワークスペースにチェックポイントはありません。",
    "작업 공간에 체크포인트가 없습니다.",
    "Keine Prüfpunkte in diesem Arbeitsbereich.",
    "No hay puntos de control en este espacio de trabajo.",
    "Aucun point de contrôle dans cet espace de travail.",
    "В рабочей области нет точек восстановления.",
];

pub(super) const CHECKPOINT: [&str; 9] = [
    "Checkpoint",
    "检查点",
    "檢查點",
    "チェックポイント",
    "체크포인트",
    "Prüfpunkt",
    "Punto de control",
    "Point de contrôle",
    "Точка восстановления",
];

pub(super) const CLEAN: [&str; 9] = [
    "Working tree clean.",
    "工作区没有改动。",
    "工作區沒有變更。",
    "作業ツリーに変更はありません。",
    "작업 트리에 변경 사항이 없습니다.",
    "Arbeitsverzeichnis unverändert.",
    "El árbol de trabajo está limpio.",
    "Aucune modification locale.",
    "Рабочая копия без изменений.",
];

pub(super) const NO_WORKSPACE: [&str; 9] = [
    "The conversation workspace is unavailable. Select a folder again.",
    "会话工作区不可用，请重新选择目录。",
    "對話工作區無法使用，請重新選擇目錄。",
    "会話のワークスペースを使用できません。フォルダを選び直してください。",
    "대화 작업 공간을 사용할 수 없습니다. 폴더를 다시 선택하세요.",
    "Der Arbeitsbereich ist nicht verfügbar. Wähle den Ordner erneut aus.",
    "El espacio de trabajo no está disponible. Vuelve a elegir una carpeta.",
    "L’espace de travail est indisponible. Sélectionnez un nouveau dossier.",
    "Рабочая область недоступна. Выберите папку заново.",
];

pub(super) const GIT_ERROR: [&str; 9] = [
    "Could not read Git changes in this workspace.",
    "无法读取此工作区的 Git 变更。",
    "無法讀取此工作區的 Git 變更。",
    "Git の変更を読み取れませんでした。",
    "작업 공간의 Git 변경 사항을 읽지 못했습니다.",
    "Git-Änderungen konnten nicht gelesen werden.",
    "No se pudieron leer los cambios de Git.",
    "Impossible de lire les modifications Git.",
    "Не удалось прочитать изменения Git.",
];

pub(super) const TRUNCATED: [&str; 9] = [
    "Only part of the result is shown.",
    "内容较长，仅显示部分结果。",
    "內容較長，只顯示部分結果。",
    "結果の一部のみ表示しています。",
    "결과의 일부만 표시됩니다.",
    "Nur ein Teil des Ergebnisses wird angezeigt.",
    "Solo se muestra parte del resultado.",
    "Seule une partie du résultat est affichée.",
    "Показана только часть результата.",
];

pub(super) const USAGE_CONTINUE: [&str; 9] = [
    "/continue [note]",
    "/continue [补充说明]",
    "/continue [補充說明]",
    "/continue [補足]",
    "/continue [메모]",
    "/continue [Hinweis]",
    "/continue [nota]",
    "/continue [note]",
    "/continue [примечание]",
];

pub(super) const USAGE_SEARCH: [&str; 9] = [
    "/search [query]",
    "/search [关键词]",
    "/search [關鍵字]",
    "/search [検索語]",
    "/search [검색어]",
    "/search [Suchbegriff]",
    "/search [consulta]",
    "/search [recherche]",
    "/search [запрос]",
];

pub(super) const USAGE_MEMORY: [&str; 9] = [
    "/memory [query]",
    "/memory [关键词]",
    "/memory [關鍵字]",
    "/memory [検索語]",
    "/memory [검색어]",
    "/memory [Suchbegriff]",
    "/memory [consulta]",
    "/memory [recherche]",
    "/memory [запрос]",
];

pub(super) const USAGE_TOOLS: [&str; 9] = [
    "/tools [query]",
    "/tools [关键词]",
    "/tools [關鍵字]",
    "/tools [検索語]",
    "/tools [검색어]",
    "/tools [Suchbegriff]",
    "/tools [consulta]",
    "/tools [recherche]",
    "/tools [запрос]",
];

pub(super) const USAGE_MODEL: [&str; 9] = [
    "/model [id] [effort]",
    "/model [模型 ID] [推理强度]",
    "/model [模型 ID] [推理強度]",
    "/model [モデル ID] [推論強度]",
    "/model [모델 ID] [추론 강도]",
    "/model [ID] [Denkaufwand]",
    "/model [id] [esfuerzo]",
    "/model [ID] [effort]",
    "/model [идентификатор] [уровень]",
];

pub(super) const USAGE_THINKING: [&str; 9] = [
    "/thinking [effort]",
    "/thinking [推理强度]",
    "/thinking [推理強度]",
    "/thinking [推論強度]",
    "/thinking [추론 강도]",
    "/thinking [Denkaufwand]",
    "/thinking [esfuerzo]",
    "/thinking [effort]",
    "/thinking [уровень]",
];

pub(super) const USAGE_ALLOW: [&str; 9] = [
    "/allow [profile]",
    "/allow [权限模式]",
    "/allow [權限模式]",
    "/allow [権限モード]",
    "/allow [권한 모드]",
    "/allow [Berechtigungsprofil]",
    "/allow [perfil]",
    "/allow [profil]",
    "/allow [профиль]",
];

pub(super) const USAGE_NOW: [&str; 9] = [
    "/now [message]",
    "/now [消息]",
    "/now [訊息]",
    "/now [メッセージ]",
    "/now [메시지]",
    "/now [Nachricht]",
    "/now [mensaje]",
    "/now [message]",
    "/now [сообщение]",
];

pub(super) const USAGE_GUIDE: [&str; 9] = [
    "/guide <instruction>",
    "/guide <指令>",
    "/guide <指令>",
    "/guide <指示>",
    "/guide <지시>",
    "/guide <Anweisung>",
    "/guide <instrucción>",
    "/guide <instruction>",
    "/guide <указание>",
];

pub(super) const USAGE_GOAL: [&str; 9] = [
    "/goal [objective]",
    "/goal [目标]",
    "/goal [目標]",
    "/goal [目標]",
    "/goal [목표]",
    "/goal [Ziel]",
    "/goal [objetivo]",
    "/goal [objectif]",
    "/goal [цель]",
];

pub(super) const USAGE_AGENT: [&str; 9] = [
    "/agent [name, ID or clear]",
    "/agent [名字、ID 或 clear]",
    "/agent [名稱、ID 或 clear]",
    "/agent [名前、ID または clear]",
    "/agent [이름, ID 또는 clear]",
    "/agent [Name, ID oder clear]",
    "/agent [nombre, ID o clear]",
    "/agent [nom, ID ou clear]",
    "/agent [имя, ID или clear]",
];

pub(super) const PAUSED: [&str; 9] = [
    "Paused",
    "已暂停",
    "已暫停",
    "一時停止中",
    "일시 정지됨",
    "Pausiert",
    "En pausa",
    "En pause",
    "Приостановлено",
];

pub(super) const PENDING: [&str; 9] = [
    "Queued",
    "等待执行",
    "等待執行",
    "待機中",
    "대기 중",
    "In Warteschlange",
    "En cola",
    "En attente",
    "В очереди",
];

pub(super) const SCHEDULED: [&str; 9] = [
    "Scheduled",
    "已安排",
    "已排程",
    "予定済み",
    "예약됨",
    "Geplant",
    "Programado",
    "Planifié",
    "Запланировано",
];

pub(super) const TIMED_OUT: [&str; 9] = [
    "Timed out",
    "已超时",
    "已逾時",
    "タイムアウト",
    "시간 초과",
    "Zeitüberschreitung",
    "Tiempo agotado",
    "Délai dépassé",
    "Время истекло",
];

pub(super) const DRAFT: [&str; 9] = [
    "Draft",
    "草稿",
    "草稿",
    "下書き",
    "초안",
    "Entwurf",
    "Borrador",
    "Brouillon",
    "Черновик",
];

pub(super) const APPROVED: [&str; 9] = [
    "Approved",
    "已批准",
    "已核准",
    "承認済み",
    "승인됨",
    "Genehmigt",
    "Aprobado",
    "Approuvé",
    "Одобрено",
];

pub(super) const MANUAL: [&str; 9] = [
    "On demand",
    "按需启用",
    "按需啟用",
    "必要時",
    "필요 시",
    "Bei Bedarf",
    "Bajo demanda",
    "À la demande",
    "По запросу",
];

pub(super) const OPTIONS: [&str; 9] = [
    "Options",
    "可选值",
    "可選值",
    "選択肢",
    "옵션",
    "Optionen",
    "Opciones",
    "Options",
    "Варианты",
];

pub(super) const READ_ERROR: [&str; 9] = [
    "Could not load the data. Try again.",
    "读取失败，请重试。",
    "讀取失敗，請再試一次。",
    "読み込めませんでした。もう一度お試しください。",
    "데이터를 불러오지 못했습니다. 다시 시도하세요.",
    "Die Daten konnten nicht geladen werden. Versuchen Sie es erneut.",
    "No se pudieron cargar los datos. Inténtalo de nuevo.",
    "Impossible de charger les données. Réessayez.",
    "Не удалось загрузить данные. Повторите попытку.",
];

pub(super) const AMBIGUOUS_EXPERT: [&str; 9] = [
    "Cannot select that expert. Use /experts to find an available ID.",
    "无法选择该专家，请用 /experts 查看可用专家并输入 ID。",
    "無法選取該專家，請用 /experts 檢視可用專家並輸入 ID。",
    "選択できません。/experts で利用できる ID を確認してください。",
    "선택할 수 없습니다. /experts에서 사용 가능한 ID를 확인하세요.",
    "Auswahl nicht möglich. Mit /experts finden Sie eine verfügbare ID.",
    "No se pudo seleccionar ese experto. Usa /experts para ver los ID disponibles.",
    "Sélection impossible. Utilisez /experts pour trouver un ID disponible.",
    "Не удалось выбрать эксперта. Найдите доступный ID с помощью /experts.",
];

pub(super) const NO_SELECTION: [&str; 9] = [
    "None selected",
    "未选择",
    "未選取",
    "未選択",
    "선택 안 함",
    "Keine Auswahl",
    "Sin selección",
    "Aucune sélection",
    "Не выбран",
];

pub(super) const COMPACT_FAILED: [&str; 9] = [
    "Compaction failed. Try again later.",
    "压缩失败，请稍后重试。",
    "壓縮失敗，請稍後再試。",
    "圧縮できませんでした。後でもう一度お試しください。",
    "압축하지 못했습니다. 나중에 다시 시도하세요.",
    "Komprimierung fehlgeschlagen. Versuchen Sie es später erneut.",
    "No se pudo compactar. Vuelve a intentarlo más tarde.",
    "Échec de la compression. Réessayez plus tard.",
    "Не удалось сжать контекст. Попробуйте позже.",
];

pub(super) const NOT_COMPACTED: [&str; 9] = [
    "There is no context to compact yet.",
    "当前没有需要压缩的上下文。",
    "目前沒有需要壓縮的上下文。",
    "圧縮が必要なコンテキストはありません。",
    "현재 압축할 컨텍스트가 없습니다.",
    "Derzeit gibt es keinen zu komprimierenden Kontext.",
    "Aún no hay contexto que compactar.",
    "Aucun contexte à compresser pour le moment.",
    "Пока нет контекста для сжатия.",
];

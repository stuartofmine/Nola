// SPDX-License-Identifier: AGPL-3.0-only
//! Command copy in TuiLocale order.

pub(super) const BUSY: [&str; 14] = [
    "Wait for the current reply to finish before using this command.",
    "请等当前回复结束后再执行这条命令。",
    "請等目前回覆結束後再執行這個指令。",
    "応答が完了してからこのコマンドを実行してください。",
    "현재 응답이 끝난 후 이 명령을 실행하세요.",
    "Warte mit diesem Befehl, bis die aktuelle Antwort fertig ist.",
    "Espera a que termine la respuesta antes de usar este comando.",
    "Attendez la fin de la réponse avant d’utiliser cette commande.",
    "Дождитесь окончания ответа перед выполнением команды.", "Aguarde a resposta atual terminar antes de usar este comando.", "انتظر انتهاء الرد الحالي قبل استخدام هذا الأمر.", "Attendi il completamento della risposta corrente prima di usare questo comando.", "इस कमांड का उपयोग करने से पहले वर्तमान उत्तर पूरा होने की प्रतीक्षा करें।", "Tunggu hingga balasan saat ini selesai sebelum menggunakan perintah ini.",
];

pub(super) const USAGE: [&str; 14] = [
    "Usage",
    "用法",
    "用法",
    "使い方",
    "사용법",
    "Verwendung",
    "Uso",
    "Utilisation",
    "Использование", "Uso", "الاستخدام", "Utilizzo", "उपयोग", "Penggunaan",
];

pub(super) const SELECT_CONVERSATION: [&str; 14] = [
    "Select a conversation first.",
    "请先选择会话。",
    "請先選取對話。",
    "先に会話を選択してください。",
    "먼저 대화를 선택하세요.",
    "Wähle zuerst eine Unterhaltung aus.",
    "Selecciona una conversación primero.",
    "Sélectionnez d’abord une conversation.",
    "Сначала выберите диалог.", "Selecione uma conversa primeiro.", "اختر محادثة أولاً.", "Seleziona prima una conversazione.", "पहले कोई वार्तालाप चुनें।", "Pilih percakapan terlebih dahulu.",
];

pub(super) const GUIDED: [&str; 14] = [
    "Guidance queued for the next step.",
    "已收到补充指令，将在下一步使用。",
    "已收到補充指令，將在下一步使用。",
    "次のステップで使用する指示を受け付けました。",
    "다음 단계에서 사용할 지침을 받았습니다.",
    "Der Hinweis wurde für den nächsten Schritt vorgemerkt.",
    "Se ha recibido la instrucción para el paso siguiente.",
    "La consigne a été reçue pour l’étape suivante.",
    "Указание принято для следующего шага.", "Orientação colocada na fila para a próxima etapa.", "تم وضع التوجيه في قائمة الانتظار للخطوة التالية.", "Indicazione messa in coda per il passaggio successivo.", "अगले चरण के लिए मार्गदर्शन कतार में जोड़ा गया।", "Panduan diantrekan untuk langkah berikutnya.",
];

pub(super) const GUIDE_CLOSED: [&str; 14] = [
    "This turn can’t accept guidance right now. Try again later.",
    "当前回复暂时无法接收补充指令，请稍后重试。",
    "目前回覆暫時無法接收補充指令，請稍後再試。",
    "現在は追加の指示を受け付けられません。後でもう一度お試しください。",
    "지금은 추가 지침을 받을 수 없습니다. 잠시 후 다시 시도하세요.",
    "Dieser Durchlauf kann gerade keine Hinweise annehmen. Versuche es später erneut.",
    "Esta respuesta no admite instrucciones adicionales ahora. Inténtalo más tarde.",
    "Cette réponse ne peut pas recevoir de consignes pour le moment. Réessayez plus tard.",
    "Сейчас нельзя добавить указания к этому ответу. Повторите попытку позже.", "Este turno não pode aceitar orientações agora. Tente novamente mais tarde.", "لا يمكن لهذه الجولة قبول التوجيه الآن. حاول مرة أخرى لاحقًا.", "Questo turno non può accettare indicazioni al momento. Riprova più tardi.", "यह टर्न अभी मार्गदर्शन स्वीकार नहीं कर सकता। बाद में फिर प्रयास करें।", "Giliran ini tidak dapat menerima arahan saat ini. Coba lagi nanti.",
];

pub(super) const GUIDE_FULL: [&str; 14] = [
    "The guidance queue is full. Shorten the instruction or try again later.",
    "待处理的补充指令已达上限，请缩短内容或稍后再试。",
    "待處理的補充指令已達上限，請縮短內容或稍後再試。",
    "追加指示の上限です。短くするか、後でお試しください。",
    "추가 지침 대기열이 가득 찼습니다. 내용을 줄이거나 나중에 다시 시도하세요.",
    "Die Warteschlange ist voll. Kürze den Hinweis oder versuche es später erneut.",
    "La cola está llena. Acorta la instrucción o vuelve a intentarlo más tarde.",
    "La file est pleine. Raccourcissez la consigne ou réessayez plus tard.",
    "Очередь заполнена. Сократите указание или повторите попытку позже.", "A fila de orientações está cheia. Encurte a instrução ou tente novamente mais tarde.", "قائمة انتظار التوجيه ممتلئة. اختصر التعليمات أو حاول لاحقًا.", "La coda delle indicazioni è piena. Abbrevia l'istruzione o riprova più tardi.", "निर्देश कतार भरी हुई है। निर्देश छोटा करें या बाद में पुनः प्रयास करें।", "Antrean panduan penuh. Persingkat instruksi atau coba lagi nanti.",
];

pub(super) const CONTINUE: [&str; 14] = [
    "Continue from where you left off.",
    "请从刚才停下的地方继续。",
    "請從剛才停下的地方繼續。",
    "前回の続きから進めてください。",
    "중단한 부분부터 계속해 주세요.",
    "Fahre dort fort, wo du aufgehört hast.",
    "Continúa desde donde lo dejaste.",
    "Reprenez là où vous vous étiez arrêté.",
    "Продолжите с того места, где остановились.", "Continue de onde parou.", "تابع من حيث توقفت.", "Riprendi da dove avevi interrotto.", "जहाँ छोड़ा था वहाँ से जारी रखें।", "Lanjutkan dari tempat terakhir Anda berhenti.",
];

pub(super) const CONTINUE_WITH: [&str; 14] = [
    "Continue with these instructions.",
    "请继续，补充要求如下。",
    "請繼續，補充要求如下。",
    "次の指示に従って続けてください。",
    "다음 지침에 따라 계속해 주세요.",
    "Fahre mit den folgenden Anweisungen fort.",
    "Continúa con estas instrucciones.",
    "Continuez en suivant ces instructions.",
    "Продолжите с учётом следующих указаний.", "Continuar com estas instruções.", "تابع بهذه التعليمات.", "Continua con queste istruzioni.", "इन निर्देशों के साथ जारी रखें।", "Lanjutkan dengan instruksi ini.",
];

pub(super) const PLAN_APPROVED: [&str; 14] = [
    "The plan is approved. Please proceed with implementation.",
    "计划已批准，请开始执行。",
    "計畫已核准，請開始執行。",
    "計画を承認しました。実装を進めてください。",
    "계획이 승인되었습니다. 구현을 진행하세요.",
    "Der Plan ist genehmigt. Bitte setze ihn um.",
    "El plan está aprobado. Procede con la implementación.",
    "Le plan est approuvé. Passez à la mise en œuvre.",
    "План одобрен. Приступите к реализации.", "O plano foi aprovado. Prossiga com a implementação.", "تمت الموافقة على الخطة. يرجى المتابعة بالتنفيذ.", "Il piano è approvato. Procedi pure con l'implementazione.", "योजना स्वीकृत हो गई है। कृपया कार्यान्वयन के साथ आगे बढ़ें।", "Rencana disetujui. Silakan lanjutkan dengan implementasi.",
];

pub(super) const INVALID: [&str; 14] = [
    "Unknown command. Use /help to see commands or // to send text starting with a slash.",
    "未知指令。输入 /help 查看可用指令，或用 // 发送以斜杠开头的文字。",
    "未知指令。輸入 /help 檢視可用指令，或用 // 傳送以斜線開頭的文字。",
    "不明なコマンドです。/help で一覧を表示するか、// でスラッシュから始まる文を送信できます。",
    "알 수 없는 명령입니다. /help 로 명령을 확인하거나 // 로 슬래시로 시작하는 글을 보내세요.",
    "Unbekannter Befehl. /help zeigt alle Befehle. Mit // sendest du Text mit führendem Schrägstrich.",
    "Comando desconocido. Usa /help para ver los comandos o // para enviar texto que comienza con una barra.",
    "Commande inconnue. Utilisez /help pour voir les commandes ou // pour envoyer du texte commençant par une barre oblique.",
    "Неизвестная команда. Введите /help для списка команд или // для отправки текста с косой чертой в начале.", "Comando desconhecido. Use /help para ver os comandos ou // para enviar um texto iniciado por barra.", "أمر غير معروف. استخدم /help لعرض الأوامر أو // لإرسال نص يبدأ بشرطة مائلة.", "Comando sconosciuto. Usa /help per vedere i comandi oppure // per inviare un testo che inizia con una barra.", "अज्ञात कमांड। कमांड देखने के लिए /help या स्लैश से शुरू होने वाला टेक्स्ट भेजने के लिए // उपयोग करें।", "Perintah tidak dikenal. Gunakan /help untuk melihat perintah atau // untuk mengirim teks yang diawali garis miring.",
];

pub(super) const CONVERSATION: [&str; 14] = [
    "Conversation",
    "会话",
    "對話",
    "会話",
    "대화",
    "Unterhaltung",
    "Conversación",
    "Conversation",
    "Диалог", "Conversa", "المحادثة", "Conversazione", "बातचीत", "Percakapan",
];

pub(super) const STATUS: [&str; 14] = [
    "Status",
    "状态",
    "狀態",
    "状態",
    "상태",
    "Status",
    "Estado",
    "État",
    "Состояние", "Status", "الحالة", "Stato", "स्थिति", "Status",
];

pub(super) const MODEL: [&str; 14] = [
    "Model",
    "模型",
    "模型",
    "モデル",
    "모델",
    "Modell",
    "Modelo",
    "Modèle",
    "Модель", "Modelo", "النموذج", "Modello", "मॉडल", "Model",
];

pub(super) const REASONING: [&str; 14] = [
    "Reasoning effort",
    "推理强度",
    "推理強度",
    "推論の強度",
    "추론 강도",
    "Denkaufwand",
    "Esfuerzo de razonamiento",
    "Effort de raisonnement",
    "Глубина рассуждений", "Esforço de raciocínio", "جهد الاستدلال", "Impegno di ragionamento", "तर्क प्रयास", "Tingkat penalaran",
];

pub(super) const PERMISSION: [&str; 14] = [
    "Permission mode",
    "权限模式",
    "權限模式",
    "権限モード",
    "권한 모드",
    "Berechtigungsmodus",
    "Modo de permisos",
    "Mode d’autorisation",
    "Режим разрешений", "Modo de permissão", "وضع الأذونات", "Modalità permessi", "अनुमति मोड", "Mode izin",
];

pub(super) const PLAN: [&str; 14] = [
    "Plan mode",
    "计划模式",
    "計畫模式",
    "計画モード",
    "계획 모드",
    "Planungsmodus",
    "Modo de planificación",
    "Mode plan",
    "Режим планирования", "Modo plano", "وضع التخطيط", "Modalità piano", "प्लान मोड", "Mode rencana",
];

pub(super) const EVENTS: [&str; 14] = [
    "Latest event number",
    "最新事件编号",
    "最新事件編號",
    "最新のイベント番号",
    "마지막 이벤트 번호",
    "Letzte Ereignisnummer",
    "Último número de evento",
    "Dernier numéro d’événement",
    "Номер последнего события", "Número do evento mais recente", "أحدث رقم حدث", "Numero evento più recente", "नवीनतम इवेंट संख्या", "Nomor peristiwa terbaru",
];

pub(super) const WORKSPACE: [&str; 14] = [
    "Workspace",
    "工作区",
    "工作區",
    "ワークスペース",
    "작업 공간",
    "Arbeitsbereich",
    "Espacio de trabajo",
    "Espace de travail",
    "Рабочая область", "Workspace", "مساحة العمل", "Area di lavoro", "वर्कस्पेस", "Ruang kerja",
];

pub(super) const NEW: [&str; 14] = [
    "New conversation",
    "新会话",
    "新對話",
    "新しい会話",
    "새 대화",
    "Neue Unterhaltung",
    "Nueva conversación",
    "Nouvelle conversation",
    "Новый диалог", "Nova conversa", "محادثة جديدة", "Nuova conversazione", "नई बातचीत", "Percakapan baru",
];

pub(super) const DEFAULT: [&str; 14] = [
    "Default",
    "默认",
    "預設",
    "既定",
    "기본값",
    "Standard",
    "Predeterminado",
    "Par défaut",
    "По умолчанию", "Padrão", "الافتراضي", "Predefinito", "डिफ़ॉल्ट", "Default",
];

pub(super) const IDLE: [&str; 14] = [
    "Idle",
    "空闲",
    "閒置",
    "待機中",
    "대기 중",
    "Inaktiv",
    "En espera",
    "Au repos",
    "Ожидание", "Ocioso", "خامل", "Inattivo", "निष्क्रिय", "Siaga",
];

pub(super) const RUNNING: [&str; 14] = [
    "Replying",
    "回复中",
    "回覆中",
    "応答中",
    "응답 중",
    "Antwort läuft",
    "Respondiendo",
    "Réponse en cours",
    "Идёт ответ", "Respondendo", "جارٍ الرد", "Risposta in corso", "उत्तर दे रहा है", "Membalas",
];

pub(super) const COMPACTED: [&str; 14] = [
    "Context compacted.",
    "已压缩上下文。",
    "已壓縮上下文。",
    "コンテキストを圧縮しました。",
    "컨텍스트를 압축했습니다.",
    "Kontext komprimiert.",
    "Contexto compactado.",
    "Contexte compacté.",
    "Контекст сжат.", "Contexto compactado.", "تم ضغط السياق.", "Contesto compattato.", "संदर्भ संक्षिप्त किया गया।", "Konteks dipadatkan.",
];

pub(super) const NO_PLAN: [&str; 14] = [
    "No saved plan in this conversation.",
    "此会话暂无已保存的计划。",
    "此對話尚無已儲存的計畫。",
    "この会話には保存済みの計画がありません。",
    "저장된 계획이 없습니다.",
    "Kein gespeicherter Plan für diese Unterhaltung.",
    "No hay planes guardados en esta conversación.",
    "Aucun plan enregistré dans cette conversation.",
    "В диалоге нет сохранённого плана.", "Nenhum plano salvo nesta conversa.", "لا توجد خطة محفوظة في هذه المحادثة.", "Nessun piano salvato in questa conversazione.", "इस बातचीत में कोई सहेजी गई योजना नहीं है।", "Tidak ada rencana tersimpan dalam percakapan ini.",
];

pub(super) const EXPERTS: [&str; 14] = [
    "Selected experts",
    "已选专家",
    "已選專家",
    "選択中のエキスパート",
    "선택한 전문가",
    "Ausgewählte Experten",
    "Expertos seleccionados",
    "Experts sélectionnés",
    "Выбранные эксперты", "Especialistas selecionados", "الخبراء المختارون", "Esperti selezionati", "चयनित विशेषज्ञ", "Para ahli terpilih",
];

pub(super) const NO_EXPERTS: [&str; 14] = [
    "No custom experts yet.",
    "暂无自定义专家。",
    "尚無自訂專家。",
    "カスタムエキスパートはありません。",
    "사용자 지정 전문가가 없습니다.",
    "Noch keine eigenen Experten.",
    "Todavía no hay expertos personalizados.",
    "Aucun expert personnalisé.",
    "Нет своих экспертов.", "Ainda não há especialistas personalizados.", "لا يوجد خبراء مخصصون بعد.", "Nessun esperto personalizzato ancora.", "अभी तक कोई कस्टम विशेषज्ञ नहीं है।", "Belum ada pakar kustom.",
];

pub(super) const NO_EXPERT: [&str; 14] = [
    "Expert not found. Use /experts to see available experts.",
    "未找到该专家，请用 /experts 查看可用专家。",
    "找不到該專家，請用 /experts 檢視可用專家。",
    "見つかりません。/experts で一覧を確認してください。",
    "전문가를 찾을 수 없습니다. /experts 로 목록을 확인하세요.",
    "Experte nicht gefunden. /experts zeigt die verfügbaren Experten.",
    "No se encontró al experto. Usa /experts para ver la lista.",
    "Expert introuvable. Utilisez /experts pour voir la liste.",
    "Эксперт не найден. Список доступен по /experts.", "Especialista não encontrado. Use /experts para ver os especialistas disponíveis.", "لم يتم العثور على الخبير. استخدم /experts لعرض الخبراء المتاحين.", "Esperto non trovato. Usa /experts per vedere gli esperti disponibili.", "विशेषज्ञ नहीं मिला। उपलब्ध विशेषज्ञ देखने के लिए /experts का उपयोग करें।", "Pakar tidak ditemukan. Gunakan /experts untuk melihat pakar yang tersedia.",
];

pub(super) const NO_TASKS: [&str; 14] = [
    "No background tasks in this conversation.",
    "此会话暂无后台任务。",
    "此對話尚無背景任務。",
    "この会話にはバックグラウンドタスクがありません。",
    "대화에 백그라운드 작업이 없습니다.",
    "Keine Hintergrundaufgaben in dieser Unterhaltung.",
    "No hay tareas en segundo plano en esta conversación.",
    "Aucune tâche de fond dans cette conversation.",
    "В диалоге нет фоновых задач.", "Nenhuma tarefa em segundo plano nesta conversa.", "لا توجد مهام خلفية في هذه المحادثة.", "Nessuna attività in background in questa conversazione.", "इस बातचीत में कोई बैकग्राउंड कार्य नहीं हैं।", "Tidak ada tugas latar belakang dalam percakapan ini.",
];

pub(super) const NO_ROOMS: [&str; 14] = [
    "No collaboration rooms yet.",
    "暂无协作房间。",
    "尚無協作房間。",
    "共同作業ルームはありません。",
    "협업 방이 없습니다.",
    "Noch keine Arbeitsräume.",
    "No hay salas de colaboración.",
    "Aucun salon de collaboration.",
    "Нет комнат для совместной работы.", "Nenhuma sala de colaboração ainda.", "لا توجد غرف تعاون بعد.", "Nessuna stanza di collaborazione ancora presente.", "अभी कोई सहयोग रूम नहीं हैं।", "Belum ada ruang kolaborasi.",
];

pub(super) const NO_SOURCES: [&str; 14] = [
    "No data sources configured.",
    "暂无数据源。",
    "尚無資料來源。",
    "データソースが設定されていません。",
    "설정된 데이터 소스가 없습니다.",
    "Keine Datenquellen eingerichtet.",
    "No hay fuentes de datos configuradas.",
    "Aucune source de données configurée.",
    "Источники данных не настроены.", "Nenhuma fonte de dados configurada.", "لم يتم تكوين أي مصادر بيانات.", "Nessuna origine dati configurata.", "कोई डेटा स्रोत कॉन्फ़िगर नहीं किया गया है।", "Belum ada sumber data yang dikonfigurasi.",
];

pub(super) const NO_CHECKPOINTS: [&str; 14] = [
    "No checkpoints in this workspace.",
    "此工作区暂无检查点。",
    "此工作區尚無檢查點。",
    "このワークスペースにチェックポイントはありません。",
    "작업 공간에 체크포인트가 없습니다.",
    "Keine Prüfpunkte in diesem Arbeitsbereich.",
    "No hay puntos de control en este espacio de trabajo.",
    "Aucun point de contrôle dans cet espace de travail.",
    "В рабочей области нет точек восстановления.", "Nenhum checkpoint neste espaço de trabalho.", "لا توجد نقاط حفظ في مساحة العمل هذه.", "Nessun checkpoint in questo spazio di lavoro.", "इस कार्यक्षेत्र में कोई चेकपॉइंट नहीं हैं।", "Tidak ada titik pemeriksaan di ruang kerja ini.",
];

pub(super) const CHECKPOINT: [&str; 14] = [
    "Checkpoint",
    "检查点",
    "檢查點",
    "チェックポイント",
    "체크포인트",
    "Prüfpunkt",
    "Punto de control",
    "Point de contrôle",
    "Точка восстановления", "Ponto de verificação", "نقطة التحقق", "Checkpoint", "चेकपॉइंट", "Titik pemeriksaan",
];

pub(super) const CLEAN: [&str; 14] = [
    "Working tree clean.",
    "工作区没有改动。",
    "工作區沒有變更。",
    "作業ツリーに変更はありません。",
    "작업 트리에 변경 사항이 없습니다.",
    "Arbeitsverzeichnis unverändert.",
    "El árbol de trabajo está limpio.",
    "Aucune modification locale.",
    "Рабочая копия без изменений.", "Árvore de trabalho limpa.", "شجرة العمل نظيفة.", "Albero di lavoro pulito.", "वर्किंग ट्री साफ़ है।", "Working tree bersih.",
];

pub(super) const NO_WORKSPACE: [&str; 14] = [
    "The conversation workspace is unavailable. Select a folder again.",
    "会话工作区不可用，请重新选择目录。",
    "對話工作區無法使用，請重新選擇目錄。",
    "会話のワークスペースを使用できません。フォルダを選び直してください。",
    "대화 작업 공간을 사용할 수 없습니다. 폴더를 다시 선택하세요.",
    "Der Arbeitsbereich ist nicht verfügbar. Wähle den Ordner erneut aus.",
    "El espacio de trabajo no está disponible. Vuelve a elegir una carpeta.",
    "L’espace de travail est indisponible. Sélectionnez un nouveau dossier.",
    "Рабочая область недоступна. Выберите папку заново.", "O workspace da conversa está indisponível. Selecione uma pasta novamente.", "مساحة عمل المحادثة غير متوفرة. حدد مجلدًا مرة أخرى.", "L'area di lavoro della conversazione non è disponibile. Seleziona di nuovo una cartella.", "बातचीत का वर्कस्पेस अनुपलब्ध है। कृपया फिर से फ़ोल्डर चुनें।", "Ruang kerja percakapan tidak tersedia. Pilih folder lagi.",
];

pub(super) const NOT_GIT: [&str; 14] = [
    "This folder is not a Git repository, so there are no changes to show.",
    "此目录不是 Git 仓库，没有可显示的改动。",
    "此目錄不是 Git 儲存庫，沒有可顯示的變更。",
    "このフォルダーは Git リポジトリではないため、表示できる変更はありません。",
    "이 폴더는 Git 저장소가 아니어서 표시할 변경 사항이 없습니다.",
    "Dieser Ordner ist kein Git-Repository. Es gibt keine Änderungen zu zeigen.",
    "Esta carpeta no es un repositorio Git, así que no hay cambios que mostrar.",
    "Ce dossier n'est pas un dépôt Git : aucune modification à afficher.",
    "Эта папка не является репозиторием Git, показывать нечего.", "Esta pasta não é um repositório Git, portanto não há alterações para mostrar.", "هذا المجلد ليس مستودع Git، لذا لا توجد تغييرات لعرضها.", "Questa cartella non è un repository Git, quindi non ci sono modifiche da mostrare.", "यह फ़ोल्डर Git रिपॉज़िटरी नहीं है, इसलिए दिखाने के लिए कोई बदलाव नहीं है।", "Folder ini bukan repositori Git, jadi tidak ada perubahan yang dapat ditampilkan.",
];

pub(super) const GIT_ERROR: [&str; 14] = [
    "Could not read Git changes in this workspace.",
    "无法读取此工作区的 Git 变更。",
    "無法讀取此工作區的 Git 變更。",
    "Git の変更を読み取れませんでした。",
    "작업 공간의 Git 변경 사항을 읽지 못했습니다.",
    "Git-Änderungen konnten nicht gelesen werden.",
    "No se pudieron leer los cambios de Git.",
    "Impossible de lire les modifications Git.",
    "Не удалось прочитать изменения Git.", "Não foi possível ler as alterações do Git neste workspace.", "تعذرت قراءة تغييرات Git في مساحة العمل هذه.", "Impossibile leggere le modifiche Git in questa area di lavoro.", "इस वर्कस्पेस में Git परिवर्तन पढ़े नहीं जा सके।", "Tidak dapat membaca perubahan Git di ruang kerja ini.",
];

pub(super) const MANUAL: [&str; 14] = [
    "On demand",
    "按需启用",
    "按需啟用",
    "必要時",
    "필요 시",
    "Bei Bedarf",
    "Bajo demanda",
    "À la demande",
    "По запросу", "Sob demanda", "عند الطلب", "Su richiesta", "मांग पर", "Sesuai permintaan",
];

pub(super) const OPTIONS: [&str; 14] = [
    "Options",
    "可选值",
    "可選值",
    "選択肢",
    "옵션",
    "Optionen",
    "Opciones",
    "Options",
    "Варианты", "Opções", "الخيارات", "Opzioni", "विकल्प", "Opsi",
];

pub(super) const READ_ERROR: [&str; 14] = [
    "Could not load the data. Try again.",
    "读取失败，请重试。",
    "讀取失敗，請再試一次。",
    "読み込めませんでした。もう一度お試しください。",
    "데이터를 불러오지 못했습니다. 다시 시도하세요.",
    "Die Daten konnten nicht geladen werden. Versuchen Sie es erneut.",
    "No se pudieron cargar los datos. Inténtalo de nuevo.",
    "Impossible de charger les données. Réessayez.",
    "Не удалось загрузить данные. Повторите попытку.", "Não foi possível carregar os dados. Tente novamente.", "تعذر تحميل البيانات. حاول مرة أخرى.", "Impossibile caricare i dati. Riprova.", "डेटा लोड नहीं हो सका। फिर से प्रयास करें।", "Tidak dapat memuat data. Coba lagi.",
];

pub(super) const AMBIGUOUS_EXPERT: [&str; 14] = [
    "Cannot select that expert. Use /experts to find an available ID.",
    "无法选择该专家，请用 /experts 查看可用专家并输入 ID。",
    "無法選取該專家，請用 /experts 檢視可用專家並輸入 ID。",
    "選択できません。/experts で利用できる ID を確認してください。",
    "선택할 수 없습니다. /experts에서 사용 가능한 ID를 확인하세요.",
    "Auswahl nicht möglich. Mit /experts finden Sie eine verfügbare ID.",
    "No se pudo seleccionar ese experto. Usa /experts para ver los ID disponibles.",
    "Sélection impossible. Utilisez /experts pour trouver un ID disponible.",
    "Не удалось выбрать эксперта. Найдите доступный ID с помощью /experts.", "Não é possível selecionar esse especialista. Use /experts para encontrar um ID disponível.", "لا يمكن اختيار ذلك الخبير. استخدم /experts للعثور على معرّف متاح.", "Impossibile selezionare quell'esperto. Usa /experts per trovare un ID disponibile.", "उस विशेषज्ञ को नहीं चुना जा सकता। उपलब्ध ID खोजने के लिए /experts का उपयोग करें।", "Tidak dapat memilih pakar tersebut. Gunakan /experts untuk mencari ID yang tersedia.",
];

pub(super) const NO_SELECTION: [&str; 14] = [
    "None selected",
    "未选择",
    "未選取",
    "未選択",
    "선택 안 함",
    "Keine Auswahl",
    "Sin selección",
    "Aucune sélection",
    "Не выбран", "Nenhum selecionado", "لم يتم تحديد أي عنصر", "Nessuno selezionato", "कोई चयनित नहीं", "Tidak ada yang dipilih",
];

pub(super) const COMPACT_FAILED: [&str; 14] = [
    "Compaction failed. Try again later.",
    "压缩失败，请稍后重试。",
    "壓縮失敗，請稍後再試。",
    "圧縮できませんでした。後でもう一度お試しください。",
    "압축하지 못했습니다. 나중에 다시 시도하세요.",
    "Komprimierung fehlgeschlagen. Versuchen Sie es später erneut.",
    "No se pudo compactar. Vuelve a intentarlo más tarde.",
    "Échec de la compression. Réessayez plus tard.",
    "Не удалось сжать контекст. Попробуйте позже.", "A compactação falhou. Tente novamente mais tarde.", "فشل ضغط السياق. حاول مرة أخرى لاحقاً.", "Compattazione non riuscita. Riprova più tardi.", "संदर्भ संकुचन विफल रहा। बाद में फिर प्रयास करें।", "Pemadatan konteks gagal. Coba lagi nanti.",
];

pub(super) const NOT_COMPACTED: [&str; 14] = [
    "There is no context to compact yet.",
    "当前没有需要压缩的上下文。",
    "目前沒有需要壓縮的上下文。",
    "圧縮が必要なコンテキストはありません。",
    "현재 압축할 컨텍스트가 없습니다.",
    "Derzeit gibt es keinen zu komprimierenden Kontext.",
    "Aún no hay contexto que compactar.",
    "Aucun contexte à compresser pour le moment.",
    "Пока нет контекста для сжатия.", "Ainda não há contexto para compactar.", "لا يوجد سياق لضغطه بعد.", "Non c'è ancora alcun contesto da compattare.", "कॉम्पैक्ट करने के लिए अभी कोई संदर्भ नहीं है।", "Belum ada konteks untuk diringkas.",
];

pub(super) const REVIEW: [&str; 14] = [
    "Review {0}. Read the diff and the code around it before you judge. Report only problems that these changes introduce: wrong results, crashes, lost data, security holes, broken behavior for existing users, and risky parts without a test. For each one give a severity from P0 to P3, the file and line, a concrete case that fails, and the fix. Put the most severe first. Leave out style and guesses. If nothing is wrong, say so and name what you checked. Do not change any files.",
    "请审查{0}。先读完差异和相关代码再下结论。只报告这些改动带来的问题：结果错误、崩溃、数据丢失、安全漏洞、影响现有用户的行为变化，以及没有测试覆盖的高风险部分。每个问题写明严重程度（P0 到 P3）、文件和行号、会出错的具体情况以及修复办法，最严重的排在最前。不要报告代码风格问题和猜测。如果没有问题，请直接说明，并列出检查过的内容。不要修改任何文件。",
    "請審查{0}。先讀完差異和相關程式碼再下結論。只回報這些變更帶來的問題：結果錯誤、當機、資料遺失、安全漏洞、影響現有使用者的行為變化，以及沒有測試涵蓋的高風險部分。每個問題寫明嚴重程度（P0 到 P3）、檔案和行號、會出錯的具體情況以及修正方法，最嚴重的排在最前。不要回報程式碼風格問題和猜測。如果沒有問題，請直接說明，並列出檢查過的內容。不要修改任何檔案。",
    "{0}をレビューしてください。判断する前に、差分とその周辺のコードを読んでください。報告するのは、この変更によって生じる問題だけです。誤った結果、クラッシュ、データの消失、セキュリティ上の欠陥、既存ユーザーへの影響、テストのない危険な箇所が対象です。それぞれに重大度（P0〜P3）、ファイルと行番号、失敗する具体的なケース、修正方法を書き、重大なものから並べてください。スタイルや推測は不要です。問題がなければその旨と確認した内容を書いてください。ファイルは変更しないでください。",
    "{0}을(를) 검토해 주세요. 판단하기 전에 변경 내용과 주변 코드를 읽어 주세요. 이 변경으로 생긴 문제만 보고해 주세요. 잘못된 결과, 충돌, 데이터 손실, 보안 취약점, 기존 사용자에게 영향을 주는 동작 변화, 테스트가 없는 위험한 부분이 대상입니다. 각 문제마다 심각도(P0~P3), 파일과 줄 번호, 실패하는 구체적인 경우, 수정 방법을 적고 심각한 것부터 나열해 주세요. 스타일과 추측은 제외해 주세요. 문제가 없으면 그렇다고 말하고 확인한 내용을 알려 주세요. 파일은 변경하지 마세요.",
    "Prüfe {0}. Lies zuerst den Diff und den Code darum herum. Melde nur Probleme, die durch diese Änderungen entstehen: falsche Ergebnisse, Abstürze, Datenverlust, Sicherheitslücken, geändertes Verhalten für bestehende Nutzer und riskante Stellen ohne Test. Nenne jeweils den Schweregrad von P0 bis P3, Datei und Zeile, einen konkreten Fehlerfall und die Lösung. Das Schwerste zuerst. Lass Stilfragen und Vermutungen weg. Wenn alles stimmt, sage das und nenne, was du geprüft hast. Ändere keine Dateien.",
    "Revisa {0}. Lee el diff y el código que lo rodea antes de opinar. Informa solo de los problemas que introducen estos cambios: resultados incorrectos, bloqueos, pérdida de datos, fallos de seguridad, cambios que afecten a los usuarios actuales y partes de riesgo sin pruebas. Para cada uno indica la gravedad de P0 a P3, el archivo y la línea, un caso concreto que falle y la solución. Empieza por lo más grave. Omite el estilo y las suposiciones. Si no hay problemas, dilo e indica qué has comprobado. No modifiques ningún archivo.",
    "Relis {0}. Lis le diff et le code autour avant de juger. Signale uniquement les problèmes introduits par ces modifications : résultats faux, plantages, pertes de données, failles de sécurité, changements gênants pour les utilisateurs actuels et parties risquées sans test. Pour chacun, indique la gravité de P0 à P3, le fichier et la ligne, un cas concret qui échoue et la correction. Commence par le plus grave. Laisse de côté le style et les suppositions. S’il n’y a rien, dis-le et précise ce que tu as vérifié. Ne modifie aucun fichier.",
    "Проверь {0}. Сначала прочитай изменения и код вокруг них. Сообщай только о проблемах, которые вносят эти изменения: неверные результаты, сбои, потеря данных, уязвимости, нарушение работы у текущих пользователей и рискованные места без тестов. Для каждой укажи важность от P0 до P3, файл и строку, конкретный случай сбоя и способ исправления. Начни с самых серьёзных. Не пиши о стиле и догадках. Если проблем нет, так и скажи и перечисли, что проверено. Не меняй файлы.", "Revise {0}. Leia o diff e o código ao redor antes de julgar. Relate apenas problemas que essas alterações introduzem: resultados incorretos, falhas, perda de dados, brechas de segurança, comportamento quebrado para usuários existentes e partes arriscadas sem teste. Para cada um, informe a severidade de P0 a P3, o arquivo e a linha, um caso concreto que falha e a correção. Coloque os mais graves primeiro. Deixe de fora estilo e suposições. Se nada estiver errado, diga isso e indique o que você verificou. Não altere nenhum arquivo.", "راجع {0}. اقرأ الفروقات (diff) والكود المحيط بها قبل الحكم. أبلغ فقط عن المشكلات التي تُحدثها هذه التغييرات: نتائج خاطئة، أعطال، فقدان بيانات، ثغرات أمنية، سلوك معطّل للمستخدمين الحاليين، وأجزاء محفوفة بالمخاطر دون اختبار. لكل مشكلة، اذكر الخطورة من P0 إلى P3، والملف والسطر، وحالة ملموسة تفشل، والإصلاح. ضع الأكثر خطورة أولاً. تجاهل الأسلوب والتخمينات. إذا لم يكن هناك خطأ، فقل ذلك واذكر ما تحققت منه. لا تعدّل أي ملفات.", "Esamina {0}. Leggi il diff e il codice circostante prima di giudicare. Segnala solo i problemi introdotti da queste modifiche: risultati errati, crash, perdita di dati, falle di sicurezza, comportamenti interrotti per gli utenti esistenti e parti rischiose prive di test. Per ciascuno indica la gravità da P0 a P3, il file e la riga, un caso concreto che fallisce e la correzione. Metti prima i più gravi. Tralascia stile e ipotesi. Se non c'è nulla che non va, dillo e indica cosa hai verificato. Non modificare alcun file.", "{0} की समीक्षा करें। निर्णय लेने से पहले diff और उसके आसपास का कोड पढ़ें। केवल वही समस्याएँ रिपोर्ट करें जो इन परिवर्तनों से उत्पन्न हुई हैं: गलत परिणाम, क्रैश, डेटा हानि, सुरक्षा खामियाँ, मौजूदा उपयोगकर्ताओं के लिए टूटा हुआ व्यवहार, और बिना टेस्ट वाले जोखिमपूर्ण हिस्से। प्रत्येक के लिए P0 से P3 तक गंभीरता, फ़ाइल और लाइन, विफल होने वाला एक ठोस उदाहरण, और समाधान बताएं। सबसे गंभीर को सबसे पहले रखें। स्टाइल और अनुमान छोड़ दें। यदि कुछ भी गलत नहीं है, तो वैसा कहें और बताएं कि आपने क्या जांचा। किसी भी फ़ाइल में बदलाव न करें।", "Tinjau {0}. Baca diff dan kode di sekitarnya sebelum menilai. Laporkan hanya masalah yang ditimbulkan perubahan ini: hasil salah, crash, kehilangan data, celah keamanan, perilaku rusak bagi pengguna yang ada, dan bagian berisiko tanpa pengujian. Untuk masing-masing, berikan tingkat keparahan dari P0 hingga P3, file dan baris, kasus konkret yang gagal, dan perbaikannya. Urutkan dari yang paling parah. Abaikan gaya penulisan dan tebakan. Jika tidak ada masalah, katakan demikian dan sebutkan apa yang Anda periksa. Jangan ubah file apa pun.",
];

pub(super) const REVIEW_UNCOMMITTED: [&str; 14] = [
    "the uncommitted changes in this workspace, including staged, unstaged and untracked files",
    "当前工作区里未提交的改动，包括已暂存、未暂存和未跟踪的文件",
    "目前工作區裡未提交的變更，包括已暫存、未暫存和未追蹤的檔案",
    "このワークスペースの未コミットの変更（ステージ済み、未ステージ、未追跡のファイルを含む）",
    "이 작업 공간의 커밋하지 않은 변경 사항(스테이징됨, 스테이징 안 됨, 추적되지 않는 파일 포함)",
    "die nicht committeten Änderungen in diesem Arbeitsbereich, auch vorgemerkte, nicht vorgemerkte und unversionierte Dateien",
    "los cambios sin confirmar de este espacio de trabajo, incluidos los preparados, los no preparados y los archivos sin seguimiento",
    "les modifications non validées de cet espace de travail, y compris les fichiers indexés, non indexés et non suivis",
    "незакоммиченные изменения в этой рабочей области, включая проиндексированные, непроиндексированные и неотслеживаемые файлы", "as alterações não confirmadas neste workspace, incluindo arquivos staged, unstaged e não rastreados", "التغييرات غير المودعة في مساحة العمل هذه، بما في ذلك الملفات المرحّلة وغير المرحّلة وغير المتتبّعة", "le modifiche non sottoposte a commit in questo workspace, inclusi i file staged, unstaged e non tracciati", "इस वर्कस्पेस में बिना commit किए गए बदलाव, जिनमें staged, unstaged और अनट्रैक्ड फ़ाइलें शामिल हैं", "perubahan yang belum di-commit di workspace ini, termasuk file staged, unstaged, dan yang tidak terlacak",
];

pub(super) const REVIEW_BASE: [&str; 14] = [
    "the changes on the current branch since it left `{0}`",
    "当前分支自 `{0}` 分出以来的改动",
    "目前分支自 `{0}` 分出以來的變更",
    "現在のブランチが `{0}` から分かれた後の変更",
    "현재 브랜치가 `{0}`에서 갈라진 이후의 변경 사항",
    "die Änderungen auf dem aktuellen Branch seit der Abzweigung von `{0}`",
    "los cambios de la rama actual desde que se separó de `{0}`",
    "les modifications de la branche actuelle depuis sa séparation de `{0}`",
    "изменения в текущей ветке с момента её отделения от `{0}`", "as alterações na branch atual desde que divergiu de `{0}`", "التغييرات في الفرع الحالي منذ تفرّعه عن `{0}`", "le modifiche sul branch attuale da quando si è separato da `{0}`", "मौजूदा ब्रांच में `{0}` से अलग होने के बाद के बदलाव", "perubahan di branch saat ini sejak bercabang dari `{0}`",
];

pub(super) const REVIEW_COMMIT: [&str; 14] = [
    "the changes in commit `{0}`",
    "提交 `{0}` 的改动",
    "提交 `{0}` 的變更",
    "コミット `{0}` の変更",
    "커밋 `{0}`의 변경 사항",
    "die Änderungen im Commit `{0}`",
    "los cambios del commit `{0}`",
    "les modifications du commit `{0}`",
    "изменения в коммите `{0}`", "as alterações no commit `{0}`", "التغييرات في commit `{0}`", "le modifiche nel commit `{0}`", "commit `{0}` में किए गए बदलाव", "perubahan di commit `{0}`",
];

pub(super) const REVIEW_FOCUS: [&str; 14] = [
    "Also follow this request:",
    "另外请按这项要求来做：",
    "另外請依照這項要求：",
    "次の依頼にも従ってください：",
    "다음 요청도 따라 주세요:",
    "Beachte außerdem diesen Wunsch:",
    "Sigue también esta petición:",
    "Suis aussi cette demande :",
    "Учти также эту просьбу:", "Também siga esta solicitação:", "واتبع هذا الطلب أيضًا:", "Segui anche questa richiesta:", "इस अनुरोध का भी पालन करें:", "Ikuti juga permintaan ini:",
];

pub(super) const INIT: [&str; 14] = [
    "Write an AGENTS.md at the root of this project for the coding agents that work here. Read the README, the build files, the tests and the main code first. Include the commands to build, test and run the project, how the code is laid out, the conventions that the code really follows, and mistakes that are easy to make here. Run the commands you list when that is safe, and mark the ones you did not run. Keep it under 150 lines and leave out what any agent can see at a glance. If an AGENTS.md exists, improve it and keep the rules the user wrote.",
    "请在项目根目录写一份 AGENTS.md，供在这里工作的编码智能体使用。先读 README、构建文件、测试和主要代码。内容包括：构建、测试和运行的命令，代码的组织方式，代码实际遵循的约定，以及这里容易犯的错误。写进去的命令在安全的前提下要实际运行一遍，没有运行的要注明。控制在 150 行以内，一眼就能看出来的内容不要写。如果已经有 AGENTS.md，请在原文基础上改进，并保留用户写的规则。",
    "請在專案根目錄寫一份 AGENTS.md，供在這裡工作的程式設計智慧體使用。先讀 README、建置檔案、測試和主要程式碼。內容包括：建置、測試和執行的命令，程式碼的組織方式，程式碼實際遵循的慣例，以及這裡容易犯的錯誤。寫進去的命令在安全的前提下要實際執行一遍，沒有執行的要註明。控制在 150 行以內，一眼就能看出來的內容不要寫。如果已經有 AGENTS.md，請在原文基礎上改進，並保留使用者寫的規則。",
    "このプロジェクトで作業するコーディングエージェントのために、ルートに AGENTS.md を書いてください。まず README、ビルドファイル、テスト、主要なコードを読んでください。ビルド・テスト・実行のコマンド、コードの構成、実際に守られている規約、ここで起こしやすい間違いを含めてください。載せるコマンドは安全なら実行して確かめ、実行していないものはその旨を書いてください。150 行以内に収め、見ればすぐ分かることは省いてください。AGENTS.md がすでにある場合は、ユーザーが書いたルールを残して改善してください。",
    "이 프로젝트에서 작업하는 코딩 에이전트를 위해 루트에 AGENTS.md를 작성해 주세요. 먼저 README, 빌드 파일, 테스트, 주요 코드를 읽어 주세요. 빌드·테스트·실행 명령, 코드 구성, 코드가 실제로 따르는 규칙, 여기서 하기 쉬운 실수를 포함해 주세요. 적는 명령은 안전하면 직접 실행해 확인하고, 실행하지 않은 것은 표시해 주세요. 150줄 이내로 쓰고 한눈에 알 수 있는 내용은 빼 주세요. AGENTS.md가 이미 있으면 사용자가 쓴 규칙을 유지하면서 개선해 주세요.",
    "Schreibe im Stammordner dieses Projekts eine AGENTS.md für die Coding-Agenten, die hier arbeiten. Lies zuerst README, Build-Dateien, Tests und den wichtigsten Code. Nenne die Befehle zum Bauen, Testen und Starten, den Aufbau des Codes, die Konventionen, die der Code wirklich einhält, und Fehler, die hier leicht passieren. Führe die genannten Befehle aus, wenn das sicher ist, und kennzeichne die anderen. Bleib unter 150 Zeilen und lass Offensichtliches weg. Wenn es schon eine AGENTS.md gibt, verbessere sie und behalte die Regeln des Nutzers.",
    "Escribe un AGENTS.md en la raíz de este proyecto para los agentes de programación que trabajan aquí. Lee primero el README, los archivos de compilación, las pruebas y el código principal. Incluye los comandos para compilar, probar y ejecutar, cómo está organizado el código, las convenciones que sigue de verdad y los errores fáciles de cometer aquí. Ejecuta los comandos que anotes cuando sea seguro y marca los que no hayas ejecutado. No pases de 150 líneas y omite lo evidente. Si ya existe un AGENTS.md, mejóralo y conserva las reglas del usuario.",
    "Écris un AGENTS.md à la racine de ce projet pour les agents de code qui y travaillent. Lis d’abord le README, les fichiers de build, les tests et le code principal. Indique les commandes pour compiler, tester et lancer le projet, l’organisation du code, les conventions réellement suivies et les erreurs faciles à commettre ici. Exécute les commandes citées quand c’est sans risque et signale celles que tu n’as pas exécutées. Reste sous 150 lignes et laisse de côté l’évident. Si un AGENTS.md existe, améliore-le en gardant les règles de l’utilisateur.",
    "Напиши AGENTS.md в корне проекта для агентов, которые пишут здесь код. Сначала прочитай README, файлы сборки, тесты и основной код. Укажи команды сборки, тестирования и запуска, устройство кода, соглашения, которым код действительно следует, и типичные ошибки в этом проекте. Выполни указанные команды, если это безопасно, и отметь те, что не выполнял. Уложись в 150 строк и не пиши очевидного. Если AGENTS.md уже есть, улучши его и сохрани правила пользователя.", "Escreva um AGENTS.md na raiz deste projeto para os agentes de codificação que trabalham aqui. Leia primeiro o README, os arquivos de build, os testes e o código principal. Inclua os comandos para compilar, testar e executar o projeto, como o código está organizado, as convenções que o código realmente segue e os erros fáceis de cometer aqui. Execute os comandos listados quando for seguro e marque os que você não executou. Mantenha-o com menos de 150 linhas e omita o que qualquer agente consegue ver de relance. Se já existir um AGENTS.md, melhore-o e mantenha as regras escritas pelo usuário.", "اكتب ملف AGENTS.md في جذر هذا المشروع لوكلاء البرمجة الذين يعملون هنا. اقرأ ملف README وملفات البناء والاختبارات والشيفرة الرئيسية أولاً. ضمّن أوامر البناء والاختبار والتشغيل للمشروع، وكيفية تنظيم الشيفرة، والاصطلاحات التي تتبعها الشيفرة فعلياً، والأخطاء التي يسهل الوقوع فيها هنا. نفّذ الأوامر التي تدرجها عندما يكون ذلك آمناً، وحدّد الأوامر التي لم تنفّذها. اجعله أقل من 150 سطراً واترك ما يمكن لأي وكيل رؤيته بلمحة. إذا كان AGENTS.md موجوداً، فحسّنه واحتفظ بالقواعد التي كتبها المستخدم.", "Scrivi un file AGENTS.md nella root di questo progetto per gli agenti di programmazione che lavorano qui. Leggi prima il README, i file di build, i test e il codice principale. Includi i comandi per compilare, testare ed eseguire il progetto, l'organizzazione del codice, le convenzioni effettivamente seguite dal codice e gli errori facili da commettere qui. Esegui i comandi elencati quando è sicuro farlo e indica quelli che non hai eseguito. Mantienilo sotto le 150 righe ed evita ciò che qualsiasi agente può vedere a colpo d'occhio. Se esiste già un file AGENTS.md, miglioralo mantenendo le regole scritte dall'utente.", "इस प्रोजेक्ट के रूट में यहाँ काम करने वाले कोडिंग एजेंटों के लिए एक AGENTS.md लिखें। पहले README, बिल्ड फ़ाइलें, टेस्ट और मुख्य कोड पढ़ें। इसमें प्रोजेक्ट को बिल्ड, टेस्ट और रन करने के कमांड, कोड का लेआउट, कोड द्वारा वास्तव में अपनाई जाने वाली परंपराएँ और यहाँ आसानी से होने वाली गलतियाँ शामिल करें। सुरक्षित होने पर अपने सूचीबद्ध किए गए कमांड चलाएँ, और जिन्हें नहीं चलाया उन्हें चिह्नित करें। इसे 150 लाइनों से कम रखें और जो कोई भी एजेंट एक नज़र में देख सकता है उसे छोड़ दें। यदि AGENTS.md पहले से मौजूद है, तो उसे सुधारें और उपयोगकर्ता द्वारा लिखे गए नियमों को बनाए रखें।", "Tulis AGENTS.md di root proyek ini untuk agen pengkodean yang bekerja di sini. Baca README, file build, pengujian, dan kode utama terlebih dahulu. Sertakan perintah untuk membangun, menguji, dan menjalankan proyek, struktur kode, konvensi yang benar-benar diikuti kode, serta kesalahan yang mudah terjadi di sini. Jalankan perintah yang Anda cantumkan jika aman, dan tandai perintah yang tidak Anda jalankan. Jaga agar tetap di bawah 150 baris dan lewatkan hal yang dapat langsung dilihat agen mana pun. Jika AGENTS.md sudah ada, perbaiki dan pertahankan aturan yang ditulis pengguna.",
];

pub(super) const RENAMED: [&str; 14] = [
    "Renamed to {0}",
    "已重命名为 {0}",
    "已重新命名為 {0}",
    "名前を {0} に変更しました",
    "이름을 {0}(으)로 변경했습니다",
    "Umbenannt in {0}",
    "Nombre cambiado a {0}",
    "Renommée en {0}",
    "Переименовано: {0}", "Renomeado para {0}", "تمت إعادة التسمية إلى {0}", "Rinominato in {0}", "नाम बदलकर {0} किया गया", "Diubah namanya menjadi {0}",
];

pub(super) const ARCHIVED: [&str; 14] = [
    "Archived. A new message brings the conversation back.",
    "已归档。发送新消息后，会话会回到列表。",
    "已封存。傳送新訊息後，對話會回到列表。",
    "アーカイブしました。新しいメッセージを送ると一覧に戻ります。",
    "보관했습니다. 새 메시지를 보내면 목록으로 돌아옵니다.",
    "Archiviert. Eine neue Nachricht holt das Gespräch zurück.",
    "Archivada. Un mensaje nuevo la devuelve a la lista.",
    "Archivée. Un nouveau message la fait revenir dans la liste.",
    "В архиве. Новое сообщение вернёт диалог в список.", "Arquivada. Uma nova mensagem traz a conversa de volta.", "تمت الأرشفة. ستعيد أي رسالة جديدة المحادثة.", "Archiviata. Un nuovo messaggio riporta indietro la conversazione.", "संग्रहीत। नया संदेश वार्तालाप को वापस ले आएगा।", "Diarsipkan. Pesan baru akan mengembalikan percakapan.",
];

pub(super) const FORKED: [&str; 14] = [
    "Copied to {0}. The original stays as it is.",
    "已复制为 {0}，原会话保持不变。",
    "已複製為 {0}，原對話保持不變。",
    "{0} にコピーしました。元の会話はそのままです。",
    "{0}(으)로 복사했습니다. 원래 대화는 그대로입니다.",
    "Kopiert nach {0}. Das Original bleibt unverändert.",
    "Copiada en {0}. La original no cambia.",
    "Copiée dans {0}. L’originale ne change pas.",
    "Скопировано в {0}. Исходный диалог не изменён.", "Copiado para {0}. O original permanece intacto.", "تم النسخ إلى {0}. يظل الأصل كما هو.", "Copiato in {0}. L'originale rimane invariato.", "{0} पर कॉपी किया गया। मूल फ़ाइल वैसी ही बनी रहती है।", "Disalin ke {0}. Yang asli tetap seperti semula.",
];

pub(super) const PROJECT_RULES: [&str; 14] = [
    "Project instructions",
    "项目说明文件",
    "專案說明檔案",
    "プロジェクトの指示",
    "프로젝트 지침",
    "Projektanweisungen",
    "Instrucciones del proyecto",
    "Instructions du projet",
    "Инструкции проекта", "Instruções do projeto", "تعليمات المشروع", "Istruzioni del progetto", "प्रोजेक्ट निर्देश", "Instruksi proyek",
];

pub(super) const SAVED_MEMORY: [&str; 14] = [
    "Saved: {0}",
    "已保存记忆：{0}",
    "已儲存記憶：{0}",
    "記憶を保存しました：{0}",
    "기억을 저장했습니다: {0}",
    "Gespeichert: {0}",
    "Guardado: {0}",
    "Enregistré : {0}",
    "Сохранено: {0}", "Salvo: {0}", "تم الحفظ: {0}", "Salvato: {0}", "सहेजा गया: {0}", "Tersimpan: {0}",
];

pub(super) const SAVED_CHECKPOINT: [&str; 14] = [
    "Created checkpoint {0} ({1} files)",
    "已创建检查点 {0}（{1} 个文件）",
    "已建立檢查點 {0}（{1} 個檔案）",
    "チェックポイント {0} を作成しました（{1} ファイル）",
    "체크포인트 {0} 생성됨 ({1}개 파일)",
    "Prüfpunkt {0} erstellt ({1} Dateien)",
    "Punto de control {0} creado ({1} archivos)",
    "Point de contrôle {0} créé ({1} fichiers)",
    "Создана точка восстановления {0} ({1} файлов)", "Checkpoint {0} criado ({1} arquivos)", "تم إنشاء نقطة التحقق {0} ({1} ملفات)", "Creato checkpoint {0} ({1} file)", "चेकपॉइंट {0} बनाया गया ({1} फ़ाइलें)", "Titik pemeriksaan {0} dibuat ({1} file)",
];

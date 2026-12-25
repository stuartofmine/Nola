import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    toDispatch: ['前往派发任务', 'Go to tasks', 'Zu den Aufgaben', 'Ir a las tareas', 'Accéder aux tâches', 'タスクの送信へ', 'Перейти к задачам', '前往派發任務', '작업 보내기로 이동'],
    subtitle: ['节点接收 Git 快照和历史记录。全部检查通过后可批准当前快照。', 'Workers receive the Git snapshot and history. Approve the snapshot after all checks pass.', 'Nodes erhalten Git-Snapshot und Verlauf. Freigabe nach bestandenen Prüfungen.', 'Los nodos reciben la instantánea y el historial de Git. Aprueba cuando pasen todas las pruebas.', 'Les nœuds reçoivent le snapshot Git et son historique. Validez après réussite des contrôles.', 'ノードに Git スナップショットと履歴を送信します。全検証の成功後に承認できます。', 'Узлы получают снимок Git и историю. Одобрение доступно после всех проверок.', '節點接收 Git 快照和歷程記錄。所有檢查通過後可核准目前快照。', '노드에 Git 스냅샷과 기록을 전송합니다. 모든 검증을 통과하면 승인할 수 있습니다.'],
    onlineNodes: ['在线验证节点', 'Online Workers', 'Aktive Nodes', 'Nodos en línea', 'Nœuds en ligne', 'オンラインノード', 'Активные узлы', '線上驗證節點', '온라인 워커'],
    slots: ['槽位 {busy}/{max}', 'Slots {busy}/{max}', 'Slots {busy}/{max}', 'Ranuras {busy}/{max}', 'Créneaux {busy}/{max}', 'スロット {busy}/{max}', 'Слоты {busy}/{max}', '槽位 {busy}/{max}', '슬롯 {busy}/{max}'],
    recheck: ['重新验收', 'Run checks again', 'Erneut prüfen', 'Volver a verificar', 'Relancer la vérification', '再検証', 'Проверить снова', '重新驗收', '다시 검증'],
    startRun: ['发起跨端验收', 'Start Verify Run', 'Prüfung starten', 'Iniciar verificación', 'Lancer la vérification', '検証を開始', 'Запустить проверку', '發起跨端驗收', '검증 시작'],
    feedbackPlaceholder: ['输入修改意见（回车不会误触提交，支持中文输入法）…', 'Feedback for next epoch (optional)…', 'Feedback für nächste Epoche (optional)…', 'Comentarios para la siguiente época…', 'Commentaires pour l’époque suivante…', '次エポックへのフィードバック（任意）…', 'Комментарий для следующей эпохи…', '輸入修改意見（選填）…', '다음 에포크 피드백 입력(선택)…'],
    verifiedBranchReady: ['已安全落盘分支：{ref}（宿主机工作区未受影响）', 'Verified branch created: {ref} (host working tree untouched)', 'Branch erstellt: {ref} (Arbeitsbaum unberührt)', 'Rama verificada creada: {ref}', 'Branche vérifiée créée : {ref}', '検証ブランチ作成済み: {ref}', 'Создана ветка: {ref}', '已安全落盤分支：{ref}（宿主機工作區未受影響）', '검증 브랜치 생성됨: {ref}'],
    viewLog: ['查看日志', 'View Log', 'Log ansehen', 'Ver registro', 'Voir le journal', 'ログを見る', 'Показать лог', '查看日誌', '로그 보기'],
    hideLog: ['收起日志', 'Hide Log', 'Log ausblenden', 'Ocultar registro', 'Masquer le journal', 'ログを閉じる', 'Скрыть лог', '收起日誌', '로그 숨기기'],
    auditApplyPatch: ['二次审计并应用补丁', 'Audit & Apply Patch', 'Patch prüfen & anwenden', 'Auditar y aplicar parche', 'Auditer et appliquer le patch', 'パッチを監査して適用', 'Проверить и применить патч', '二次審計並套用補丁', '패치 감사 및 적용'],
    patchApplied: ['补丁审计通过并已应用（{count} 个文件）', 'Patch audited and applied ({count} files)', 'Patch geprüft und angewendet ({count} Dateien)', 'Parche auditado y aplicado ({count} archivos)', 'Patch audité et appliqué ({count} fichiers)', 'パッチを監査・適用しました（{count} 件）', 'Патч проверен и применён ({count} файлов)', '補丁審計通過並已套用（{count} 個檔案）', '패치 감사 및 적용 완료 ({count}개 파일)'],
    modeDeterministic: ['确定性工单', 'Deterministic', 'Deterministisch', 'Determinista', 'Déterministe', '確定ジョブ', 'Детерм.', '確定性工單', '결정적 작업'],
    modeFixer: ['受限排障助手', 'Troubleshooting agent', 'Agent zur Fehlerbehebung', 'Agente de diagnóstico', 'Agent de dépannage', 'トラブルシューティング用エージェント', 'Агент диагностики', '受限疑難排解助理', '문제 해결 에이전트'],
    currentHost: ['当前机器', 'This Machine', 'Dieser Rechner', 'Esta máquina', 'Cette machine', 'このマシン', 'Этот хост', '目前機器', '현재 기기'],
    hostInvoked: ['正在被调用', 'Being Invoked', 'Wird aufgerufen', 'En ejecución', 'Sollicité', '呼び出し中', 'Выполняется', '正在被呼叫', '호출 중'],
    terminal: ["交互终端", "Interactive terminal", "Interaktives Terminal", "Terminal interactivo", "Terminal interactif", "対話型ターミナル", "Интерактивный терминал", "互動終端機", "대화형 터미널"],
    startTerminal: ["打开终端", "Open terminal", "Terminal öffnen", "Abrir terminal", "Ouvrir le terminal", "ターミナルを開く", "Открыть терминал", "開啟終端機", "터미널 열기"],
    stopTerminal: ["停止终端", "Stop terminal", "Terminal beenden", "Detener terminal", "Arrêter le terminal", "ターミナルを停止", "Остановить терминал", "停止終端機", "터미널 중지"],
    terminalHelp: ["在当前工作区启动交互式 CLI。有会话 ID 时会尝试恢复会话。", "Start the CLI in this workspace. It will try to resume a saved session if available.", "CLI hier starten und eine gespeicherte Sitzung nach Möglichkeit fortsetzen.", "Inicia la CLI aquí e intenta reanudar la sesión guardada.", "Ouvrez la CLI ici et reprenez la session enregistrée si possible.", "この作業領域で CLI を起動し、保存済みのセッションがあれば再開を試みます。", "Запустите CLI здесь. Если сеанс сохранён, CLI попробует его восстановить.", "在目前工作區啟動 CLI，若有已儲存的工作階段則嘗試繼續。", "이 작업 공간에서 CLI를 시작하고 저장된 세션이 있으면 재개합니다."],
    terminalInput: ["输入内容，按回车发送", "Type and press Return", "Eingeben und Enter drücken", "Escribe y pulsa Intro", "Saisissez puis appuyez sur Entrée", "入力して Return で送信", "Введите текст и нажмите Enter", "輸入後按 Return 傳送", "입력 후 Enter로 전송"],
    idle: ["空闲", "Idle", "Inaktiv", "Inactivo", "Inactif", "待機中", "Ожидание", "閒置", "대기 중"],
    live: ["可交互", "Interactive", "Interaktiv", "Interactivo", "Interactif", "操作可能", "Интерактивный", "可互動", "입력 가능"],
    stream: ["输出中", "Streaming", "Ausgabe läuft", "En curso", "En cours", "出力中", "Вывод", "輸出中", "출력 중"],
    exit: ["退出码", "Exit code", "Exitcode", "Código de salida", "Code de sortie", "終了コード", "Код выхода", "結束碼", "종료 코드"],
    copyTerminal: ["复制输出", "Copy output", "Ausgabe kopieren", "Copiar salida", "Copier la sortie", "出力をコピー", "Копировать вывод", "複製輸出", "출력 복사"],
    closeTerminal: ["返回对话", "Back to chat", "Zurück zum Chat", "Volver al chat", "Retour au chat", "チャットに戻る", "Вернуться в чат", "返回對話", "채팅으로 돌아가기"],
    interrupt: ["中断", "Interrupt", "Unterbrechen", "Interrumpir", "Interrompre", "中断", "Прервать", "中斷", "중단"],
    enter: ["回车", "Return", "Eingabe", "Intro", "Entrée", "改行", "Ввод", "換行", "입력"],
    sendInput: ["发送", "Send", "Senden", "Enviar", "Envoyer", "送信", "Отправить", "傳送", "전송"],
    terminalError: ["终端连接失败", "Terminal connection failed", "Terminalverbindung fehlgeschlagen", "Error de conexión del terminal", "Échec de connexion au terminal", "ターミナル接続失敗", "Ошибка подключения к терминалу", "終端機連線失敗", "터미널 연결 실패"],
};

export const verifyRuntimeMessages = Object.fromEntries(
    languages.map((language, index) => [
        language,
        Object.fromEntries(
            Object.entries(entries).map(([key, values]) => [`verifyRuntime.${key}`, values[index]]),
        ),
    ]),
);

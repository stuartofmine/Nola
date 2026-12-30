// SPDX-License-Identifier: AGPL-3.0-only
//! Why something failed, in the language of the person who reads it. Core writes a
//! reason once, in English, and every client shows what this module makes of it.

use crate::orchestrator::{COPY_IS_GONE, UPSTREAM_STOPPED};
use crate::tui::i18n::TuiLocale;

const NO_MODEL: [&str; 9] = [
    "No model is set up for this conversation.", "这个会话还没有可用的模型。", "這個對話還沒有可用的模型。", "この会話で使えるモデルが設定されていません。", "이 대화에 사용할 모델이 설정되지 않았습니다.",
    "Für diese Unterhaltung ist kein Modell eingerichtet.", "Esta conversación no tiene ningún modelo configurado.", "Aucun modèle n’est configuré pour cette conversation.", "Для этого разговора не настроена модель.",
];

/// Reasons as Core writes them, with the words around one inserted name, path or number.
const REASONS: &[(&str, [&str; 9])] = &[
    ("Nola was closed while this task was running. Send a follow-up to continue it.", [
        "Nola was closed while this task was running. Continue it to pick up the work.",
        "任务运行时 Nola 被关闭。点“继续”可接着完成。", "任務執行時 Nola 被關閉。點「繼續」可接著完成。",
        "タスクの実行中に Nola が終了しました。「続ける」で再開できます。", "작업 중에 Nola가 종료되었습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Nola wurde während dieser Aufgabe beendet. Mit „Fortsetzen“ geht es weiter.", "Nola se cerró durante esta tarea. Pulsa «Continuar» para retomarla.",
        "Nola s’est fermé pendant cette tâche. Choisissez « Continuer » pour la reprendre.", "Nola был закрыт во время выполнения. Нажмите «Продолжить», чтобы возобновить работу.",
    ]),
    ("Nola was closed before this task started. Send a follow-up to start it.", [
        "Nola was closed before this task started. Continue it to start.",
        "任务开始前 Nola 已关闭。点“继续”可启动任务。", "任務開始前 Nola 已關閉。點「繼續」可啟動任務。",
        "タスクの開始前に Nola が終了しました。「続ける」で開始できます。", "작업이 시작되기 전에 Nola가 종료되었습니다. ‘계속’을 누르면 시작합니다.",
        "Nola wurde vor dem Start dieser Aufgabe beendet. „Fortsetzen“ startet sie.", "Nola se cerró antes de empezar esta tarea. Pulsa «Continuar» para iniciarla.",
        "Nola s’est fermé avant le début de cette tâche. Choisissez « Continuer » pour la lancer.", "Nola был закрыт до начала задачи. Нажмите «Продолжить», чтобы запустить её.",
    ]),
    ("the task stopped unexpectedly. Send a follow-up to continue it", [
        "The task stopped unexpectedly. Continue it to pick up the work.",
        "任务意外中断。点“继续”可接着完成。", "任務意外中斷。點「繼續」可接著完成。",
        "タスクが予期せず停止しました。「続ける」で再開できます。", "작업이 예기치 않게 중단되었습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Die Aufgabe wurde unerwartet unterbrochen. Mit „Fortsetzen“ geht es weiter.", "La tarea se detuvo de forma inesperada. Pulsa «Continuar» para retomarla.",
        "La tâche s’est arrêtée de façon inattendue. Choisissez « Continuer » pour la reprendre.", "Задача неожиданно прервалась. Нажмите «Продолжить», чтобы возобновить работу.",
    ]),
    (UPSTREAM_STOPPED, [
        "Skipped, because a task it depends on did not finish.", "所依赖的任务未完成，已跳过。", "所依賴的任務未完成，已略過。",
        "依存するタスクが完了しなかったため、スキップしました。", "먼저 끝나야 할 작업이 완료되지 않아 건너뛰었습니다.",
        "Übersprungen, weil eine vorausgesetzte Aufgabe nicht fertig wurde.", "Se omitió porque no terminó una tarea de la que depende.",
        "Ignorée, car une tâche dont elle dépend ne s’est pas terminée.", "Пропущено: задача, от которой она зависит, не завершилась.",
    ]),
    ("the agent showed no activity for {} minutes and was stopped", [
        "The agent showed no activity for {} minutes and was stopped.", "代理连续 {} 分钟没有动静，已停止。", "代理連續 {} 分鐘沒有動靜，已停止。",
        "エージェントが {} 分間応答しなかったため停止しました。", "에이전트가 {}분 동안 아무 동작이 없어 중지했습니다.",
        "Der Agent war {} Minuten inaktiv und wurde beendet.", "El agente estuvo {} minutos sin actividad y se detuvo.",
        "L’agent est resté inactif pendant {} minutes et a été arrêté.", "Агент не проявлял активности {} мин. и был остановлен.",
    ]),
    ("merge conflict (merge aborted, the work is kept) in: {}", [
        "Conflicts with the workspace in: {}. Nothing was merged and the work is kept.", "与工作区冲突：{}。未合并任何内容，成果仍保留。", "與工作區衝突：{}。未合併任何內容，成果仍保留。",
        "ワークスペースと競合しています: {}。マージは行われず、成果は残っています。", "작업 공간과 충돌합니다: {}. 병합하지 않았으며 결과는 그대로 있습니다.",
        "Konflikte mit dem Arbeitsbereich in: {}. Nichts wurde zusammengeführt, das Ergebnis bleibt erhalten.", "Hay conflictos con el espacio de trabajo en: {}. No se fusionó nada y el resultado se conserva.",
        "Conflits avec l’espace de travail dans : {}. Rien n’a été fusionné et le résultat est conservé.", "Конфликт с рабочей областью: {}. Слияние не выполнено, результат сохранён.",
    ]),
    ("merge refused (nothing changed, the work is kept): {}", [
        "Git refused the merge. Nothing changed and the work is kept. {}", "Git 拒绝了合并。未做任何改动，成果仍保留。{}", "Git 拒絕了合併。未做任何變更，成果仍保留。{}",
        "Git がマージを拒否しました。変更はなく、成果は残っています。{}", "Git이 병합을 거부했습니다. 변경된 내용은 없으며 결과는 그대로 있습니다. {}",
        "Git hat das Zusammenführen abgelehnt. Nichts wurde geändert, das Ergebnis bleibt erhalten. {}", "Git rechazó la fusión. No cambió nada y el resultado se conserva. {}",
        "Git a refusé la fusion. Rien n’a changé et le résultat est conservé. {}", "Git отклонил слияние. Ничего не изменилось, результат сохранён. {}",
    ]),
    ("the workspace has an unfinished {}. Finish it first, then merge again", [
        "The workspace has an unfinished {}. Finish it first, then merge again.", "工作区有未完成的 {}。请先处理完，再重新合并。", "工作區有未完成的 {}。請先處理完，再重新合併。",
        "ワークスペースに未完了の {} があります。先に完了してから、もう一度マージしてください。", "작업 공간에 끝나지 않은 {} 작업이 있습니다. 먼저 마친 뒤 다시 병합하세요.",
        "Im Arbeitsbereich ist noch ein {} offen. Schließe ihn ab und führe dann erneut zusammen.", "El espacio de trabajo tiene un {} sin terminar. Termínalo y vuelve a fusionar.",
        "Un {} est encore en cours dans l’espace de travail. Terminez-le, puis relancez la fusion.", "В рабочей области не завершена операция {}. Завершите её и повторите слияние.",
    ]),
    ("'{}' builds on this result. Merge or discard that task first", [
        "“{}” builds on this result. Merge or discard that task first.", "“{}”基于此成果。请先合并或放弃该任务。", "「{}」以此成果為基礎。請先合併或捨棄該任務。",
        "「{}」はこの成果を元にしています。先にそのタスクをマージまたは破棄してください。", "‘{}’ 작업이 이 결과를 바탕으로 합니다. 그 작업을 먼저 병합하거나 버리세요.",
        "„{}“ baut auf diesem Ergebnis auf. Führe zuerst jene Aufgabe zusammen oder verwirf sie.", "«{}» se basa en este resultado. Fusiona o descarta antes esa tarea.",
        "« {} » s’appuie sur ce résultat. Fusionnez ou abandonnez d’abord cette tâche.", "«{}» основана на этом результате. Сначала выполните слияние той задачи или отбросьте её.",
    ]),
    ("it depends on '{}', which has no result. Continue that task first", [
        "It depends on “{}”, which has no result yet. Continue that task first.", "它依赖的“{}”还没有成果。请先继续该任务。", "它依賴的「{}」還沒有成果。請先繼續該任務。",
        "依存先の「{}」にまだ成果がありません。先にそのタスクを続けてください。", "먼저 필요한 ‘{}’ 작업에 아직 결과가 없습니다. 그 작업부터 계속하세요.",
        "Sie setzt „{}“ voraus, wofür es noch kein Ergebnis gibt. Setze zuerst jene Aufgabe fort.", "Depende de «{}», que aún no tiene resultado. Continúa antes esa tarea.",
        "Elle dépend de « {} », qui n’a pas encore de résultat. Continuez d’abord cette tâche.", "Она зависит от «{}», где ещё нет результата. Сначала продолжите ту задачу.",
    ]),
    ("this run is still stopping. Try again in a moment", [
        "The previous work is still stopping. Try again in a moment.", "之前的任务仍在停止，请稍后再试。", "先前的任務仍在停止，請稍後再試。",
        "前の処理を停止しています。しばらくしてからもう一度お試しください。", "이전 작업을 중지하는 중입니다. 잠시 후 다시 시도하세요.",
        "Die vorherige Arbeit wird noch beendet. Versuche es gleich noch einmal.", "El trabajo anterior aún se está deteniendo. Inténtalo de nuevo en un momento.",
        "Le travail précédent est en cours d’arrêt. Réessayez dans un instant.", "Предыдущая работа ещё останавливается. Повторите попытку чуть позже.",
    ]),
    ("the workspace has uncommitted changes in the same files: {}. Commit or stash them, then merge again", [
        "You have uncommitted changes in the same files: {}. Commit or stash them, then merge again. The result is kept.", "你在相同文件里有未提交的改动：{}。请先提交或暂存，再重新合并。成果仍保留。", "你在相同檔案裡有未提交的變更：{}。請先提交或暫存，再重新合併。成果仍保留。",
        "同じファイルに未コミットの変更があります: {}。コミットまたは stash してから、もう一度マージしてください。成果は残っています。", "같은 파일에 커밋하지 않은 변경이 있습니다: {}. 커밋하거나 stash한 뒤 다시 병합하세요. 결과는 그대로 있습니다.",
        "Du hast nicht committete Änderungen in denselben Dateien: {}. Committe oder stashe sie und führe dann erneut zusammen. Das Ergebnis bleibt erhalten.", "Tienes cambios sin confirmar en los mismos archivos: {}. Confírmalos o guárdalos con stash y vuelve a fusionar. El resultado se conserva.",
        "Vous avez des modifications non validées dans les mêmes fichiers : {}. Validez-les ou remisez-les, puis relancez la fusion. Le résultat est conservé.", "В тех же файлах есть незафиксированные изменения: {}. Зафиксируйте или спрячьте их (stash), затем повторите слияние. Результат сохранён.",
    ]),
    ("the check '{}' failed: {}", [
        "The check “{}” failed: {}", "检查“{}”未通过：{}", "檢查「{}」未通過：{}",
        "チェック「{}」に失敗しました: {}", "검사 ‘{}’에 실패했습니다: {}",
        "Die Prüfung „{}“ ist fehlgeschlagen: {}", "La comprobación «{}» falló: {}",
        "La vérification « {} » a échoué : {}", "Проверка «{}» не пройдена: {}",
    ]),
    ("it needs a permission nobody can give while the task runs: {}", [
        "it needs a permission that nobody can give while the task runs ({})", "它需要的权限无法在任务运行时授予（{}）", "它需要的權限無法在任務執行時授予（{}）",
        "タスクの実行中には許可できない権限が必要です（{}）", "작업 중에는 허용할 수 없는 권한이 필요합니다({})",
        "sie braucht eine Berechtigung, die während der Aufgabe niemand erteilen kann ({})", "necesita un permiso que nadie puede conceder durante la tarea ({})",
        "elle exige une autorisation que personne ne peut accorder pendant la tâche ({})", "нужно разрешение, которое нельзя выдать во время выполнения ({})",
    ]),
    ("the results this task builds on do not fit together ('{}'): {}", [
        "The results this task builds on conflict with each other, starting with “{}”: {}", "此任务所依赖的成果互相冲突（从“{}”开始）：{}", "此任務所依賴的成果互相衝突（從「{}」開始）：{}",
        "このタスクの元になる成果同士が競合しています（「{}」以降）: {}", "이 작업의 바탕이 되는 결과들이 서로 충돌합니다(‘{}’부터): {}",
        "Die Ergebnisse, auf denen diese Aufgabe aufbaut, widersprechen sich, beginnend mit „{}“: {}", "Los resultados en los que se basa esta tarea entran en conflicto, a partir de «{}»: {}",
        "Les résultats dont dépend cette tâche sont en conflit, à partir de « {} » : {}", "Результаты, на которых основана задача, конфликтуют друг с другом, начиная с «{}»: {}",
    ]),
    ("{}. The limit of {} ends in {}. {}", [
        "{}. The limit of {} ends in {}. {}", "{}。{} 的额度将在 {} 后恢复。{}", "{}。{} 的額度將在 {} 後恢復。{}",
        "{}。{} の利用枠は {} 後に回復します。{}", "{}. {} 한도는 {} 후에 회복됩니다. {}",
        "{}. Das Limit von {} endet in {}. {}", "{}. El límite de {} termina en {}. {}",
        "{}. La limite de {} prend fin dans {}. {}", "{}. Лимит {} закончится через {}. {}",
    ]),
    ("{}. Still limited after {} attempts. {}", [
        "{}. Still limited after {} attempts. {}", "{}。已尝试 {} 次，仍受额度限制。{}", "{}。已嘗試 {} 次，仍受額度限制。{}",
        "{}。{} 回試しても利用上限のままです。{}", "{}. {}번 시도했지만 아직 한도에 걸려 있습니다. {}",
        "{}. Auch nach {} Versuchen gilt das Limit noch. {}", "{}. Sigue limitado tras {} intentos. {}",
        "{}. Toujours limité après {} tentatives. {}", "{}. Лимит действует и после {} попыток. {}",
    ]),
    ("Available instead: {}", [
        "Available instead: {}", "可改用：{}", "可改用：{}",
        "代わりに使えるもの: {}", "대신 쓸 수 있는 에이전트: {}",
        "Stattdessen verfügbar: {}", "Disponible en su lugar: {}",
        "Disponible à la place : {}", "Вместо него доступны: {}",
    ]),
    ("No other installed agent is available", [
        "No other installed agent is available", "没有其他可用的已安装代理", "沒有其他可用的已安裝代理",
        "ほかに使えるインストール済みエージェントはありません", "사용할 수 있는 다른 에이전트가 없습니다",
        "Kein anderer installierter Agent ist verfügbar", "No hay otro agente instalado disponible",
        "Aucun autre agent installé n’est disponible", "Других доступных агентов нет",
    ]),
    ("{}. Gave up after {} attempts", [
        "{}. Gave up after {} attempts.", "{}。已尝试 {} 次，不再重试。", "{}。已嘗試 {} 次，不再重試。",
        "{}。{} 回試したため中止しました。", "{}. {}번 시도한 뒤 중단했습니다.",
        "{}. Nach {} Versuchen aufgegeben.", "{}. Se abandonó tras {} intentos.",
        "{}. Abandon après {} tentatives.", "{}. Остановлено после {} попыток.",
    ]),
    ("the agent used all of its {} steps before it finished. Send a follow-up to continue", [
        "The agent used all of its {} steps before it finished. Continue it to go on.", "代理用完了 {} 步仍未完成。点“继续”可接着做。", "代理用完了 {} 步仍未完成。點「繼續」可接著做。",
        "エージェントは {} ステップを使い切りましたが、まだ完了していません。「続ける」で続行できます。", "에이전트가 {}단계를 모두 썼지만 아직 끝나지 않았습니다. ‘계속’을 누르면 이어서 진행합니다.",
        "Der Agent hat alle {} Schritte verbraucht und ist noch nicht fertig. Mit „Fortsetzen“ geht es weiter.", "El agente usó sus {} pasos sin terminar. Pulsa «Continuar» para seguir.",
        "L’agent a utilisé ses {} étapes sans terminer. Choisissez « Continuer » pour poursuivre.", "Агент израсходовал все шаги ({}), но не закончил. Нажмите «Продолжить».",
    ]),
    (nola_types::data_tier::CHAT_TEXT_ONLY, [
        "This model may only receive the text of a chat. Choose another model, or change this under Permissions & Data.",
        "这个模型只能接收对话文字。请换一个模型，或在“权限与数据”中更改。", "這個模型只能接收對話文字。請換一個模型，或在「權限與資料」中變更。",
        "このモデルが受け取れるのはチャットの文章だけです。別のモデルを選ぶか、「権限とデータ」で変更してください。", "이 모델은 대화 텍스트만 받을 수 있습니다. 다른 모델을 선택하거나 ‘권한 및 데이터’에서 변경하세요.",
        "Dieses Modell darf nur den Text eines Chats erhalten. Wähle ein anderes Modell oder ändere das unter „Berechtigungen & Daten“.", "Este modelo solo puede recibir el texto de un chat. Elige otro o cámbialo en «Permisos y datos».",
        "Ce modèle ne peut recevoir que le texte d’une conversation. Choisissez-en un autre ou modifiez ce réglage dans « Permissions et données ».", "Эта модель может получать только текст чата. Выберите другую или измените это в разделе «Права и данные».",
    ]),
    ("the agent stopped before it finished", [
        "The agent stopped before it finished.", "代理未完成就停止了。", "代理未完成就停止了。",
        "エージェントは完了前に停止しました。", "에이전트가 끝나기 전에 멈췄습니다.",
        "Der Agent wurde beendet, bevor er fertig war.", "El agente se detuvo antes de terminar.",
        "L’agent s’est arrêté avant d’avoir terminé.", "Агент остановился, не закончив работу.",
    ]),
    ("{} stopped unexpectedly ({})", [
        "{} stopped unexpectedly ({}).", "{} 意外退出（{}）。", "{} 意外結束（{}）。", "{} が予期せず終了しました（{}）。", "{}이(가) 예기치 않게 종료되었습니다({}).",
        "{} wurde unerwartet beendet ({}).", "{} se cerró inesperadamente ({}).", "{} s’est arrêté de façon inattendue ({}).", "{} неожиданно завершил работу ({}).",
    ]),
    ("{}. Nola needs a newer version of {}", [
        "{}. Nola needs a newer version of {}.", "{}。Nola 需要更新版本的 {}。", "{}。Nola 需要較新版本的 {}。", "{}。Nola には新しいバージョンの {} が必要です。", "{}. Nola에는 더 새로운 버전의 {}이(가) 필요합니다.",
        "{}. Nola braucht eine neuere Version von {}.", "{}. Nola necesita una versión más reciente de {}.", "{}. Nola a besoin d’une version plus récente de {}.", "{}. Nola нужна более новая версия {}.",
    ]),
    ("{} stopped unexpectedly", [
        "{} stopped unexpectedly.", "{} 意外退出。", "{} 意外結束。", "{} が予期せず終了しました。", "{}이(가) 예기치 않게 종료되었습니다.",
        "{} wurde unerwartet beendet.", "{} se cerró inesperadamente.", "{} s’est arrêté de façon inattendue.", "{} неожиданно завершил работу.",
    ]),
    ("{} gave no reply. Check that it is signed in and that its model works", [
        "{} gave no reply. Check that it is signed in and that its model works.", "{} 没有回复。请检查它是否已登录、所用模型是否可用。", "{} 沒有回覆。請檢查它是否已登入、所用模型是否可用。",
        "{} から返答がありません。サインインの状態とモデルが使えるかを確認してください。", "{}이(가) 답하지 않았습니다. 로그인 상태와 모델을 사용할 수 있는지 확인하세요.",
        "{} hat nicht geantwortet. Prüfe, ob du dort angemeldet bist und das Modell funktioniert.", "{} no respondió. Comprueba que tenga la sesión iniciada y que su modelo funcione.",
        "{} n’a pas répondu. Vérifiez qu’il est connecté et que son modèle fonctionne.", "{} не дал ответа. Проверьте, выполнен ли в нём вход и работает ли его модель.",
    ]),
    ("{} gave no reply: {}", [
        "{} gave no reply: {}", "{} 没有回复：{}", "{} 沒有回覆：{}", "{} から返答がありません：{}", "{}이(가) 답하지 않았습니다: {}",
        "{} hat nicht geantwortet: {}", "{} no respondió: {}", "{} n’a pas répondu : {}", "{} не дал ответа: {}",
    ]),
    ("{} ended its turn without a reply ({})", [
        "{} ended without a reply ({}).", "{} 没有回复就结束了（{}）。", "{} 沒有回覆就結束了（{}）。", "{} は返答せずに終了しました（{}）。", "{}이(가) 답하지 않고 끝났습니다({}).",
        "{} hat ohne Antwort aufgehört ({}).", "{} terminó sin responder ({}).", "{} s’est arrêté sans répondre ({}).", "{} завершил работу без ответа ({}).",
    ]),
    ("{} does not answer", [
        "{} does not answer.", "{} 没有响应。", "{} 沒有回應。", "{} が応答しません。", "{}이(가) 응답하지 않습니다.",
        "{} reagiert nicht.", "{} no responde.", "{} ne répond pas.", "{} не отвечает.",
    ]),
    ("{} did not open a conversation", [
        "{} could not start a conversation.", "{} 无法开始对话。", "{} 無法開始對話。", "{} が会話を開始できませんでした。", "{}이(가) 대화를 시작하지 못했습니다.",
        "{} konnte keine Unterhaltung beginnen.", "{} no pudo iniciar una conversación.", "{} n’a pas pu démarrer de conversation.", "{} не удалось начать беседу.",
    ]),
    ("{} is not logged in. {}", [
        "{} is not signed in. {}", "{} 尚未登录。{}", "{} 尚未登入。{}", "{} にサインインしていません。{}", "{}에 로그인되어 있지 않습니다. {}",
        "Bei {} ist niemand angemeldet. {}", "{} no tiene la sesión iniciada. {}", "{} n’est pas connecté. {}", "В {} не выполнен вход. {}",
    ]),
    ("{} does not offer the model {}: {}", [
        "{} does not offer the model {}: {}", "{} 不提供模型 {}：{}", "{} 不提供模型 {}：{}", "{} ではモデル {} を使えません：{}", "{}에서는 {} 모델을 사용할 수 없습니다: {}",
        "{} bietet das Modell {} nicht an: {}", "{} no ofrece el modelo {}: {}", "{} ne propose pas le modèle {} : {}", "{} не предлагает модель {}: {}",
    ]),
    ("Codex closed the connection before it finished", [
        "Codex stopped before it finished.", "Codex 在完成前就退出了。", "Codex 在完成前就結束了。", "Codex は完了前に終了しました。", "Codex가 작업을 마치기 전에 종료되었습니다.",
        "Codex wurde vor dem Abschluss beendet.", "Codex se cerró antes de terminar.", "Codex s’est arrêté avant d’avoir terminé.", "Codex завершил работу раньше времени.",
    ]),
    ("the model returned an empty reply", [
        "The model returned an empty reply.", "模型没有返回内容。", "模型沒有回傳內容。",
        "モデルから空の返答が返されました。", "모델이 빈 답변을 보냈습니다.",
        "Das Modell hat eine leere Antwort gegeben.", "El modelo devolvió una respuesta vacía.",
        "Le modèle a renvoyé une réponse vide.", "Модель вернула пустой ответ.",
    ]),
    ("the agent repeated itself without progress and was stopped", [
        "The agent repeated itself without progress and was stopped.", "代理一直重复而没有进展，已停止。", "代理一直重複而沒有進展，已停止。",
        "エージェントが進展なく同じ操作を繰り返したため停止しました。", "에이전트가 진전 없이 같은 동작을 반복해 중지했습니다.",
        "Der Agent hat sich ohne Fortschritt wiederholt und wurde beendet.", "El agente se repetía sin avanzar y se detuvo.",
        "L’agent se répétait sans avancer et a été arrêté.", "Агент повторял одно и то же без результата и был остановлен.",
    ]),
    (COPY_IS_GONE, [
        "The folder with this result was deleted. Continue the task to do it again, or discard it.",
        "保存此成果的文件夹已被删除。可点“继续”重新完成，或放弃该任务。", "保存此成果的資料夾已被刪除。可點「繼續」重新完成，或捨棄該任務。",
        "この成果のフォルダが削除されています。「続ける」でやり直すか、破棄してください。", "이 결과가 있던 폴더가 삭제되었습니다. ‘계속’으로 다시 하거나 버리세요.",
        "Der Ordner mit diesem Ergebnis wurde gelöscht. Setze die Aufgabe fort, um sie neu zu erledigen, oder verwirf sie.", "La carpeta de este resultado se eliminó. Continúa la tarea para rehacerla o descártala.",
        "Le dossier de ce résultat a été supprimé. Continuez la tâche pour la refaire, ou abandonnez-la.", "Папка с этим результатом удалена. Продолжите задачу, чтобы сделать её заново, или отбросьте её.",
    ]),
    ("exit code {}", ["exit code {}", "退出码 {}", "結束代碼 {}", "終了コード {}", "종료 코드 {}", "Exit-Code {}", "código de salida {}", "code de sortie {}", "код выхода {}"]),
    ("signal {}", ["signal {}", "信号 {}", "訊號 {}", "シグナル {}", "시그널 {}", "Signal {}", "señal {}", "signal {}", "сигнал {}"]),
    ("Provider returned HTTP {}: {}", [
        "Provider returned HTTP {}: {}", "模型服务返回 HTTP {}：{}", "模型服務傳回 HTTP {}：{}", "モデルサービスが HTTP {} を返しました：{}", "모델 서비스가 HTTP {}을(를) 반환했습니다: {}",
        "Der Anbieter meldet HTTP {}: {}", "El proveedor devolvió HTTP {}: {}", "Le fournisseur a renvoyé HTTP {} : {}", "Поставщик вернул HTTP {}: {}",
    ]),
    ("Provider returned HTTP {}.", [
        "Provider returned HTTP {}.", "模型服务返回 HTTP {}。", "模型服務傳回 HTTP {}。", "モデルサービスが HTTP {} を返しました。", "모델 서비스가 HTTP {}을(를) 반환했습니다.",
        "Der Anbieter meldet HTTP {}.", "El proveedor devolvió HTTP {}.", "Le fournisseur a renvoyé HTTP {}.", "Поставщик вернул HTTP {}.",
    ]),
    ("Network request timed out: {}. Check your connection or provider latency.", [
        "The network request timed out: {}. Check your connection and try again.", "网络请求超时：{}。请检查网络后重试。", "網路請求逾時：{}。請檢查網路後重試。",
        "ネットワーク要求がタイムアウトしました：{}。接続を確認して再試行してください。", "네트워크 요청 시간이 초과되었습니다: {}. 연결을 확인한 후 다시 시도하세요.",
        "Zeitüberschreitung im Netzwerk: {}. Prüfe die Verbindung und versuche es erneut.", "La solicitud de red tardó demasiado: {}. Comprueba la conexión y vuelve a intentarlo.",
        "La requête réseau a expiré : {}. Vérifiez la connexion et réessayez.", "Истекло время сетевого запроса: {}. Проверьте подключение и повторите попытку.",
    ]),
    ("Could not connect to model provider: {}. Check network, proxy, and endpoint URL.", [
        "Could not connect to the model provider: {}. Check the network, the proxy and the address.", "无法连接模型服务：{}。请检查网络、代理和服务地址。", "無法連線至模型服務：{}。請檢查網路、代理伺服器和服務位址。",
        "モデルサービスに接続できません：{}。ネットワーク、プロキシ、接続先 URL を確認してください。", "모델 서비스에 연결할 수 없습니다: {}. 네트워크, 프록시, 서비스 주소를 확인하세요.",
        "Keine Verbindung zum Modellanbieter: {}. Prüfe Netzwerk, Proxy und Adresse.", "No se pudo conectar con el proveedor del modelo: {}. Comprueba la red, el proxy y la dirección.",
        "Connexion au fournisseur du modèle impossible : {}. Vérifiez le réseau, le proxy et l’adresse.", "Не удалось подключиться к поставщику модели: {}. Проверьте сеть, прокси и адрес.",
    ]),
    ("Network error: {}", ["Network error: {}", "网络错误：{}", "網路錯誤：{}", "ネットワークエラー：{}", "네트워크 오류: {}", "Netzwerkfehler: {}", "Error de red: {}", "Erreur réseau : {}", "Ошибка сети: {}"]),
    ("Stream I/O error: {}", [
        "The connection broke off: {}", "连接中断：{}", "連線中斷：{}", "接続が切れました：{}", "연결이 끊어졌습니다: {}", "Die Verbindung brach ab: {}", "La conexión se interrumpió: {}", "La connexion a été interrompue : {}", "Соединение прервано: {}",
    ]),
    ("Provider stream error: {}", [
        "The model provider reported an error: {}", "模型服务返回错误：{}", "模型服務傳回錯誤：{}", "モデルサービスがエラーを返しました：{}", "모델 서비스가 오류를 반환했습니다: {}",
        "Der Modellanbieter meldet einen Fehler: {}", "El proveedor del modelo devolvió un error: {}", "Le fournisseur du modèle a signalé une erreur : {}", "Поставщик модели сообщил об ошибке: {}",
    ]),
    ("Invalid JSON response from provider: {}", [
        "The model provider sent an unreadable reply: {}", "模型服务的回复无法解析：{}", "模型服務的回覆無法解析：{}", "モデルサービスの応答を読み取れません：{}", "모델 서비스의 응답을 읽을 수 없습니다: {}",
        "Die Antwort des Modellanbieters ist nicht lesbar: {}", "No se pudo leer la respuesta del proveedor del modelo: {}", "Réponse illisible du fournisseur du modèle : {}", "Не удалось разобрать ответ поставщика модели: {}",
    ]),
    ("Media attachment error: {}", [
        "The attachment cannot be sent: {}", "附件无法发送：{}", "附件無法傳送：{}", "添付ファイルを送信できません：{}", "첨부 파일을 보낼 수 없습니다: {}",
        "Der Anhang lässt sich nicht senden: {}", "No se puede enviar el archivo adjunto: {}", "La pièce jointe ne peut pas être envoyée : {}", "Не удалось отправить вложение: {}",
    ]),
    ("Model entered a repetitive reasoning loop and was stopped.", [
        "The model repeated itself and was stopped.", "模型陷入重复，已停止。", "模型陷入重複，已停止。", "モデルが同じ内容を繰り返したため停止しました。", "모델이 같은 내용을 반복하여 중지했습니다.",
        "Das Modell wiederholte sich und wurde gestoppt.", "El modelo se repetía y se detuvo.", "Le modèle se répétait et a été arrêté.", "Модель повторялась и была остановлена.",
    ]),
    ("Storage error: {}", [
        "Nola could not read or save its data: {}", "Nola 无法读取或保存数据：{}", "Nola 無法讀取或儲存資料：{}", "Nola がデータを読み書きできませんでした：{}", "Nola가 데이터를 읽거나 저장할 수 없습니다: {}",
        "Nola konnte Daten nicht lesen oder speichern: {}", "Nola no pudo leer o guardar sus datos: {}", "Nola n’a pas pu lire ou enregistrer ses données : {}", "Nola не удалось прочитать или сохранить данные: {}",
    ]),
    ("The saved state of this conversation is unreadable: {}", [
        "The saved state of this conversation is unreadable: {}", "这个对话保存的状态无法读取：{}", "這個對話儲存的狀態無法讀取：{}", "この会話の保存状態を読み取れません：{}", "이 대화의 저장된 상태를 읽을 수 없습니다: {}",
        "Der gespeicherte Stand dieser Unterhaltung ist nicht lesbar: {}", "No se puede leer el estado guardado de esta conversación: {}", "L’état enregistré de cette conversation est illisible : {}", "Не удалось прочитать сохранённое состояние беседы: {}",
    ]),
    ("This conversation was changed from another window at the same time. Reload it and try again.", [
        "This conversation was changed from another window at the same time. Reload it and try again.", "这个对话同时在另一个窗口中被修改，请刷新后重试。", "這個對話同時在另一個視窗中被修改，請重新整理後重試。",
        "この会話は同時に別のウィンドウで変更されました。再読み込みして再試行してください。", "이 대화가 동시에 다른 창에서 변경되었습니다. 새로 고친 후 다시 시도하세요.",
        "Diese Unterhaltung wurde gleichzeitig in einem anderen Fenster geändert. Lade sie neu und versuche es erneut.", "Esta conversación se modificó a la vez desde otra ventana. Vuelve a cargarla e inténtalo de nuevo.",
        "Cette conversation a été modifiée en même temps depuis une autre fenêtre. Rechargez-la puis réessayez.", "Эту беседу одновременно изменили в другом окне. Обновите её и повторите попытку.",
    ]),
    ("the follow-up has no text", [
        "The follow-up has no text.", "继续指令不能为空。", "繼續指令不能為空。",
        "続ける指示が空です。", "이어서 보낼 내용이 비어 있습니다.",
        "Die Folgeanweisung enthält keinen Text.", "La instrucción de seguimiento no tiene texto.",
        "La consigne de suivi est vide.", "Текст продолжения пуст.",
    ]),
    ("this task has not started yet", [
        "This task has not started yet.", "此任务尚未开始。", "此任務尚未開始。",
        "このタスクはまだ開始されていません。", "이 작업은 아직 시작되지 않았습니다.",
        "Diese Aufgabe hat noch nicht begonnen.", "Esta tarea aún no ha empezado.",
        "Cette tâche n’a pas encore commencé.", "Эта задача ещё не началась.",
    ]),
    ("this task is still running. Wait for it, or cancel the run first", [
        "This task is still running. Wait for it, or cancel the run first.", "此任务仍在运行。请等待其完成，或先停止本轮任务。", "此任務仍在執行。請等待其完成，或先停止本輪任務。",
        "このタスクは実行中です。完了を待つか、先に実行を中止してください。", "이 작업은 아직 실행 중입니다. 끝날 때까지 기다리거나 먼저 실행을 중지하세요.",
        "Diese Aufgabe läuft noch. Warte ab oder brich den Lauf zuerst ab.", "Esta tarea sigue en curso. Espera a que termine o detén primero la ejecución.",
        "Cette tâche est encore en cours. Attendez sa fin ou arrêtez d’abord l’exécution.", "Эта задача ещё выполняется. Дождитесь завершения или сначала остановите запуск.",
    ]),
    ("this result is already in the workspace. Undo it with Git instead", [
        "This result is already in the workspace. Undo it with Git instead.", "此成果已合并进工作区。请改用 Git 撤销。", "此成果已合併進工作區。請改用 Git 復原。",
        "この成果はすでにワークスペースにマージされています。Git で元に戻してください。", "이 결과는 이미 작업 공간에 병합되었습니다. Git으로 되돌리세요.",
        "Dieses Ergebnis ist bereits im Arbeitsbereich. Mache es stattdessen mit Git rückgängig.", "Este resultado ya está en el espacio de trabajo. Deshazlo con Git.",
        "Ce résultat est déjà dans l’espace de travail. Annulez-le plutôt avec Git.", "Этот результат уже в рабочей области. Отмените его через Git.",
    ]),
    ("this work item has no changes to merge", [
        "This task has no changes to merge.", "此任务没有可合并的改动。", "此任務沒有可合併的變更。",
        "このタスクにはマージする変更がありません。", "이 작업에는 병합할 변경 사항이 없습니다.",
        "Diese Aufgabe hat keine Änderungen zum Zusammenführen.", "Esta tarea no tiene cambios para fusionar.",
        "Cette tâche n’a aucune modification à fusionner.", "У этой задачи нет изменений для слияния.",
    ]),
    ("not allowed: {}", [
        "Not allowed: {}", "不被允许：{}", "不被允許：{}",
        "許可されていません: {}", "허용되지 않음: {}",
        "Nicht erlaubt: {}", "No permitido: {}",
        "Non autorisé : {}", "Не разрешено: {}",
    ]),
    ("the task crashed: {}", [
        "The task crashed: {}", "任务异常退出：{}", "任務異常結束：{}",
        "タスクが異常終了しました: {}", "작업이 비정상 종료되었습니다: {}",
        "Die Aufgabe ist abgestürzt: {}", "La tarea falló inesperadamente: {}",
        "La tâche s’est interrompue brutalement : {}", "Задача аварийно завершилась: {}",
    ]),
    ("{} failed: {}", ["{} failed: {}", "{} 出错：{}", "{} 發生錯誤：{}", "{} でエラーが発生しました：{}", "{} 오류: {}", "{} ist fehlgeschlagen: {}", "{} falló: {}", "{} a échoué : {}", "{}: ошибка: {}"]),
    // Why a message was not taken at all.
    ("workspace_unavailable", [
        "The folder of this conversation is not there any more. Choose another folder.", "这个会话的文件夹已不在原处。请另选一个文件夹。", "這個對話的資料夾已不在原處。請另選一個資料夾。",
        "この会話のフォルダーが見つかりません。別のフォルダーを選んでください。", "이 대화의 폴더를 찾을 수 없습니다. 다른 폴더를 선택하세요.",
        "Der Ordner dieser Unterhaltung ist nicht mehr vorhanden. Wähle einen anderen Ordner.", "La carpeta de esta conversación ya no está. Elige otra carpeta.",
        "Le dossier de cette conversation n’est plus là. Choisissez un autre dossier.", "Папки этого разговора больше нет. Выберите другую папку.",
    ]),
    ("This Bot is paused.", [
        "This Bot is paused.", "这个 Bot 已暂停。", "這個 Bot 已暫停。", "この Bot は一時停止中です。", "이 Bot은 일시 중지되었습니다.",
        "Dieser Bot ist pausiert.", "Este Bot está en pausa.", "Ce Bot est en pause.", "Этот Bot приостановлен.",
    ]),
    ("External agent execution is disabled by security policy.", [
        "The security settings do not allow external agents.", "安全设置不允许使用外部代理。", "安全設定不允許使用外部代理。",
        "セキュリティ設定により外部エージェントは使えません。", "보안 설정에서 외부 에이전트를 허용하지 않습니다.",
        "Die Sicherheitseinstellungen erlauben keine externen Agenten.", "Los ajustes de seguridad no permiten agentes externos.",
        "Les réglages de sécurité n’autorisent pas les agents externes.", "Настройки безопасности не разрешают внешних агентов.",
    ]),
    ("chatgpt_plan_local_only", [
        "This model uses your ChatGPT plan and answers only on the computer itself.", "这个模型使用你的 ChatGPT 套餐，只能在电脑本机上使用。", "這個模型使用你的 ChatGPT 方案，只能在電腦本機上使用。",
        "このモデルは ChatGPT プランを使うため、コンピューター本体でのみ利用できます。", "이 모델은 ChatGPT 요금제를 사용하므로 컴퓨터에서 직접 사용할 때만 답합니다.",
        "Dieses Modell nutzt dein ChatGPT-Abo und antwortet nur am Computer selbst.", "Este modelo usa tu plan de ChatGPT y solo responde en el propio ordenador.",
        "Ce modèle utilise votre offre ChatGPT et ne répond que sur l’ordinateur lui-même.", "Эта модель использует ваш план ChatGPT и отвечает только на самом компьютере.",
    ]),
    ("model_not_configured", NO_MODEL), ("no model configured{}", NO_MODEL),
];

/// What went wrong at the model provider, and what to do about it. The code and the provider's own words stand between.
const PROVIDER_FAILURES: &[([&str; 9], [&str; 9])] = &[
    (["Authentication failed", "身份验证失败", "身分驗證失敗", "認証に失敗しました", "인증에 실패했습니다", "Anmeldung fehlgeschlagen", "Error de autenticación", "Échec de l’authentification", "Ошибка авторизации"],
     ["Check your API key or sign-in credentials.", "请检查 API 密钥或重新登录。", "請檢查 API 金鑰或重新登入。", "API キーまたはサインイン情報を確認してください。", "API 키 또는 로그인 정보를 확인하세요.",
      "Prüfe den API-Schlüssel oder melde dich erneut an.", "Comprueba la clave API o vuelve a iniciar sesión.", "Vérifiez la clé API ou reconnectez-vous.", "Проверьте ключ API или войдите снова."]),
    (["Access denied", "访问被拒绝", "存取遭拒", "アクセスが拒否されました", "접근이 거부되었습니다", "Zugriff verweigert", "Acceso denegado", "Accès refusé", "Доступ запрещён"],
     ["Verify API key permissions, billing, or account/region access.", "请检查密钥权限、账单，以及账号或地区是否可用。", "請檢查金鑰權限、帳單，以及帳號或地區是否可用。", "API キーの権限、請求、アカウントや地域の制限を確認してください。", "API 키 권한, 결제, 계정 또는 지역 제한을 확인하세요.",
      "Prüfe die Rechte des API-Schlüssels, die Abrechnung und den Zugang für Konto oder Region.", "Comprueba los permisos de la clave API, la facturación y el acceso de la cuenta o la región.",
      "Vérifiez les droits de la clé API, la facturation et l’accès du compte ou de la région.", "Проверьте права ключа API, оплату и доступность для аккаунта или региона."]),
    (["Model or endpoint not found", "找不到模型或接口", "找不到模型或端點", "モデルまたは接続先が見つかりません", "모델 또는 엔드포인트를 찾을 수 없습니다", "Modell oder Endpunkt nicht gefunden", "No se encontró el modelo o la dirección", "Modèle ou adresse introuvable", "Модель или адрес не найдены"],
     ["Check the configured model ID and provider base URL.", "请检查模型 ID 和服务地址。", "請檢查模型 ID 和服務位址。", "モデル ID と接続先 URL を確認してください。", "모델 ID와 서비스 주소를 확인하세요.",
      "Prüfe die Modell-ID und die Adresse des Anbieters.", "Comprueba el ID del modelo y la dirección del proveedor.", "Vérifiez l’identifiant du modèle et l’adresse du fournisseur.", "Проверьте ID модели и адрес поставщика."]),
    (["Provider request timed out", "模型服务响应超时", "模型服務回應逾時", "モデルサービスの応答がタイムアウトしました", "모델 서비스 응답 시간이 초과되었습니다", "Zeitüberschreitung beim Anbieter", "El proveedor tardó demasiado en responder", "Le fournisseur a mis trop de temps à répondre", "Истекло время ожидания ответа поставщика"],
     ["Please retry or check network connectivity.", "请重试，或检查网络连接。", "請重試，或檢查網路連線。", "再試行するか、ネットワーク接続を確認してください。", "다시 시도하거나 네트워크 연결을 확인하세요.",
      "Versuche es erneut oder prüfe die Netzwerkverbindung.", "Vuelve a intentarlo o comprueba la conexión de red.", "Réessayez ou vérifiez la connexion réseau.", "Повторите попытку или проверьте подключение к сети."]),
    (["Rate limit or quota exceeded", "请求过于频繁或额度已用完", "請求過於頻繁或額度已用完", "リクエスト数または利用枠の上限に達しました", "요청 한도 또는 할당량을 초과했습니다", "Anfragelimit oder Kontingent erschöpft", "Se superó el límite de solicitudes o la cuota", "Limite de requêtes ou quota dépassé", "Превышен лимит запросов или квота"],
     ["Wait a moment before retrying, or check your provider quota/plan.", "请稍后重试，或检查服务商的额度和套餐。", "請稍後重試，或檢查服務商的額度和方案。", "しばらく待って再試行するか、プロバイダーの利用枠を確認してください。", "잠시 후 다시 시도하거나 제공업체의 할당량과 요금제를 확인하세요.",
      "Warte kurz und versuche es erneut oder prüfe das Kontingent beim Anbieter.", "Espera un momento y vuelve a intentarlo, o revisa la cuota y el plan del proveedor.", "Patientez avant de réessayer, ou vérifiez le quota et l’offre du fournisseur.", "Подождите и повторите попытку или проверьте квоту и тариф у поставщика."]),
    (["Provider service temporarily unavailable", "模型服务暂时不可用", "模型服務暫時無法使用", "モデルサービスが一時的に利用できません", "모델 서비스를 일시적으로 사용할 수 없습니다", "Der Dienst des Anbieters ist vorübergehend nicht verfügbar", "El servicio del proveedor no está disponible por el momento", "Le service du fournisseur est momentanément indisponible", "Сервис поставщика временно недоступен"],
     ["This is an upstream outage or overload — please retry shortly.", "服务商故障或过载，请稍后重试。", "服務商故障或過載，請稍後重試。", "プロバイダー側の障害または過負荷です。しばらくしてから再試行してください。", "제공업체의 장애 또는 과부하입니다. 잠시 후 다시 시도하세요.",
      "Der Anbieter ist gestört oder überlastet. Versuche es in Kürze erneut.", "El proveedor tiene una avería o está saturado. Vuelve a intentarlo en breve.", "Le fournisseur est en panne ou surchargé. Réessayez dans un instant.", "У поставщика сбой или перегрузка. Повторите попытку чуть позже."]),
];

fn provider_failure(text: &str, locale: TuiLocale) -> Option<String> {
    let (what, hint) = PROVIDER_FAILURES.iter().find(|(what, _)| text.starts_with(what[0]))?;
    let between = text.strip_prefix(what[0])?.strip_suffix(hint[0])?;
    let (values, shape) = match values_in(" (HTTP {}): {}. ", between) {
        Some(values) => (values, locale.pick(["{} (HTTP {}): {}. {}", "{}（HTTP {}）：{}。{}", "{}（HTTP {}）：{}。{}", "{}（HTTP {}）：{}。{}", "{}(HTTP {}): {}. {}",
            "{} (HTTP {}): {}. {}", "{} (HTTP {}): {}. {}", "{} (HTTP {}) : {}. {}", "{} (HTTP {}): {}. {}"])),
        None => (values_in(" (HTTP {}). ", between)?, locale.pick(["{} (HTTP {}). {}", "{}（HTTP {}）。{}", "{}（HTTP {}）。{}", "{}（HTTP {}）。{}", "{}(HTTP {}). {}",
            "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}", "{} (HTTP {}). {}"])),
    };
    let mut parts = std::iter::once(locale.pick(*what)).chain(values).chain(std::iter::once(locale.pick(*hint)));
    Some(shape.split("{}").map(|words| words.to_owned() + parts.next().unwrap_or_default()).collect())
}

/// The reason in the reader's language. Text of an agent or of Git stays as it is.
pub(crate) fn explain(text: &str, locale: TuiLocale) -> String {
    if let Some(shown) = provider_failure(text, locale) { return shown; }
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

// SPDX-License-Identifier: AGPL-3.0-only
//! What people see of dispatched work. Every client shows these texts, tones and
//! actions as they are, so that a state never reads differently on two devices.

use super::*;

/// Reasons written by this module, with the words around one inserted name, path or number.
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
    (workspace::COPY_IS_GONE, [
        "The folder with this result was deleted. Continue the task to do it again, or discard it.",
        "保存此成果的文件夹已被删除。可点“继续”重新完成，或放弃该任务。", "保存此成果的資料夾已被刪除。可點「繼續」重新完成，或捨棄該任務。",
        "この成果のフォルダが削除されています。「続ける」でやり直すか、破棄してください。", "이 결과가 있던 폴더가 삭제되었습니다. ‘계속’으로 다시 하거나 버리세요.",
        "Der Ordner mit diesem Ergebnis wurde gelöscht. Setze die Aufgabe fort, um sie neu zu erledigen, oder verwirf sie.", "La carpeta de este resultado se eliminó. Continúa la tarea para rehacerla o descártala.",
        "Le dossier de ce résultat a été supprimé. Continuez la tâche pour la refaire, ou abandonnez-la.", "Папка с этим результатом удалена. Продолжите задачу, чтобы сделать её заново, или отбросьте её.",
    ]),
    ("exit code {}", ["exit code {}", "退出码 {}", "結束代碼 {}", "終了コード {}", "종료 코드 {}", "Exit-Code {}", "código de salida {}", "code de sortie {}", "код выхода {}"]),
    ("signal {}", ["signal {}", "信号 {}", "訊號 {}", "シグナル {}", "시그널 {}", "Signal {}", "señal {}", "signal {}", "сигнал {}"]),
    ("{} failed: {}", ["{} failed: {}", "{} 出错：{}", "{} 發生錯誤：{}", "{} でエラーが発生しました：{}", "{} 오류: {}", "{} ist fehlgeschlagen: {}", "{} falló: {}", "{} a échoué : {}", "{}: ошибка: {}"]),
];

/// The reason in the reader's language. Text of an agent or of Git stays as it is.
pub(crate) fn explain(text: &str, locale: TuiLocale) -> String {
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
fn values_in<'a>(pattern: &str, text: &'a str) -> Option<Vec<&'a str>> {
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

fn status(status: WorkItemStatus, locale: TuiLocale) -> (&'static str, &'static str) {
    use WorkItemStatus::*;
    let (tone, rows) = match status {
        Queued => ("muted", ["Queued", "排队中", "排隊中", "待機中", "대기 중", "In Warteschlange", "En cola", "En file d’attente", "В очереди"]),
        WaitingQuota => ("waiting", ["Waiting for quota", "等待额度", "等待額度", "利用枠の回復待ち", "한도 대기 중", "Wartet auf Kontingent", "Esperando cuota", "En attente de quota", "Ждёт лимита"]),
        Running => ("active", ["Running", "运行中", "執行中", "実行中", "실행 중", "Läuft", "En ejecución", "En cours", "Выполняется"]),
        Verifying => ("active", ["Checking", "检查中", "檢查中", "検証中", "확인 중", "Wird geprüft", "Comprobando", "Vérification", "Проверяется"]),
        ReadyToMerge => ("attention", ["Ready to merge", "待合并", "待合併", "マージ可能", "병합 대기", "Bereit zum Zusammenführen", "Listo para fusionar", "Prêt à fusionner", "Готово к слиянию"]),
        Completed => ("success", ["Completed", "已完成", "已完成", "完了", "완료됨", "Abgeschlossen", "Completado", "Terminé", "Завершено"]),
        Merged => ("success", ["Merged", "已合并", "已合併", "マージ済み", "병합됨", "Zusammengeführt", "Fusionado", "Fusionné", "Объединено"]),
        Discarded => ("muted", ["Discarded", "已放弃", "已捨棄", "破棄済み", "버림", "Verworfen", "Descartado", "Abandonné", "Отброшено"]),
        Failed => ("danger", ["Failed", "失败", "失敗", "失敗", "실패", "Fehlgeschlagen", "Fallido", "Échoué", "Ошибка"]),
        Cancelled => ("muted", ["Cancelled", "已取消", "已取消", "キャンセル済み", "취소됨", "Abgebrochen", "Cancelado", "Annulé", "Отменено"]),
    };
    (tone, locale.pick(rows))
}

pub(crate) fn item_status(value: WorkItemStatus, locale: TuiLocale) -> &'static str { status(value, locale).1 }

fn run_view(run: &OrchestrationRun, items: &[WorkItem], locale: TuiLocale) -> Value {
    let (tone, label) = match run.status {
        OrchestrationRunStatus::Running => status(WorkItemStatus::Running, locale),
        // The agents are done, but the project does not have their work yet.
        OrchestrationRunStatus::Completed if items.iter().any(|item| item.status == WorkItemStatus::ReadyToMerge) => status(WorkItemStatus::ReadyToMerge, locale),
        OrchestrationRunStatus::Completed => status(WorkItemStatus::Completed, locale),
        OrchestrationRunStatus::Failed => status(WorkItemStatus::Failed, locale),
        OrchestrationRunStatus::Cancelled => status(WorkItemStatus::Cancelled, locale),
        OrchestrationRunStatus::PartialFailed => ("danger", locale.pick([
            "Partly failed", "部分失败", "部分失敗", "一部失敗", "일부 실패", "Teilweise fehlgeschlagen", "Fallo parcial", "Échec partiel", "Частично с ошибкой"])),
    };
    let done = items.iter().filter(|item| item.status.is_terminal_for_run()).count();
    json!({
        "status": label, "tone": tone,
        "count": (run.status == OrchestrationRunStatus::Running && items.len() > 1).then(|| format!("{done}/{}", items.len())),
        "actions": if run.status == OrchestrationRunStatus::Running { vec![action("cancel", locale)] } else { vec![] },
    })
}

fn progress(item: &WorkItem, items: &[WorkItem], locale: TuiLocale) -> Option<String> {
    let state = &item.state;
    match item.status {
        WorkItemStatus::Running => {
            let steps = (state.steps > 0).then(|| locale.pick([
                "{} steps", "{} 步", "{} 步", "{} ステップ", "{}단계", "{} Schritte", "{} pasos", "{} étapes", "Шагов: {}",
            ]).replace("{}", &state.steps.to_string()));
            let parts: Vec<String> = state.active_tool.iter().map(|tool| locale.tool_label(tool).to_owned()).chain(steps).collect();
            (!parts.is_empty()).then(|| parts.join(" · "))
        }
        WorkItemStatus::Queued if state.retry_at_ms.is_none() => {
            let waits_for = items.iter().find(|dep| item.depends_on.contains(&dep.id) && !dep.status.is_dependency_satisfied())?;
            Some(locale.pick([
                "Waits for “{}”", "等待“{}”", "等待「{}」", "「{}」の完了待ち", "‘{}’ 완료 대기", "Wartet auf „{}“", "Espera a «{}»", "Attend « {} »", "Ждёт «{}»",
            ]).replace("{}", &waits_for.title))
        }
        _ => None,
    }
}

fn notice(item: &WorkItem, locale: TuiLocale) -> Option<Value> {
    let reason = item.error.as_deref().map(str::trim).filter(|text| !text.is_empty());
    if let Some(at) = item.state.retry_at_ms {
        let text = if item.status == WorkItemStatus::WaitingQuota {
            locale.pick([
                "The usage limit is reached. Continues automatically.", "额度已用完，恢复后自动继续。", "額度已用完，恢復後自動繼續。",
                "利用上限に達しました。回復後に自動で続行します。", "사용 한도에 도달했습니다. 회복되면 자동으로 계속합니다.",
                "Das Nutzungslimit ist erreicht. Es geht automatisch weiter.", "Se alcanzó el límite de uso. Continuará automáticamente.",
                "La limite d’utilisation est atteinte. La tâche reprendra automatiquement.", "Лимит исчерпан. Работа продолжится автоматически.",
            ])
        } else {
            locale.pick([
                "The connection failed. Tries again automatically.", "连接中断，将自动重试。", "連線中斷，將自動重試。",
                "接続に失敗しました。自動で再試行します。", "연결에 실패했습니다. 자동으로 다시 시도합니다.",
                "Die Verbindung ist fehlgeschlagen. Ein neuer Versuch folgt automatisch.", "Falló la conexión. Se reintentará automáticamente.",
                "La connexion a échoué. Nouvel essai automatique.", "Соединение прервано. Попытка повторится автоматически.",
            ])
        };
        return Some(json!({"text": text, "tone": "waiting", "at_ms": at, "detail": reason}));
    }
    // A stopped run explains itself in its status.
    let tone = if item.status == WorkItemStatus::Cancelled { "muted" } else { "danger" };
    reason.map(|text| json!({"text": explain(text, locale), "tone": tone}))
}

/// A button with its words. `confirm` is asked first when work stops or is lost.
pub(crate) fn action(name: &str, locale: TuiLocale) -> Value {
    let label = locale.pick(match name {
        "merge" => ["Merge", "合并", "合併", "マージ", "병합", "Zusammenführen", "Fusionar", "Fusionner", "Слить"],
        "diff" => ["View changes", "查看改动", "檢視變更", "変更を表示", "변경 내용 보기", "Änderungen anzeigen", "Ver cambios", "Voir les modifications", "Показать изменения"],
        "continue" => ["Continue", "继续", "繼續", "続ける", "계속", "Fortsetzen", "Continuar", "Continuer", "Продолжить"],
        "discard" => ["Discard", "放弃", "捨棄", "破棄", "버리기", "Verwerfen", "Descartar", "Abandonner", "Отбросить"],
        "cancel" => ["Stop", "停止", "停止", "停止", "중지", "Stoppen", "Detener", "Arrêter", "Остановить"],
        "read" => ["Mark read", "标为已读", "標為已讀", "既読にする", "읽음으로 표시", "Als gelesen markieren", "Marcar como leído", "Marquer comme lu", "Прочитано"],
        _ => ["Open conversation", "打开会话", "開啟對話", "会話を開く", "대화 열기", "Unterhaltung öffnen", "Abrir conversación", "Ouvrir la conversation", "Открыть беседу"],
    });
    let confirm = match name {
        "discard" => json!({
            "title": locale.pick(["Discard this result?", "放弃这项成果？", "捨棄這項成果？", "この成果を破棄しますか？", "이 결과를 버릴까요?",
                "Dieses Ergebnis verwerfen?", "¿Descartar este resultado?", "Abandonner ce résultat ?", "Отбросить этот результат?"]),
            "text": locale.pick([
                "Its changes that are not merged will be deleted. This can’t be undone.", "其中尚未合并的改动会被删除，无法恢复。", "其中尚未合併的變更會被刪除，無法復原。",
                "マージされていない変更は削除され、元に戻せません。", "병합하지 않은 변경 내용이 삭제되며 되돌릴 수 없습니다.",
                "Nicht zusammengeführte Änderungen werden gelöscht. Das lässt sich nicht rückgängig machen.",
                "Se eliminarán los cambios sin fusionar. No se puede deshacer.", "Ses modifications non fusionnées seront supprimées. Cette action est irréversible.",
                "Неслитые изменения будут удалены. Это действие необратимо."]),
        }),
        "cancel" => json!({
            "title": locale.pick(["Stop this work?", "停止这些任务？", "停止這些任務？", "この作業を停止しますか？", "이 작업을 중지할까요?",
                "Diese Arbeit stoppen?", "¿Detener este trabajo?", "Arrêter ce travail ?", "Остановить эту работу?"]),
            "text": locale.pick([
                "Running tasks stop. Changes made so far are kept, and you can continue later.", "正在运行的任务会停下，已有的改动会保留，之后可以继续。",
                "執行中的任務會停止，已有的變更會保留，之後可以繼續。", "実行中のタスクは停止します。これまでの変更は残り、後で続けられます。",
                "실행 중인 작업이 중지됩니다. 지금까지의 변경 내용은 유지되며 나중에 계속할 수 있습니다.",
                "Laufende Aufgaben werden beendet. Bisherige Änderungen bleiben erhalten und lassen sich später fortsetzen.",
                "Las tareas en curso se detienen. Los cambios hechos se conservan y puedes continuar más tarde.",
                "Les tâches en cours s’arrêtent. Les modifications déjà faites sont conservées et vous pourrez continuer plus tard.",
                "Выполняемые задачи остановятся. Уже внесённые изменения сохранятся, работу можно продолжить позже."]),
        }),
        _ => Value::Null,
    };
    json!({"id": name, "label": label, "confirm": confirm})
}

fn actions(item: &WorkItem, locale: TuiLocale) -> Vec<Value> {
    use WorkItemStatus::*;
    let has_copy = item.worktree_path.is_some();
    let ended = item.status.is_terminal_for_run();
    [
        ("merge", item.status == ReadyToMerge),
        ("diff", has_copy && (item.state.files_changed > 0 || item.status == ReadyToMerge)),
        ("continue", ended && item.status != Discarded),
        // A failure without a copy can still be put aside.
        ("discard", ended && (has_copy || item.status == Failed) && !matches!(item.status, Merged | Discarded)),
    ].into_iter().filter(|(_, offered)| *offered).map(|(name, _)| {
        let mut shown = action(name, locale);
        if !has_copy { shown["confirm"] = Value::Null; }
        shown
    }).collect()
}

fn item_view(item: &WorkItem, items: &[WorkItem], locale: TuiLocale) -> Value {
    let (tone, label) = status(item.status, locale);
    let files = (item.state.files_changed > 0 && item.status != WorkItemStatus::Discarded).then(|| locale.pick([
        "{} files", "{} 个文件", "{} 個檔案", "{} ファイル", "파일 {}개", "{} Dateien", "{} archivos", "{} fichiers", "Файлов: {}",
    ]).replace("{}", &item.state.files_changed.to_string()));
    let agent = item.expert_name.clone().unwrap_or_else(|| crate::execution_backends::agent_name(&item.backend).to_owned());
    json!({
        "status": label, "tone": tone, "agent": agent, "progress": progress(item, items, locale),
        "files": files, "notice": notice(item, locale), "actions": actions(item, locale),
    })
}

/// Tasks of several runs in the order given, as one flat list holds them. Each names the state of its run.
pub(super) fn listed(runs: &[OrchestrationRun], items: &[WorkItem], locale: TuiLocale) -> Vec<Value> {
    let run_views: HashMap<&str, Value> = runs.iter().map(|run| {
        let own: Vec<WorkItem> = items.iter().filter(|item| item.run_id == run.id).cloned().collect();
        let mut shown = run_view(run, &own, locale);
        shown["title"] = json!(run.title);
        (run.id.as_str(), shown)
    }).collect();
    items.iter().map(|item| {
        let mut shown = item_view(item, items, locale);
        shown["insertions"] = json!(item.state.insertions);
        shown["deletions"] = json!(item.state.deletions);
        shown["run"] = run_views.get(item.run_id.as_str()).cloned().unwrap_or(Value::Null);
        shown
    }).collect()
}

/// A run with its items, as the clients list it.
pub(crate) fn present(run: &OrchestrationRun, items: &[WorkItem], locale: TuiLocale) -> Value {
    let with_view = |mut record: Value, view: Value| { record["view"] = view; record };
    json!({
        "run": with_view(json!(run), run_view(run, items, locale)),
        "work_items": items.iter().map(|item| with_view(json!(item), item_view(item, items, locale))).collect::<Vec<_>>(),
    })
}

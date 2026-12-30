// SPDX-License-Identifier: AGPL-3.0-only
//! What people see of dispatched work. Every client shows these texts, tones and
//! actions as they are, so that a state never reads differently on two devices.

use super::*;

fn status(status: WorkItemStatus, locale: TuiLocale) -> (&'static str, &'static str) {
    use WorkItemStatus::*;
    let (tone, rows) = match status {
        Queued => ("muted", ["Queued", "排队中", "排隊中", "待機中", "대기 중", "In Warteschlange", "En cola", "En file d’attente", "В очереди", "Na fila", "في قائمة الانتظار", "In coda", "कतार में", "Dalam antrean"]),
        WaitingQuota => ("waiting", ["Waiting for quota", "等待额度", "等待額度", "利用枠の回復待ち", "한도 대기 중", "Wartet auf Kontingent", "Esperando cuota", "En attente de quota", "Ждёт лимита", "Aguardando cota", "في انتظار الحصة", "In attesa della quota", "quota की प्रतीक्षा की जा रही है", "Menunggu kuota"]),
        Running => ("active", ["Running", "运行中", "執行中", "実行中", "실행 중", "Läuft", "En ejecución", "En cours", "Выполняется", "Em execução", "قيد التشغيل", "In esecuzione", "चल रहा है", "Berjalan"]),
        Verifying => ("active", ["Checking", "检查中", "檢查中", "検証中", "확인 중", "Wird geprüft", "Comprobando", "Vérification", "Проверяется", "Verificando", "جارٍ التحقق", "Verifica in corso", "जांच हो रही है", "Memeriksa"]),
        ReadyToMerge => ("attention", ["Ready to merge", "待合并", "待合併", "マージ可能", "병합 대기", "Bereit zum Zusammenführen", "Listo para fusionar", "Prêt à fusionner", "Готово к слиянию", "Pronto para mesclar", "جاهز للدمج", "Pronto per il merge", "मर्ज के लिए तैयार", "Siap digabungkan"]),
        Completed => ("success", ["Completed", "已完成", "已完成", "完了", "완료됨", "Abgeschlossen", "Completado", "Terminé", "Завершено", "Concluído", "مكتمل", "Completato", "पूर्ण हुआ", "Selesai"]),
        Merged => ("success", ["Merged", "已合并", "已合併", "マージ済み", "병합됨", "Zusammengeführt", "Fusionado", "Fusionné", "Объединено", "Mesclado", "تم الدمج", "Unito", "मर्ज किया गया", "Digabung"]),
        Discarded => ("muted", ["Discarded", "已放弃", "已捨棄", "破棄済み", "버림", "Verworfen", "Descartado", "Abandonné", "Отброшено", "Descartado", "تم التجاهل", "Scartato", "छोड़ा गया", "Dibuang"]),
        Failed => ("danger", ["Failed", "失败", "失敗", "失敗", "실패", "Fehlgeschlagen", "Fallido", "Échoué", "Ошибка", "Falhou", "فشل", "Non riuscito", "विफल", "Gagal"]),
        Cancelled => ("muted", ["Cancelled", "已取消", "已取消", "キャンセル済み", "취소됨", "Abgebrochen", "Cancelado", "Annulé", "Отменено", "Cancelado", "تم الإلغاء", "Annullato", "रद्द किया गया", "Dibatalkan"]),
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
            "Partly failed", "部分失败", "部分失敗", "一部失敗", "일부 실패", "Teilweise fehlgeschlagen", "Fallo parcial", "Échec partiel", "Частично с ошибкой", "Falha parcial", "فشل جزئيًا", "Parzialmente fallito", "आंशिक रूप से विफल", "Sebagian gagal"])),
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
                "{} steps", "{} 步", "{} 步", "{} ステップ", "{}단계", "{} Schritte", "{} pasos", "{} étapes", "Шагов: {}", "{} etapas", "{} خطوات", "{} passaggi", "{} चरण", "{} langkah",
            ]).replace("{}", &state.steps.to_string()));
            let now = state.retrying.map(|(attempt, max)| format!("{} ({attempt}{})", locale.pick([
                "Reconnecting", "正在重新连接", "正在重新連線", "再接続中", "다시 연결 중", "Verbindet neu", "Reconectando", "Reconnexion", "Переподключение", "Reconectando", "جارٍ إعادة الاتصال", "Riconnessione in corso", "पुनः कनेक्ट हो रहा है", "Menyambungkan kembali",
            ]), if max == 0 { String::new() } else { format!("/{max}") })).or_else(|| Some(locale.tool_label(state.active_tool.as_ref()?).to_owned()));
            let parts: Vec<String> = now.into_iter().chain(steps).collect();
            (!parts.is_empty()).then(|| parts.join(" · "))
        }
        WorkItemStatus::Queued if state.retry_at_ms.is_none() => {
            let waits_for = items.iter().find(|dep| item.depends_on.contains(&dep.id) && !dep.status.is_dependency_satisfied())?;
            Some(locale.pick([
                "Waits for “{}”", "等待“{}”", "等待「{}」", "「{}」の完了待ち", "‘{}’ 완료 대기", "Wartet auf „{}“", "Espera a «{}»", "Attend « {} »", "Ждёт «{}»", "Aguarda “{}”", "ينتظر \"{}\"", "Attende \"{}\"", "“{}” की प्रतीक्षा करता है", "Menunggu “{}”",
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
                "La limite d’utilisation est atteinte. La tâche reprendra automatiquement.", "Лимит исчерпан. Работа продолжится автоматически.", "O limite de uso foi atingido. Continuará automaticamente.", "تم بلوغ حد الاستخدام. ستتم المتابعة تلقائيًا.", "Limite di utilizzo raggiunto. Continua automaticamente.", "उपयोग सीमा पूरी हो गई है। अपने आप जारी रहेगा।", "Batas penggunaan tercapai. Akan dilanjutkan secara otomatis.",
            ])
        } else {
            locale.pick([
                "The connection failed. Tries again automatically.", "连接中断，将自动重试。", "連線中斷，將自動重試。",
                "接続に失敗しました。自動で再試行します。", "연결에 실패했습니다. 자동으로 다시 시도합니다.",
                "Die Verbindung ist fehlgeschlagen. Ein neuer Versuch folgt automatisch.", "Falló la conexión. Se reintentará automáticamente.",
                "La connexion a échoué. Nouvel essai automatique.", "Соединение прервано. Попытка повторится автоматически.", "A conexão falhou. Tentando novamente automaticamente.", "فشل الاتصال. ستتم إعادة المحاولة تلقائيًا.", "Connessione non riuscita. Nuovo tentativo automatico in corso.", "कनेक्शन विफल रहा। अपने आप फिर से प्रयास किया जा रहा है।", "Koneksi gagal. Mencoba lagi secara otomatis.",
            ])
        };
        return Some(json!({"text": text, "tone": "waiting", "at_ms": at, "detail": reason}));
    }
    // A stopped run explains itself in its status.
    let tone = if item.status == WorkItemStatus::Cancelled { "muted" } else { "danger" };
    reason.map(|text| json!({"text": crate::reasons::explain(text, locale), "tone": tone}))
}

/// A button with its words. `confirm` is asked first when work stops or is lost.
pub(crate) fn action(name: &str, locale: TuiLocale) -> Value {
    let label = locale.pick(match name {
        "merge" => ["Merge", "合并", "合併", "マージ", "병합", "Zusammenführen", "Fusionar", "Fusionner", "Слить", "Mesclar", "دمج", "Unisci", "मर्ज करें", "Gabung"],
        "diff" => ["View changes", "查看改动", "檢視變更", "変更を表示", "변경 내용 보기", "Änderungen anzeigen", "Ver cambios", "Voir les modifications", "Показать изменения", "Ver alterações", "عرض التغييرات", "Visualizza modifiche", "बदलाव देखें", "Lihat perubahan"],
        "continue" => ["Continue", "继续", "繼續", "続ける", "계속", "Fortsetzen", "Continuar", "Continuer", "Продолжить", "Continuar", "متابعة", "Continua", "जारी रखें", "Lanjutkan"],
        "discard" => ["Discard", "放弃", "捨棄", "破棄", "버리기", "Verwerfen", "Descartar", "Abandonner", "Отбросить", "Descartar", "تجاهل", "Scarta", "छोड़ें", "Buang"],
        "cancel" => ["Stop", "停止", "停止", "停止", "중지", "Stoppen", "Detener", "Arrêter", "Остановить", "Parar", "إيقاف", "Interrompi", "रोकें", "Hentikan"],
        "read" => ["Mark read", "标为已读", "標為已讀", "既読にする", "읽음으로 표시", "Als gelesen markieren", "Marcar como leído", "Marquer comme lu", "Прочитано", "Marcar como lido", "تعيين كمقروء", "Segna come letto", "पढ़ा हुआ चिह्नित करें", "Tandai dibaca"],
        _ => ["Open conversation", "打开会话", "開啟對話", "会話を開く", "대화 열기", "Unterhaltung öffnen", "Abrir conversación", "Ouvrir la conversation", "Открыть беседу", "Abrir conversa", "فتح المحادثة", "Apri conversazione", "बातचीत खोलें", "Buka percakapan"],
    });
    let confirm = match name {
        "discard" => json!({
            "title": locale.pick(["Discard this result?", "放弃这项成果？", "捨棄這項成果？", "この成果を破棄しますか？", "이 결과를 버릴까요?",
                "Dieses Ergebnis verwerfen?", "¿Descartar este resultado?", "Abandonner ce résultat ?", "Отбросить этот результат?", "Descartar este resultado?", "هل تريد تجاهل هذه النتيجة؟", "Scartare questo risultato?", "क्या यह परिणाम छोड़ दें?", "Buang hasil ini?"]),
            "text": locale.pick([
                "Its changes that are not merged will be deleted. This can’t be undone.", "其中尚未合并的改动会被删除，无法恢复。", "其中尚未合併的變更會被刪除，無法復原。",
                "マージされていない変更は削除され、元に戻せません。", "병합하지 않은 변경 내용이 삭제되며 되돌릴 수 없습니다.",
                "Nicht zusammengeführte Änderungen werden gelöscht. Das lässt sich nicht rückgängig machen.",
                "Se eliminarán los cambios sin fusionar. No se puede deshacer.", "Ses modifications non fusionnées seront supprimées. Cette action est irréversible.",
                "Неслитые изменения будут удалены. Это действие необратимо.", "As alterações dele que não foram mescladas serão excluídas. Isso não pode ser desfeito.", "ستُحذف تغييراته غير المدمجة. لا يمكن التراجع عن هذا الإجراء.", "Le modifiche non unite verranno eliminate. Questa azione non può essere annullata.", "इसके वे बदलाव जो मर्ज नहीं हुए हैं, हटा दिए जाएँगे। इसे पूर्ववत नहीं किया जा सकता।", "Perubahannya yang belum digabung akan dihapus. Tindakan ini tidak dapat dibatalkan."]),
        }),
        "cancel" => json!({
            "title": locale.pick(["Stop this work?", "停止这些任务？", "停止這些任務？", "この作業を停止しますか？", "이 작업을 중지할까요?",
                "Diese Arbeit stoppen?", "¿Detener este trabajo?", "Arrêter ce travail ?", "Остановить эту работу?", "Parar este trabalho?", "هل تريد إيقاف هذا العمل؟", "Interrompere questo lavoro?", "क्या यह काम रोकें?", "Hentikan pekerjaan ini?"]),
            "text": locale.pick([
                "Running tasks stop. Changes made so far are kept, and you can continue later.", "正在运行的任务会停下，已有的改动会保留，之后可以继续。",
                "執行中的任務會停止，已有的變更會保留，之後可以繼續。", "実行中のタスクは停止します。これまでの変更は残り、後で続けられます。",
                "실행 중인 작업이 중지됩니다. 지금까지의 변경 내용은 유지되며 나중에 계속할 수 있습니다.",
                "Laufende Aufgaben werden beendet. Bisherige Änderungen bleiben erhalten und lassen sich später fortsetzen.",
                "Las tareas en curso se detienen. Los cambios hechos se conservan y puedes continuar más tarde.",
                "Les tâches en cours s’arrêtent. Les modifications déjà faites sont conservées et vous pourrez continuer plus tard.",
                "Выполняемые задачи остановятся. Уже внесённые изменения сохранятся, работу можно продолжить позже.", "As tarefas em execução param. As alterações feitas até agora são mantidas e você pode continuar depois.", "تتوقف المهام الجارية. تبقى التغييرات المنفذة حتى الآن محفوظة، ويمكنك المتابعة لاحقاً.", "Le attività in esecuzione si interrompono. Le modifiche apportate finora vengono mantenute e potrai continuare più tardi.", "चल रहे कार्य रुक जाते हैं। अब तक किए गए परिवर्तन सुरक्षित रहते हैं, और आप बाद में जारी रख सकते हैं।", "Tugas yang sedang berjalan berhenti. Perubahan yang sudah dibuat tetap tersimpan, dan Anda dapat melanjutkan nanti."]),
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
        "{} files", "{} 个文件", "{} 個檔案", "{} ファイル", "파일 {}개", "{} Dateien", "{} archivos", "{} fichiers", "Файлов: {}", "{} arquivos", "{} ملفات", "{} file", "{} फ़ाइलें", "{} file",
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

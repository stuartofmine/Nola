// SPDX-License-Identifier: AGPL-3.0-only
//! Work handed to other agents, as the terminal shows it. Core writes the states and
//! the actions (`orchestrator/view.rs`). Tasks are numbered through the conversation.

use super::*;
use crate::orchestrator::{ExternalAgentOrchestrator, RunScope};

/// The runs of the open conversation, oldest first, so that a task keeps its number.
#[derive(Default)]
pub(super) struct Dispatched {
    runs: Vec<Value>,
    /// What ended during a reply. It is told when the reply is over.
    news: Vec<String>,
}

#[derive(Clone, Copy)]
struct Task<'a> { number: usize, run: &'a Value, item: &'a Value }

fn text<'a>(record: &'a Value, path: &[&str]) -> &'a str {
    path.iter().try_fold(record, |at, key| at.get(key)).and_then(Value::as_str).unwrap_or("")
}

fn has_ended(item: &Value) -> bool { !matches!(text(item, &["status"]), "queued" | "waiting_quota" | "running" | "verifying") }

fn mark(tone: &str, spinner: &'static str) -> (&'static str, &'static str) {
    match tone {
        "active" => (spinner, "\x1b[38;5;110m"),
        "success" => ("✓", "\x1b[38;5;78m"),
        "attention" => ("◆", "\x1b[38;5;179m"),
        "waiting" => ("○", "\x1b[38;5;179m"),
        "danger" => ("✗", "\x1b[38;5;203m"),
        _ => ("○", "\x1b[38;5;245m"),
    }
}

/// State, agent, files and progress of one task on one line.
fn facts(item: &Value) -> String {
    [text(item, &["view", "status"]), text(item, &["view", "agent"]), text(item, &["view", "files"]), text(item, &["view", "progress"])]
        .into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

impl Dispatched {
    fn tasks(&self) -> impl Iterator<Item = Task<'_>> {
        self.runs.iter().flat_map(|entry| entry["work_items"].as_array().into_iter().flatten().map(move |item| (&entry["run"], item)))
            .enumerate().map(|(at, (run, item))| Task { number: at + 1, run, item })
    }

    pub(super) fn is_empty(&self) -> bool { self.runs.is_empty() }
    pub(super) fn active_count(&self) -> usize { self.tasks().filter(|task| !has_ended(task.item)).count() }

    fn find(&self, target: &str) -> Option<Task<'_>> {
        let target = target.trim_start_matches('#');
        self.tasks().find(|task| target.parse() == Ok(task.number) || text(task.item, &["id"]) == target)
    }
}

fn heading(locale: TuiLocale) -> &'static str {
    locale.pick(["Delegated work", "协作任务", "協作任務", "委任したタスク", "위임한 작업", "Delegierte Aufgaben", "Trabajo delegado", "Travail délégué", "Порученные задачи", "Trabalho delegado", "العمل المفوّض", "Lavoro delegato", "सौंपा गया कार्य", "Pekerjaan didelegasikan"])
}

/// What is under way, and the latest work after that.
pub(super) fn sidebar_lines(dispatched: &Dispatched, locale: TuiLocale, spinner: &'static str, inner_w: usize, room: usize) -> Vec<String> {
    let last = dispatched.runs.len().saturating_sub(1);
    let mut lines = Vec::new();
    for (_, entry) in dispatched.runs.iter().enumerate().filter(|(at, entry)| *at == last || text(entry, &["run", "status"]) == "running").rev() {
        let view = &entry["run"]["view"];
        lines.push(String::new());
        lines.push(format!("  \x1b[38;5;245m{}  {}\x1b[0m", heading(locale), text(view, &["count"])));
        lines.push(format!("  \x1b[1;38;5;255m{}\x1b[0m", truncate_with_ellipsis(text(entry, &["run", "title"]), inner_w)));
        for item in entry["work_items"].as_array().into_iter().flatten() {
            let tone = text(item, &["view", "tone"]);
            let (glyph, color) = mark(tone, spinner);
            lines.push(format!("  {color}{glyph}\x1b[0m \x1b[38;5;250m{}\x1b[0m", truncate_with_ellipsis(text(item, &["title"]), inner_w.saturating_sub(2))));
            let progress = text(item, &["view", "progress"]);
            let state = if tone == "active" && !progress.is_empty() { progress.to_owned() }
                else { [text(item, &["view", "status"]), text(item, &["view", "files"])].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ") };
            lines.push(format!("    \x1b[38;5;245m{}\x1b[0m", truncate_with_ellipsis(&state, inner_w.saturating_sub(4))));
        }
    }
    if lines.len() > room {
        lines.truncate(room.saturating_sub(1));
        lines.push("    \x1b[38;5;245m… /tasks\x1b[0m".into());
    }
    lines
}

impl TuiApp {
    /// Read the runs again. A task that ended since then is told in the conversation.
    pub(super) fn refresh_dispatched(&mut self) -> bool {
        let scope = RunScope { conversation: Some(&self.session_id), workspace: None };
        let mut runs = ExternalAgentOrchestrator::global().list_runs(&self.store, scope, self.locale);
        runs.reverse();
        if runs == self.dispatched.runs { return false; }
        let before = std::mem::replace(&mut self.dispatched.runs, runs);
        let known = |id: &str| before.iter().flat_map(|entry| entry["work_items"].as_array().into_iter().flatten()).find(|item| text(item, &["id"]) == id);
        let mut news = Vec::new();
        for task in self.dispatched.tasks() {
            if !known(text(task.item, &["id"])).is_some_and(|old| !has_ended(old)) || !has_ended(task.item) { continue; }
            news.push(self.dispatched_line(task));
        }
        if self.dispatched.runs.iter().any(|entry| text(entry, &["run", "status"]) == "running"
            && !before.iter().any(|old| old["run"]["id"] == entry["run"]["id"])) && !self.sidebar_user_dismissed { self.sidebar_visible = true; }
        if !news.is_empty() && self.dispatched.active_count() == 0 { self.notify_user(&news[news.len() - 1]); }
        self.dispatched.news.extend(news);
        true
    }

    /// The person or the model knows these results already.
    pub(super) fn refresh_dispatched_quietly(&mut self) {
        self.refresh_dispatched();
        self.dispatched.news.clear();
    }

    pub(super) fn tell_dispatch_news(&mut self) -> bool {
        if self.running || self.dispatched.news.is_empty() { return false; }
        let news = std::mem::take(&mut self.dispatched.news).join("\n");
        self.push_system(news);
        true
    }

    fn dispatched_line(&self, task: Task<'_>) -> String {
        let (glyph, _) = mark(text(task.item, &["view", "tone"]), "●");
        let notice = text(task.item, &["view", "notice", "text"]);
        let notice = if notice.is_empty() { String::new() } else { format!("\n     {}", truncate_with_ellipsis(&notice.replace('\n', " "), 160)) };
        format!("  {glyph} {}. {} · {}{notice}", task.number, text(task.item, &["title"]), facts(task.item))
    }

    pub(super) fn dispatched_list(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut shown = None;
        for task in self.dispatched.tasks() {
            if shown != Some(&task.run["id"]) {
                let view = &task.run["view"];
                lines.push(format!("{} · {} · {} {}", heading(self.locale), text(task.run, &["title"]), text(view, &["status"]), text(view, &["count"])).trim_end().to_owned());
                shown = Some(&task.run["id"]);
            }
            lines.push(self.dispatched_line(task));
        }
        lines
    }

    /// All tasks of the conversation to choose from. False when there is nothing to choose.
    pub(super) fn open_task_picker(&mut self) -> bool {
        let mut items: Vec<PickerItem> = self.dispatched.tasks().map(|task| {
            let (glyph, _) = mark(text(task.item, &["view", "tone"]), "●");
            PickerItem::new(task.number.to_string(), format!("{glyph} {}. {}", task.number, text(task.item, &["title"])), facts(task.item), false)
        }).collect();
        if items.is_empty() { return false; }
        // The latest first, but the tasks of one run in their order.
        let mut sizes: Vec<usize> = self.dispatched.runs.iter().map(|entry| entry["work_items"].as_array().map_or(0, Vec::len)).collect();
        let mut newest_first = Vec::with_capacity(items.len());
        while let Some(size) = sizes.pop() { newest_first.extend(items.split_off(items.len() - size)); }
        newest_first.extend(self.cached_subagents.iter().map(|task| PickerItem::new(
            task.task_id.clone(), format!("{} @{}", if task.status == TaskStatus::Running { "●" } else { "○" }, task.role),
            format!("{} · {}", self.locale.task_status_label(&task.status), task.prompt_summary.as_deref().unwrap_or("")), false,
        )));
        self.open_picker(PickerKind::Task, self.locale.pick([
            "Tasks", "任务", "任務", "タスク", "작업", "Aufgaben", "Tareas", "Tâches", "Задачи", "Tarefas", "المهام", "Attività", "कार्य", "Tugas",
        ]), newest_first);
        true
    }

    /// What can be done with one task, in the words of Core.
    pub(super) fn open_task_actions(&mut self, target: &str) {
        let Some(task) = self.dispatched.find(target) else { return self.cmd_tasks(target) };
        let number = task.number;
        let actions = task.run["view"]["actions"].as_array().into_iter().flatten().chain(task.item["view"]["actions"].as_array().into_iter().flatten())
            .map(|action| PickerItem::new(format!("{} {number}", command_of(text(action, &["id"]))), text(action, &["label"]), "", false)).collect::<Vec<_>>();
        let title = format!("{} · {}", text(task.item, &["title"]), facts(task.item));
        let result = (!text(task.item, &["output_summary"]).is_empty()).then(|| PickerItem::new(format!("read {number}"), self.locale.pick([
            "Read the answer", "查看回复", "檢視回覆", "回答を読む", "답변 읽기", "Antwort lesen", "Leer la respuesta", "Lire la réponse", "Прочитать ответ", "Ler a resposta", "اقرأ الإجابة", "Leggi la risposta", "उत्तर पढ़ें", "Baca jawabannya",
        ]), "", false));
        let actions: Vec<PickerItem> = actions.into_iter().chain(result).collect();
        if actions.is_empty() { let line = self.dispatched_line(task); return self.push_system(line); }
        self.open_picker(PickerKind::TaskAction, title, actions);
    }

    /// Ask to stop the latest work that is under way.
    pub(super) fn stop_dispatched(&mut self) -> bool {
        let Some(number) = self.dispatched.tasks().filter(|task| !has_ended(task.item)).last().map(|task| task.number) else { return false };
        self.dispatched_command("stop", &number.to_string(), false)
    }

    /// `/tasks merge 2`. True when the words were about dispatched work.
    pub(super) fn dispatched_command(&mut self, verb: &str, rest: &str, confirmed: bool) -> bool {
        let (target, instruction) = split_subcmd(rest);
        let Some(task) = self.dispatched.find(target) else { return false };
        if verb == "read" {
            let answer = text(task.item, &["output_summary"]).to_owned();
            let line = self.dispatched_line(task);
            self.push_system(line);
            if !answer.is_empty() { self.push_entry(TranscriptKind::Assistant, "", answer); }
            return true;
        }
        if verb == "wait" {
            let (run, store, tx) = (text(task.run, &["id"]).to_owned(), self.store.clone(), self.worker_tx.clone());
            let line = self.dispatched_line(task);
            self.push_system(line);
            let wait = move || {
                let _ = ExternalAgentOrchestrator::global().await_run(&store, &run, 600, None);
                let _ = tx.send(WorkerMsg::DispatchChanged { is_error: false, text: String::new() });
            };
            if self.interactive { thread::spawn(wait); } else { wait(); self.drain_worker_messages(); }
            return true;
        }
        let name = match verb { "stop" => "cancel", other => other };
        let offered = task.run["view"]["actions"].as_array().into_iter().flatten().chain(task.item["view"]["actions"].as_array().into_iter().flatten())
            .find(|action| text(action, &["id"]) == name).cloned();
        let (title, number) = (text(task.item, &["title"]).to_owned(), task.number);
        let (work, run, run_title) = (text(task.item, &["id"]).to_owned(), text(task.run, &["id"]).to_owned(), text(task.run, &["title"]).to_owned());
        let Some(action) = offered else {
            let line = self.dispatched_line(task);
            self.push_error(format!("{}\n{line}", self.locale.pick([
                "This is not possible in the task's current state.", "任务当前的状态不支持这个操作。", "任務目前的狀態不支援這個操作。", "タスクの現在の状態ではこの操作はできません。",
                "작업의 현재 상태에서는 할 수 없습니다.", "Das ist im aktuellen Zustand der Aufgabe nicht möglich.", "No es posible en el estado actual de la tarea.",
                "Impossible dans l’état actuel de la tâche.", "В текущем состоянии задачи это невозможно.", "Isso não é possível no estado atual da tarefa.", "هذا غير ممكن في الحالة الحالية للمهمة.", "Non è possibile nello stato attuale dell'attività.", "कार्य की वर्तमान स्थिति में यह संभव नहीं है।", "Ini tidak dapat dilakukan pada status tugas saat ini.",
            ])));
            return true;
        };
        if name == "continue" && instruction.trim().is_empty() {
            self.composer.buffer = format!("/tasks continue {number} ");
            self.composer.cursor = self.composer.buffer.len();
            self.slash_menu_dismissed = true;
            self.completion_hint = Some(self.locale.pick([
                "What should it do next?", "接下来要它做什么？", "接下來要它做什麼？", "次に何をしてもらいますか？", "다음에 무엇을 할까요?",
                "Was soll als Nächstes passieren?", "¿Qué debe hacer ahora?", "Que doit-il faire ensuite ?", "Что сделать дальше?", "O que deve fazer em seguida?", "ماذا يجب أن يفعل بعد ذلك؟", "Cosa dovrebbe fare dopo?", "इसे आगे क्या करना चाहिए?", "Apa yang harus dilakukan selanjutnya?",
            ]).into());
            return true;
        }
        if self.interactive && !confirmed && action["confirm"].is_object() {
            let back = self.locale.pick(["Back", "返回", "返回", "戻る", "뒤로", "Zurück", "Volver", "Retour", "Назад", "Voltar", "رجوع", "Indietro", "वापस", "Kembali"]);
            self.open_picker(PickerKind::TaskConfirm, text(&action, &["confirm", "title"]), vec![
                PickerItem::new(format!("{verb} {number}"), text(&action, &["label"]), text(&action, &["confirm", "text"]), false),
                PickerItem::new("", back, "", false),
            ]);
            return true;
        }
        let done = match name {
            "merge" => self.locale.pick(["Merged “{}” into the project.", "已将“{}”合并到项目。", "已將「{}」合併到專案。", "「{}」をプロジェクトにマージしました。", "‘{}’을(를) 프로젝트에 병합했습니다.",
                "„{}“ wurde in das Projekt übernommen.", "«{}» se fusionó en el proyecto.", "« {} » a été fusionné dans le projet.", "«{}» объединено с проектом.", "“{}” mesclado ao projeto.", "تم دمج «{}» في المشروع.", "“{}” unito nel progetto.", "“{}” को प्रोजेक्ट में मर्ज किया गया।", "“{}” digabung ke proyek."]),
            "discard" => self.locale.pick(["Discarded “{}”.", "已放弃“{}”。", "已捨棄「{}」。", "「{}」を破棄しました。", "‘{}’을(를) 버렸습니다.", "„{}“ wurde verworfen.", "«{}» se descartó.", "« {} » a été abandonné.", "«{}» отброшено.", "“{}” descartado.", "تم تجاهل «{}».", "“{}” scartato.", "“{}” को छोड़ा गया।", "“{}” dibuang."]),
            "continue" => self.locale.pick(["“{}” goes on.", "“{}”已继续。", "「{}」已繼續。", "「{}」を再開しました。", "‘{}’을(를) 계속합니다.", "„{}“ geht weiter.", "«{}» continúa.", "« {} » reprend.", "«{}» продолжается.", "“{}” continua.", "«{}» مستمر.", "“{}” continua.", "“{}” जारी है।", "“{}” berlanjut."]),
            "cancel" => self.locale.pick(["Stopped “{}”.", "已停止“{}”。", "已停止「{}」。", "「{}」を停止しました。", "‘{}’을(를) 중지했습니다.", "„{}“ wurde gestoppt.", "«{}» se detuvo.", "« {} » a été arrêté.", "«{}» остановлено.", "“{}” interrompido.", "تم إيقاف “{}”.", "“{}” arrestato.", "“{}” रोका गया।", "“{}” dihentikan."]),
            _ => "",
        }.replace("{}", if name == "cancel" { &run_title } else { &title });
        let (name, instruction, store, tx, locale) = (name.to_owned(), instruction.trim().to_owned(), self.store.clone(), self.worker_tx.clone(), self.locale);
        let work = move || {
            let orchestrator = ExternalAgentOrchestrator::global();
            let result = match name.as_str() {
                "merge" => orchestrator.merge_work_branch(&store, &work).map(|_| done),
                "discard" => orchestrator.discard_work_branch(&store, &work).map(|_| done),
                "continue" => orchestrator.send_followup(&store, &work, &instruction).map(|_| done),
                "cancel" => orchestrator.cancel_run(&store, &run).map(|_| done),
                _ => orchestrator.inspect_work_diff(&store, &work).map(|report| {
                    let patch = report.diff_patch.trim_end();
                    // More backquotes than the changes themselves contain in a row.
                    let fence = "`".repeat(patch.split(|c| c != '`').map(str::len).max().unwrap_or(0).max(2) + 1);
                    if patch.is_empty() { report.diff_stat } else { format!("{title}\n\n{fence}diff\n{patch}\n{fence}") }
                }),
            };
            let _ = tx.send(match result {
                Ok(body) if name == "diff" => WorkerMsg::AssistantEntry { title: String::new(), body },
                Ok(text) => WorkerMsg::DispatchChanged { is_error: false, text },
                Err(error) => WorkerMsg::DispatchChanged { is_error: true, text: crate::reasons::explain(&error, locale) },
            });
        };
        if self.interactive { thread::spawn(work); } else { work(); self.drain_worker_messages(); }
        true
    }
}

/// The word people type for an action of Core.
fn command_of(action: &str) -> &str { if action == "cancel" { "stop" } else { action } }

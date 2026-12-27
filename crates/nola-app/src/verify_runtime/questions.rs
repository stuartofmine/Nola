// SPDX-License-Identifier: AGPL-3.0-only
//! A bounded exchange for one model job. The Worker can only see answers to
//! its own questions. The coordinator sees one untrusted question at a time.
//! No question is a user message, permission grant, or command.
use super::dialogue::{exchange_text, MAX_ANSWER_BYTES, MAX_QUESTIONS, MAX_QUESTION_BYTES};
use super::*;
use nola_tools::turn_activity::{Activity, TurnActivity};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const KIND: &str = "verify_job_dialogue_v1";
type Failure = (&'static str, String);

#[derive(Default, Serialize, Deserialize)]
struct Mailbox {
    lease_id: String,
    deadline_ms: i64,
    changed_at_ms: i64,
    messages: Vec<Exchange>,
}

#[derive(Serialize, Deserialize)]
struct Exchange {
    // A Worker chooses a retry key. Only Core chooses the ID used for an
    // answer, so lease reuse and duplicate client IDs cannot redirect one.
    retry_key: String,
    question_id: String,
    question: String,
    answer: Option<String>,
    created_at_ms: i64,
}

impl Mailbox {
    fn pending(&self) -> Option<&Exchange> {
        self.messages.last().filter(|q| q.answer.is_none())
    }

    fn current(&self, job: &VerifyJobRecord, now: i64) -> bool {
        job.question_protocol == 1
            && job.status == "running"
            && !job.cancel_requested
            && job.lease_expires_at_ms > now
            && self.deadline_ms > now
            && !self.lease_id.is_empty()
            && job.lease_id.as_ref() == Some(&self.lease_id)
    }

    fn save(&mut self, tx: &StoreTx<'_>, job: &VerifyJobRecord) -> Result<(), StoreError> {
        self.changed_at_ms =
            now_ms().max(self.changed_at_ms.max(job.updated_at_ms).saturating_add(1));
        tx.put_module_record(KIND, &job.job_id, self)
    }
}

fn stale() -> Failure {
    (
        "stale_lease",
        "This question no longer belongs to an active lease".into(),
    )
}

fn invalid() -> Failure {
    (
        "invalid_params",
        "Invalid verification question or reply".into(),
    )
}

/// Only verify_work owns a coordinator. Standalone checks requested from a
/// management screen must not start a paid chat or wait for a nonexistent turn.
pub(super) fn open(tx: &StoreTx<'_>, job: &VerifyJobRecord) -> Result<(), StoreError> {
    if job.uses_model() {
        tx.put_module_record(KIND, &job.job_id, &Mailbox::default())?;
    }
    Ok(())
}

pub(super) fn on_claim(
    tx: &StoreTx<'_>,
    job: &mut VerifyJobRecord,
    supports_questions: bool,
) -> Result<(), StoreError> {
    job.question_protocol = 0;
    if !job.uses_model()
        || tx
            .get_module_record::<Mailbox>(KIND, &job.job_id)?
            .is_none()
    {
        return Ok(());
    }
    // Replace rather than resume the previous claimant's private mailbox.
    let mut mailbox = Mailbox::default();
    if let Some(lease) = job.lease_id.as_ref().filter(|_| supports_questions) {
        job.question_protocol = 1;
        mailbox.lease_id.clone_from(lease);
        mailbox.deadline_ms = now_ms() + job.hard_timeout_sec.clamp(1, 3600) as i64 * 1000;
    }
    mailbox.save(tx, job)
}

pub(super) fn close(tx: &StoreTx<'_>, job: &VerifyJobRecord) -> Result<(), StoreError> {
    if job.uses_model() {
        tx.delete_module_record(KIND, &job.job_id)?;
    }
    Ok(())
}

/// Share activity, never dialogue text, in general task and inspector feeds.
pub(super) fn project(
    view: &StoreSnapshot<'_>,
    jobs: &mut [VerifyJobRecord],
) -> Result<(), StoreError> {
    let now = now_ms();
    for job in jobs {
        if job.question_protocol == 1 && job.status == "running" {
            if let Some(mailbox) = view.get_module_record::<Mailbox>(KIND, &job.job_id)? {
                job.waiting_for_coordinator = mailbox.current(job, now) && mailbox.pending().is_some();
                job.updated_at_ms = job.updated_at_ms.max(mailbox.changed_at_ms);
            }
        }
        if let Some(a) = &mut job.assignment {
            a.for_display();
            job.claimed_token_id = None;
            job.lease_id = None;
        }
    }
    Ok(())
}

fn live(
    view: &StoreSnapshot<'_>,
    id: &str,
) -> Result<Option<(VerifyRunRecord, VerifyJobRecord, Mailbox)>, StoreError> {
    let Some(job) = view.get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, id)? else {
        return Ok(None);
    };
    let Some(mailbox) = view.get_module_record::<Mailbox>(KIND, id)? else {
        return Ok(None);
    };
    if !job.uses_model() || !mailbox.current(&job, now_ms()) {
        return Ok(None);
    }
    let Some(run) = view
        .get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &job.run_id)?
        .filter(|r| r.phase == "VERIFYING" && r.epoch == job.epoch)
    else {
        return Ok(None);
    };
    Ok(Some((run, job, mailbox)))
}

fn from_worker(
    view: &StoreSnapshot<'_>,
    worker: &VerifyWorkerTokenRecord,
    job_id: &str,
    lease: &str,
    host: bool,
) -> Result<Option<(VerifyJobRecord, Mailbox)>, StoreError> {
    let Some((_, job, mailbox)) = live(view, job_id)? else {
        return Ok(None);
    };
    let source_allowed = if host {
        job.model_source.as_deref() == Some("host")
    } else {
        matches!(job.model_source.as_deref(), Some("worker" | "delegated"))
    };
    if !source_allowed
        || mailbox.lease_id != lease
        || job.claimed_token_id.as_ref() != Some(&worker.token_id)
        || job.claimed_by_node_id.as_ref() != Some(&worker.node_id)
        || !authorization_active(view, worker)?
    {
        return Ok(None);
    }
    Ok(Some((job, mailbox)))
}

fn receipt(q: &Exchange) -> Value {
    match &q.answer {
        Some(text) => {
            json!({"ok":true, "question_id":q.retry_key, "status":"answered", "answer":text})
        }
        None => json!({"ok":true, "question_id":q.retry_key, "status":"pending"}),
    }
}

fn post(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    job_id: &str,
    lease: &str,
    key: &str,
    question: &str,
    host: bool,
) -> Result<Value, Failure> {
    let text = exchange_text(question, MAX_QUESTION_BYTES).map_err(|_| invalid())?;
    store
        .with_write_tx(|tx| {
            let Some((job, mut mailbox)) =
                from_worker(&tx.snapshot(), worker, job_id, lease, host)?
            else {
                return Ok(Err(stale()));
            };
            if let Some(prev) = mailbox.messages.iter().find(|m| m.retry_key == key) {
                if prev.question != text {
                    return Ok(Err(invalid()));
                }
                return Ok(Ok(receipt(prev)));
            }
            if mailbox.pending().is_some() || mailbox.messages.len() >= MAX_QUESTIONS {
                return Ok(Err((
                    "invalid_phase",
                    "Finish the current exchange and respect the question limit".into(),
                )));
            }
            let q = Exchange {
                retry_key: key.to_owned(),
                question_id: format!("vq_{}", new_id()),
                question: text.to_owned(),
                answer: None,
                created_at_ms: now_ms(),
            };
            let reply = receipt(&q);
            mailbox.messages.push(q);
            mailbox.save(tx, &job)?;
            Ok(Ok(reply))
        })
        .map_err(storage_error)?
}

fn read(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    job_id: &str,
    lease: &str,
    key: &str,
    host: bool,
) -> Result<Value, Failure> {
    // Polling never takes the writer, renews a lease, or appends a log entry.
    store
        .with_read_snapshot(|view| {
            let Some((_, mailbox)) = from_worker(view, worker, job_id, lease, host)? else {
                return Ok(None);
            };
            Ok(mailbox
                .messages
                .iter()
                .find(|q| q.retry_key == key)
                .map(receipt))
        })
        .map_err(storage_error)?
        .ok_or_else(stale)
}

pub(crate) fn worker_question(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    job_id: &str,
    body: &Value,
) -> Result<Value, Failure> {
    let lease = body["lease_id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(invalid)?;
    let key = body["question_id"]
        .as_str()
        .filter(|s| {
            (1..=64).contains(&s.len())
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .ok_or_else(invalid)?;
    match body.get("question") {
        Some(Value::String(text)) => post(store, worker, job_id, lease, key, text, false),
        None => read(store, worker, job_id, lease, key, false),
        _ => Err(invalid()),
    }
}

pub(super) fn ask_on_host(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    id: &str,
    lease: &str,
    cancel: &AtomicBool,
    text: &str,
) -> Result<String, String> {
    let key = new_id();
    post(store, worker, id, lease, &key, text, true).map_err(|e| e.1)?;
    while !cancel.load(Ordering::Acquire) {
        let reply = read(store, worker, id, lease, &key, true).map_err(|e| e.1)?;
        if let Some(answer) = reply["answer"].as_str() {
            return Ok(answer.to_string());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("Verification cancelled".into())
}

pub(super) fn answer(
    store: &Store,
    expected: &VerifyRunRecord,
    args: &Value,
) -> Result<(), Failure> {
    let field = |key: &str| {
        args[key].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| {
            ("invalid_params", format!(
                "Missing {key}. Use only action=answer, run_id, job_id, question_id from pending_question and answer (your short reply)."
            ))
        })
    };
    let job_id = field("job_id")?;
    let id = field("question_id")?;
    let answer = exchange_text(field("answer")?, MAX_ANSWER_BYTES)
        .map_err(|_| ("invalid_params", "Use plain text up to 4096 UTF-8 bytes without credentials or control characters.".into()))?;
    store
        .with_write_tx(|tx| {
            let Some((run, job, mut mailbox)) = live(&tx.snapshot(), job_id)? else {
                return Ok(Err(stale()));
            };
            if !same_batch(&run, expected) || tx.conversation_deleted(&run.conversation_id)? {
                return Ok(Err(stale()));
            }
            let Some(token) = job.claimed_token_id.as_ref() else {
                return Ok(Err(stale()));
            };
            if !tx
                .get_module_record::<VerifyWorkerTokenRecord>(KIND_VERIFY_WORKER_TOKEN, token)?
                .is_some_and(|w| !w.revoked && Some(&w.node_id) == job.claimed_by_node_id.as_ref())
            {
                return Ok(Err(stale()));
            }
            let Some(q) = mailbox.messages.iter_mut().find(|m| m.question_id == id) else {
                return Ok(Err(stale()));
            };
            if let Some(saved) = &q.answer {
                return Ok(if saved == answer {
                    Ok(())
                } else {
                    Err(("invalid_phase", "Question already answered".into()))
                });
            }
            q.answer = Some(answer.to_owned());
            mailbox.save(tx, &job)?;
            Ok(Ok(()))
        })
        .map_err(storage_error)?
}

/// Snapshot the run, receipts and the oldest active question together. A
/// question from an expired lease or previous epoch must never be surfaced.
pub(super) struct Report {
    pub run: VerifyRunRecord,
    pub jobs: Vec<VerifyJobRecord>,
    pub question: Option<Value>,
}

pub(super) fn report(store: &Store, owner: &VerifyRunRecord) -> Result<Report, Failure> {
    store.with_read_snapshot(|view| {
        let Some(run) = view.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &owner.run_id)?
            .filter(|r| same_batch(r, owner))
        else { return Ok(None) };
        let mut jobs = view.list_module_records_matching::<VerifyJobRecord>(KIND_VERIFY_JOB, "$.run_id", &[&run.run_id])?;
        jobs.retain(|job| job.epoch == run.epoch);
        sort_jobs(&mut jobs);
        let mut first: Option<(i64, String, Value)> = None;
        let now = now_ms();
        if run.phase == "VERIFYING" {
            for job in jobs.iter_mut().filter(|j| j.question_protocol == 1 && j.status == "running") {
                let Some(mailbox) = view.get_module_record::<Mailbox>(KIND, &job.job_id)?
                    .filter(|m| m.current(job, now)) else { continue };
                let Some(q) = mailbox.pending() else { continue };
                job.waiting_for_coordinator = true;
                if first.as_ref().is_none_or(|(created, id, _)| (q.created_at_ms, &q.question_id) < (*created, id)) {
                    first = Some((q.created_at_ms, q.question_id.clone(), json!({
                        "run_id":run.run_id, "job_id":job.job_id, "question_id":q.question_id, "question":q.question,
                        "node_id":job.claimed_by_node_id,"task":job.subtask_id,"deadline_ms":mailbox.deadline_ms
                    })));
                }
            }
        }
        Ok(Some(Report {run, jobs, question:first.map(|(_, _, q)| q)}))
    }).map_err(storage_error)?.ok_or_else(stale)
}

fn same_batch(run: &VerifyRunRecord, owner: &VerifyRunRecord) -> bool {
    run.run_id == owner.run_id
        && run.epoch == owner.epoch
        && run.snapshot_oid == owner.snapshot_oid
        && run.conversation_id == owner.conversation_id
        && run.repo_root == owner.repo_root
}

/// Active waits only probe indexed keys. Rebuild the full report once when an
/// event arrives, not four times per second for every historical job.
struct Watch {
    store: Store,
    owner: VerifyRunRecord,
    jobs: Vec<String>,
    // Only host-generated IDs may enter a reminder. Never copy Worker text.
    read: std::sync::OnceLock<(String, String)>,
}

enum Signal {
    Waiting,
    Question(String),
    Terminal,
    Retired,
}

impl Watch {
    fn new(store: &Store, report: &Report) -> Self {
        let read = std::sync::OnceLock::new();
        if let Some(q) = &report.question {
            if let (Some(id), Some(job)) = (q["question_id"].as_str(), q["job_id"].as_str()) {
                let _ = read.set((id.to_owned(), job.to_owned()));
            }
        }
        Self {
            store: store.clone(),
            owner: report.run.clone(),
            read,
            jobs: report
                .jobs
                .iter()
                .filter(|j| j.uses_model() && matches!(j.status.as_str(), "running" | "queued"))
                .map(|j| j.job_id.clone())
                .collect(),
        }
    }

    fn signal(&self) -> Result<Signal, Failure> {
        self.store
            .with_read_snapshot(|view| {
                let Some(run) = view
                    .get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &self.owner.run_id)?
                    .filter(|r| same_batch(r, &self.owner))
                else {
                    return Ok(Signal::Retired);
                };
                if run.phase != "VERIFYING" {
                    return Ok(Signal::Terminal);
                }
                let mut oldest: Option<(i64, String)> = None;
                let now = now_ms();
                for id in &self.jobs {
                    let Some(mailbox) = view.get_module_record::<Mailbox>(KIND, id)? else {
                        continue;
                    };
                    let Some(q) = mailbox.pending() else { continue };
                    let Some(job) =
                        view.get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, id)?
                    else {
                        continue;
                    };
                    if mailbox.current(&job, now)
                        && job.epoch == run.epoch
                        && job.run_id == run.run_id
                        && oldest.as_ref().is_none_or(|(time, key)| {
                            (q.created_at_ms, &q.question_id) < (*time, key)
                        })
                    {
                        oldest = Some((q.created_at_ms, q.question_id.clone()));
                    }
                }
                Ok(oldest.map_or(Signal::Waiting, |(_, key)| Signal::Question(key)))
            })
            .map_err(storage_error)
    }
}

impl TurnActivity for Watch {
    fn poll(&self) -> Activity {
        // Untrusted question text never becomes a runtime reminder or a user
        // message. Only a normal, authorized tool result can expose it.
        let id = &self.owner.run_id;
        let (key, text) = match self.signal() {
            Ok(Signal::Waiting) => return Activity::Waiting,
            Ok(Signal::Retired) => return Activity::Finished,
            Ok(Signal::Question(key)) => {
                if let Some((_, job)) = self.read.get().filter(|(q, _)| *q == key) {
                    // The model saw this request but tried to end the turn.
                    // Allow one recovery. A normal chat reply never reaches a Worker.
                    let reply = json!({"action":"answer","run_id":id,"job_id":job,"question_id":key});
                    (format!("{key}:read"), format!(
                        "The worker cannot see your chat reply. Call verify_work now using {reply} and add the field \"answer\" with a short reply based on approved task facts. If you need a user decision, use request_user_input first. Never infer consent or remote completion."))
                } else {
                    (key, format!(
                        "A worker needs clarification. Call verify_work(action=wait, run_id={id}) to read pending_question, answer within the task scope, then wait for the result."))
                }
            }
            Ok(Signal::Terminal) => (format!("{id}:{}:done", self.owner.epoch), format!(
                "The paired batch ended. Read all its receipts in one verify_work call with {{\"action\":\"status\",\"run_id\":\"{id}\"}}. Report results. Do not redispatch or answer.")),
            Err(_) => (format!("{id}:{}:error", self.owner.epoch), format!(
                "Could not check the paired batch. Retry verify_work(action=status, run_id={id}).")),
        };
        Activity::Ready {
            key,
            notice: nola_types::RuntimeReminder {
                tag: "verification_update".into(),
                text,
            },
        }
    }

    fn settle(
        &self, key: &str, tool: &str, payload: &mut nola_types::ToolModelPayload,
    ) -> Option<nola_types::RuntimeReminder> {
        let nola_types::ToolModelPayload::Structured { model_data, .. } = payload else {
            return None;
        };
        if tool != "verify_work"
            || model_data["run_id"] != self.owner.run_id
            || model_data["epoch"] != self.owner.epoch
            || model_data["batch_finished"] != false
        {
            return None;
        }
        let report = report(&self.store, &self.owner).ok()?;
        let text = if report.run.phase != "VERIFYING" {
            if key != format!("{}:{}:done", self.owner.run_id, self.owner.epoch) {
                return None;
            }
            "The current verify_work result is final. Use completed jobs[].summary as the answers, preserving exact returned values. Names identify the senders. Report any missing or truncated results. Do not poll or dispatch again."
        } else {
            // Bind all three IDs to the same live question. A worker may have
            // expired between notification and read. Never attach a replacement.
            let question = report.question.as_ref()?;
            if question["question_id"] != key || question["run_id"] != self.owner.run_id {
                return None;
            }
            let job = question["job_id"].as_str()?;
            self.read.set((key.to_owned(), job.to_owned())).ok()?;
            "The latest verify_work result has a pending_question. Follow next_action using its exact IDs. Answer only from approved facts or ask the user for a missing decision."
        };
        let mut result = super::coordination::receipt(report);
        if let Some(answer) = model_data.get("answered_question_id") {
            result["answered_question_id"] = answer.clone();
        }
        *model_data = result;
        Some(nola_types::RuntimeReminder { tag: "verification_update".into(), text: text.into() })
    }

    fn cancel(&self) {
        cancel_owned(&self.store, &self.owner);
    }
}

pub(super) fn cancel_owned(store: &Store, run: &VerifyRunRecord) {
    let _ = cancel_selected_run(
        store,
        VerifySelection {
            id: &run.run_id,
            fields: &json!({"conversation_id":run.conversation_id,"epoch":run.epoch,
            "oid":run.snapshot_oid,"phase":"VERIFYING"}),
        },
    );
}

pub(super) fn track(ctx: &nola_tools::ToolContext, store: &Store, report: &Report, action: &str) {
    let Some(activities) = &ctx.turn_activities else {
        return;
    };
    let run = &report.run;
    // The run ID can survive repairs and retries. Never adopt a later batch
    // or lose cancellation authority for an earlier one by reading status.
    let key = format!("{}:{}", run.run_id, run.epoch);
    if run.phase != "VERIFYING" {
        activities.finish(&key);
    } else if matches!(action, "dispatch" | "repair") {
        let watch = Watch::new(store, report);
        // All batches submitted by this turn need completion receipts and
        // cancellation. Only model jobs additionally require a mailbox.
        activities.watch(key, std::sync::Arc::new(watch), report.question.is_none());
    } else if action == "answer" || report.question.is_some() {
        activities.refresh_owned(&key, std::sync::Arc::new(Watch::new(store, report)), report.question.is_none());
    }
}

pub(super) fn wait(
    store: &Store,
    owner: &VerifyRunRecord,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Report, Failure> {
    let start = Instant::now();
    let mut result = report(store, owner)?;
    if timeout.is_zero() || result.run.phase != "VERIFYING" || result.question.is_some() {
        return Ok(result);
    }
    let watch = Watch::new(store, &result);
    loop {
        if cancel.is_some_and(|v| v.load(Ordering::Acquire)) {
            return Err(("cancelled", "Wait cancelled".into()));
        }
        std::thread::sleep(Duration::from_millis(250).min(timeout.saturating_sub(start.elapsed())));
        if start.elapsed() >= timeout || !matches!(watch.signal()?, Signal::Waiting) {
            result = report(store, owner)?;
            if result.run.phase != "VERIFYING"
                || result.question.is_some()
                || start.elapsed() >= timeout
            {
                return Ok(result);
            }
        }
    }
}

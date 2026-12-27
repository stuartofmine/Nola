// SPDX-License-Identifier: AGPL-3.0-only
//! A private, single-job dialogue pipe. The supervisor owns the transport,
//! lease and request IDs. The runner can exchange only bounded UTF-8 text.
use super::*;
use crate::verify_runtime::dialogue::{
    exchange_text, MAX_ANSWER_BYTES, MAX_QUESTIONS, MAX_QUESTION_BYTES,
};
use std::io::{self, Write};
use std::process::{ChildStdin, ChildStdout};
use std::sync::mpsc::{self, Receiver};

const QUESTION: u32 = 1 << 31; // The final result has a small, untagged header length.
const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REPLY: u64 = 32 * 1024;

#[derive(Clone, Copy)]
pub(super) enum Transport<'a> {
    Http(&'a Client),
    Relay(&'a relay_worker::WorkerRelayClient),
}

pub(super) fn interactive(job: &Value) -> bool {
    job["question_protocol"] == 1
        && job["command"].is_null()
        && job["mode"] == "agent_loop"
        && matches!(job["model_source"].as_str(), Some("worker" | "delegated"))
}

pub(super) struct Session<'a> {
    pub(super) transport: Transport<'a>,
    pub(super) cfg: &'a WorkerCliConfig,
    pub(super) id: &'a str,
    pub(super) lease: &'a str,
    pub(super) cancel: &'a AtomicBool,
    pub(super) stop: &'a AtomicBool,
    pub(super) deadline: Instant,
}

impl Session<'_> {
    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
            || self.cancel.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
    }

    fn submit(&self, mut body: Value) -> Result<Option<Value>, ()> {
        let timeout = RPC_TIMEOUT.min(self.deadline.saturating_duration_since(Instant::now()));
        if self.stopped() {
            return Err(());
        }
        match self.transport {
            Transport::Http(client) => {
                let response = client
                    .post(format!(
                        "{}/api/workers/jobs/{}/question",
                        self.cfg.host, self.id
                    ))
                    .bearer_auth(&self.cfg.token)
                    .timeout(timeout)
                    .json(&body)
                    .send();
                let Ok(response) = response else {
                    return Ok(None);
                };
                if response.status().is_server_error() {
                    return Ok(None);
                }
                if !response.status().is_success() {
                    return Err(());
                }
                let mut data = Vec::new();
                if response.take(MAX_REPLY + 1).read_to_end(&mut data).is_err() {
                    return Ok(None);
                }
                if data.len() as u64 > MAX_REPLY {
                    return Err(());
                }
                serde_json::from_slice(&data).map(Some).map_err(|_| ())
            }
            Transport::Relay(relay) => {
                body["job_id"] = json!(self.id);
                Ok(relay
                    .request_cancellable("worker.question", body, timeout, &|| self.stopped())
                    .ok())
            }
        }
    }

    fn ask(&self, question: &str) -> Result<String, ()> {
        let question = exchange_text(question, MAX_QUESTION_BYTES).map_err(|_| ())?;
        let token = match self.transport {
            Transport::Http(_) => &self.cfg.token,
            Transport::Relay(relay) => &relay.worker_token,
        };
        if (!token.is_empty() && question.contains(token)) || question.contains(self.lease) {
            return Err(());
        }
        let id = nola_types::new_id();
        let mut request = json!({"lease_id": self.lease, "question_id": id, "question": question});
        let mut delay = Duration::from_millis(400);
        let mut failures = 0;
        loop {
            match self.submit(request.clone())? {
                Some(reply) => {
                    if self.stopped() || reply["ok"] != true || reply["question_id"] != id {
                        return Err(());
                    }
                    match reply["status"].as_str() {
                        Some("answered") => {
                            let answer = exchange_text(
                                reply["answer"].as_str().ok_or(())?,
                                MAX_ANSWER_BYTES,
                            )
                            .map_err(|_| ())?;
                            if (!token.is_empty() && answer.contains(token))
                                || answer.contains(self.lease)
                            {
                                return Err(());
                            }
                            return Ok(answer.into());
                        }
                        Some("pending") => {
                            // After acknowledgement only poll the same leased request.
                            request.as_object_mut().unwrap().remove("question");
                            failures = 0;
                        }
                        _ => return Err(()),
                    }
                }
                None if failures < 2 => failures += 1,
                None => return Err(()),
            }
            let until = Instant::now() + delay;
            while Instant::now() < until {
                if self.stopped() {
                    return Err(());
                }
                std::thread::sleep(
                    until
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(75)),
                );
            }
            delay = (delay * 2).min(Duration::from_secs(2));
        }
    }
}

fn read_size(reader: &mut impl Read) -> io::Result<u32> {
    let mut header = [0; 4];
    reader.read_exact(&mut header)?;
    Ok(u32::from_be_bytes(header))
}

fn read_text(reader: &mut impl Read, len: usize, limit: usize) -> io::Result<String> {
    if len > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; len];
    reader.read_exact(&mut text)?;
    String::from_utf8(text).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// Consume question frames before the usual terminal outcome, without ever
/// interpreting command output, model prose or artifact bytes as requests.
pub(super) fn read_result(
    stdout: &mut ChildStdout,
    stdin: &Mutex<ChildStdin>,
    session: Option<&Session<'_>>,
    max_result: usize,
) -> io::Result<Vec<u8>> {
    let mut count = 0;
    loop {
        let header = read_size(stdout)?;
        if header & QUESTION == 0 {
            let mut result = header.to_be_bytes().to_vec();
            stdout
                .take((max_result - 3) as u64)
                .read_to_end(&mut result)?;
            if result.len() > max_result {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(result);
        }
        let session = session.ok_or(io::ErrorKind::InvalidData)?;
        count += 1;
        if count > MAX_QUESTIONS {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let text = read_text(stdout, (header & !QUESTION) as usize, MAX_QUESTION_BYTES)?;
        // Zero length is an explicit failure; never reflect a server error or token.
        let answer = session.ask(&text).unwrap_or_default();
        let mut pipe = stdin.lock().unwrap_or_else(|e| e.into_inner());
        pipe.write_all(&(answer.len() as u32).to_be_bytes())?;
        pipe.write_all(answer.as_bytes())?;
        pipe.flush()?;
    }
}

/// This is the only reader of the runner's stdin after the optional key
/// handshake. EOF still kills the entire isolated group, including tools.
pub(super) fn monitor(mut stdin: io::Stdin, enabled: bool) -> Receiver<String> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        if enabled {
            while let Ok(size) = read_size(&mut stdin) {
                let Ok(answer) = read_text(&mut stdin, size as usize, MAX_ANSWER_BYTES) else {
                    break;
                };
                if tx.try_send(answer).is_err() {
                    break;
                }
            }
        } else {
            let _ = stdin.read(&mut [0; 1]);
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(0, libc::SIGKILL);
        }
        std::process::exit(1);
    });
    rx
}

pub(super) fn ask(replies: &Receiver<String>, question: &str) -> Result<String, String> {
    if question.is_empty() || question.len() > MAX_QUESTION_BYTES {
        return Err("Invalid verification question".into());
    }
    {
        let mut pipe = io::stdout().lock();
        pipe.write_all(&(QUESTION | question.len() as u32).to_be_bytes())
            .and_then(|_| pipe.write_all(question.as_bytes()))
            .and_then(|_| pipe.flush())
            .map_err(|_| "Cannot contact the worker supervisor")?;
    }
    replies
        .recv()
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Verification question unavailable or cancelled".into())
}

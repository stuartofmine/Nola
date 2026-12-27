// SPDX-License-Identifier: AGPL-3.0-only
//! Cancellable HTTP waits behind the synchronous provider adapter API.

use std::future::Future;
use std::io::{self, BufRead, Read};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, OnceLock,
};
use std::time::Duration;

use bytes::{Buf, Bytes};
use tokio::runtime::{Builder, Runtime};
use tokio::time::{timeout_at, Instant};

use crate::LlmError;

const CANCEL_POLL: Duration = Duration::from_millis(50);

pub(super) fn runtime() -> Result<&'static Runtime, LlmError> {
    // One I/O driver for all conversations. No per-request helper thread is left
    // blocked in send/read when its caller cancels.
    static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("nola-model-io")
                .enable_all()
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| LlmError::Http(e.clone()))
}

#[derive(Debug, thiserror::Error)]
pub(super) enum WaitError {
    #[error("request cancelled")]
    Cancelled,
    #[error("timed out waiting for the model endpoint")]
    Timeout,
    #[error("{0}")]
    Http(#[from] reqwest::Error),
}

pub(super) fn wait<T: Send>(
    runtime: &Runtime,
    duration: Duration,
    cancel: Option<&Arc<AtomicBool>>,
    future: impl Future<Output = reqwest::Result<T>> + Send,
) -> Result<T, WaitError> {
    let run = || {
        runtime.block_on(async {
            let deadline = Instant::now() + duration;
            let mut future = std::pin::pin!(future);
            loop {
                if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    return Err(WaitError::Cancelled);
                }
                let next = if cancel.is_some() {
                    deadline.min(Instant::now() + CANCEL_POLL)
                } else {
                    deadline
                };
                match timeout_at(next, future.as_mut()).await {
                    Ok(result) => return Ok(result?),
                    Err(_) if Instant::now() >= deadline => return Err(WaitError::Timeout),
                    Err(_) => {}
                }
            }
        })
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| {
            s.spawn(run)
                .join()
                .unwrap_or_else(|_| Err(WaitError::Cancelled))
        })
    } else {
        run()
    }
}

/// Use the same interruptible request and packet waits for paired Host
/// streams as the provider adapters. The caller retains HTTP status handling.
pub fn open_cancellable_response(
    request: reqwest::RequestBuilder,
    cancel: &Arc<AtomicBool>,
    initial_timeout: Duration,
    idle_timeout: Duration,
) -> Result<(reqwest::StatusCode, impl BufRead + '_), LlmError> {
    let io = runtime()?;
    let response = wait(io, initial_timeout, Some(cancel), request.send()).map_err(|error| {
        match error {
            WaitError::Cancelled => LlmError::Cancelled,
            other => LlmError::Http(other.to_string()),
        }
    })?;
    let status = response.status();
    Ok((status, ResponseReader::new(io, response, idle_timeout, Some(cancel))))
}

/// Exposes incoming bytes to the existing bounded SSE parsers. A partial line
/// does not block cancellation; each received chunk renews the idle deadline.
pub(super) struct ResponseReader<'a> {
    runtime: &'a Runtime,
    response: reqwest::Response,
    buffered: Bytes,
    idle: Duration,
    cancel: Option<&'a Arc<AtomicBool>>,
}

impl<'a> ResponseReader<'a> {
    pub(super) fn new(
        runtime: &'a Runtime,
        response: reqwest::Response,
        idle: Duration,
        cancel: Option<&'a Arc<AtomicBool>>,
    ) -> Self {
        Self {
            runtime,
            response,
            idle,
            cancel,
            buffered: Bytes::new(),
        }
    }
}

impl BufRead for ResponseReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.buffered.is_empty() {
            match wait(self.runtime, self.idle, self.cancel, self.response.chunk())
                .map_err(io::Error::other)?
            {
                Some(chunk) => self.buffered = chunk,
                None => break,
            }
        }
        Ok(&self.buffered)
    }

    fn consume(&mut self, amount: usize) {
        self.buffered.advance(amount);
    }
}

impl Read for ResponseReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}

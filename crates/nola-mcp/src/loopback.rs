// SPDX-License-Identifier: AGPL-3.0-only
//! Waits for a browser that comes back to this computer after a sign-in page.
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use url::Url;

use crate::common::{parse_http_request_line, read_http_header_block, write_http_response};

const MAX_HEADER_BYTES: usize = 16 * 1024;

/// What a request means for the sign-in, with the whole HTTP answer that the browser gets.
pub enum Visit<T> {
    Done(T, String),
    /// A page icon, a wrong state, … The wait goes on.
    Other(u16),
}

pub struct Loopback {
    listener: TcpListener,
    port: u16,
}

impl Loopback {
    /// Takes the first free port of `ports`; 0 is any free port.
    pub fn open(ports: &[u16]) -> std::io::Result<Self> {
        let addresses: Vec<_> = ports.iter().map(|port| std::net::SocketAddr::from(([127, 0, 0, 1], *port))).collect();
        let listener = TcpListener::bind(&addresses[..])?;
        listener.set_nonblocking(true)?;
        Ok(Self { port: listener.local_addr()?.port(), listener })
    }

    pub fn port(&self) -> u16 { self.port }

    /// `None` after `timeout`, or when `stop` is set.
    pub fn wait<T>(&self, timeout: Duration, stop: &AtomicBool, mut visit: impl FnMut(&Url) -> Visit<T>) -> Option<T> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = self.listener.accept() else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            // A browser may open a connection early and send nothing on it.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let Ok((head, _)) = read_http_header_block(&mut stream, MAX_HEADER_BYTES) else {
                write_http_response(&mut stream, "431 Request Header Fields Too Large", "text/plain", "");
                continue;
            };
            if head.is_empty() { continue; }
            let text = String::from_utf8_lossy(&head);
            let (method, target) = parse_http_request_line(&text);
            let address = Url::parse(&format!("http://127.0.0.1:{}{target}", self.port)).ok().filter(|_| method == "GET");
            match address.map_or(Visit::Other(400), |address| visit(&address)) {
                Visit::Done(value, answer) => {
                    let _ = stream.write_all(answer.as_bytes()).and_then(|()| stream.flush());
                    return Some(value);
                }
                Visit::Other(status) => write_http_response(&mut stream, if status == 404 { "404 Not Found" } else { "400 Bad Request" }, "text/plain", ""),
            }
        }
        None
    }
}

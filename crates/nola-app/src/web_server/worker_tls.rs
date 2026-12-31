// SPDX-License-Identifier: AGPL-3.0-only
//! Dedicated worker-only listener. The web control API is never exposed on this port.
use super::*;
use crate::verify_runtime::pair_code::Invite;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Mutex;

const IDENTITY: &str = "nola.worker.tls.v1";
const PORT: &str = "verify_worker_tls_port_v1";

#[derive(Serialize, Deserialize)]
struct Identity {
    cert: String,
    pem: String,
    key: String,
}

pub(super) struct Listener {
    bind: SocketAddr,
    lan_host: Option<crate::lan_discovery::LanHostAnnouncement>,
    active: Mutex<Option<Value>>,
    pub(super) invite: Arc<Mutex<Option<Invite>>>,
    shutdown: Arc<AtomicBool>,
}

impl Listener {
    pub(super) fn new(
        bind: SocketAddr,
        lan_host: Option<crate::lan_discovery::LanHostAnnouncement>,
        shutdown: Arc<AtomicBool>,
        store: &Store,
    ) -> Self {
        let this = Self {
            bind,
            lan_host,
            active: Mutex::new(None),
            invite: Default::default(),
            shutdown,
        };
        if store.get_kv(PORT).ok().flatten().is_some() && this.start(store).is_err() {
            eprintln!("Unable to restore worker TLS listener");
        }
        this
    }

    pub(super) fn is_loopback(&self) -> bool {
        self.bind.ip().is_loopback()
    }

    pub(super) fn start(&self, store: &Store) -> Result<Value, String> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| "Worker listener unavailable")?;
        // An invitation carries the address of the moment, not the one of the start.
        let with_address = |info: &Value| {
            let mut info = info.clone();
            info["host"] = json!(self.lan_host.as_ref().and_then(|host| host.ip()).map(|ip| ip.to_string()));
            info
        };
        if let Some(v) = active.as_ref() {
            return Ok(with_address(v));
        }
        let vault = crate::config::open_vault_for_store(store)?;
        let mut identity: Identity = match vault
            .get_secret(IDENTITY)
            .map_err(|_| "Worker vault unavailable")?
        {
            Some(raw) => serde_json::from_str(&zeroize::Zeroizing::new(raw))
                .map_err(|_| "Invalid TLS identity")?,
            None => {
                let rcgen::CertifiedKey { cert, key_pair } =
                    rcgen::generate_simple_self_signed(vec!["worker.nola.invalid".to_owned()])
                        .map_err(|_| "TLS generation failed")?;
                let id = Identity {
                    cert: B64.encode(cert.der()),
                    pem: cert.pem(),
                    key: key_pair.serialize_pem(),
                };
                let encoded = zeroize::Zeroizing::new(
                    serde_json::to_string(&id).map_err(|_| "TLS encoding failed")?,
                );
                vault
                    .set_secret(IDENTITY, &encoded)
                    .map_err(|_| "Cannot persist worker identity")?;
                id
            }
        };
        let mut addr = self.bind;
        let previous = store
            .get_kv(PORT)
            .map_err(|_| "Worker port unavailable")?
            .and_then(|v| v.as_u64())
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(0);
        addr.set_port(previous);
        let server = tiny_http::Server::https(
            addr,
            tiny_http::SslConfig {
                certificate: identity.pem.into_bytes(),
                private_key: std::mem::take(&mut identity.key).into_bytes(),
            },
        )
        .map_err(|_| "Cannot bind worker TLS port")?;
        let port = server.server_addr().to_ip().ok_or("No TLS port")?.port();
        store
            .set_kv(PORT, &json!(port))
            .map_err(|_| "Cannot persist worker port")?;
        let fingerprint = nola_types::sha256_hex(
            &B64.decode(&identity.cert)
                .map_err(|_| "Invalid host certificate")?,
        );
        let info = json!({"port":port,"certificate":identity.cert,"fingerprint":fingerprint});
        let shutdown = self.shutdown.clone();
        let invite = self.invite.clone();
        let store = store.clone();
        std::thread::Builder::new()
            .name("nola-worker-tls".into())
            .spawn(move || {
                let limiter = RequestLimiter::default_limits();
                while !shutdown.load(Ordering::Acquire) {
                    let mut req = match server.recv_timeout(Duration::from_millis(500)) {
                        Ok(Some(req)) => req,
                        Ok(None) => continue,
                        Err(_) => break,
                    };
                    let path = req.url().to_owned();
                    let method = req.method().clone();
                    if !req.secure() || !path.starts_with("/api/workers/") {
                        let _ = respond_json(req, 404, &json!({"error":"worker_route_not_found"}));
                        continue;
                    }
                    let Some(slot) =
                        limiter.try_acquire(classify_request_pool(&method, &path, None))
                    else {
                        let _ = respond_json(req, 503, &json!({"error":"server_busy"}));
                        continue;
                    };
                    let db = store.clone();
                    let cert_id = fingerprint.clone();
                    let invite = invite.clone();
                    let _ = std::thread::Builder::new()
                        .name("nola-worker-request".into())
                        .spawn(move || {
                            let _slot = slot;
                            if path.starts_with("/api/workers/code/") {
                                use std::io::Read;
                                let mut bytes = Vec::new();
                                let result = (|| {
                                    if method != Method::Post || req.body_length()? > 512 {
                                        return None;
                                    }
                                    req.as_reader().take(513).read_to_end(&mut bytes).ok()?;
                                    let body = serde_json::from_slice(&bytes).ok()?;
                                    Invite::reply(&mut *invite.lock().ok()?, &db, &path, &body)
                                })();
                                match result {
                                    Some(data) => {
                                        let _ = respond_json(req, 200, &data);
                                    }
                                    None => {
                                        let _ = respond_json(
                                            req,
                                            403,
                                            &json!({"error":"pairing_unavailable"}),
                                        );
                                    }
                                }
                                return;
                            }
                            match read_raw_body(&mut req) {
                                Ok(body) => workers::handle_worker_route(
                                    req,
                                    &db,
                                    &method,
                                    &path,
                                    &body,
                                    Some(&cert_id),
                                ),
                                Err(_) => {
                                    let _ =
                                        respond_json(req, 413, &json!({"error":"invalid_body"}));
                                }
                            }
                        });
                }
            })
            .map_err(|_| "Worker listener unavailable")?;
        let current = with_address(&info);
        *active = Some(info);
        Ok(current)
    }
}

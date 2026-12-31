// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::signature::{Ed25519KeyPair, KeyPair};

// Require the exact paired leaf in addition to normal WebPKI name, expiry,
// certificate chain and TLS handshake signature checks.
struct PinnedHost {
    leaf: rustls::Certificate,
    verifier: rustls::client::WebPkiVerifier,
}
impl rustls::client::ServerCertVerifier for PinnedHost {
    fn verify_server_cert(
        &self,
        leaf: &rustls::Certificate,
        chain: &[rustls::Certificate],
        name: &rustls::ServerName,
        scts: &mut dyn Iterator<Item = &[u8]>,
        ocsp: &[u8],
        now: std::time::SystemTime,
    ) -> Result<rustls::client::ServerCertVerified, rustls::Error> {
        if leaf != &self.leaf || !chain.is_empty() {
            return Err(rustls::Error::General("Worker certificate mismatch".into()));
        }
        self.verifier
            .verify_server_cert(leaf, chain, name, scts, ocsp, now)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Pin {
    pub(super) certificate: String,
    pub(super) address: std::net::SocketAddr,
}

/// Where hosts answer that have another address than at pairing, by certificate.
static MOVED: Mutex<BTreeMap<String, std::net::SocketAddr>> = Mutex::new(BTreeMap::new());

impl Pin {
    /// The same trust with the address that works now, for a process of its own.
    pub(super) fn now(&self) -> Self {
        let moved = MOVED.lock().unwrap_or_else(|e| e.into_inner()).get(&self.certificate).copied();
        Self { certificate: self.certificate.clone(), address: moved.unwrap_or(self.address) }
    }
}

/// Every new connection asks for the address, so running tasks follow the host as well.
struct CurrentAddress(Pin);
impl reqwest::dns::Resolve for CurrentAddress {
    fn resolve(&self, _: hyper::client::connect::dns::Name) -> reqwest::dns::Resolving {
        let address = self.0.now().address;
        Box::pin(async move { Ok(Box::new(std::iter::once(address)) as reqwest::dns::Addrs) })
    }
}

/// The host does not answer. Look for it on this network, where it can have got another
/// address. Only the paired certificate counts, whatever a device there says about itself.
pub(super) fn find_host(pin: &Pin) -> bool {
    let current = pin.now().address;
    let found = crate::lan_discovery::discover_lan_hosts(1_000).into_iter()
        .filter_map(|host| Some(std::net::SocketAddr::new(host.host.parse().ok()?, pin.address.port())));
    let Some(address) = std::iter::once(pin.address).chain(found).filter(|address| *address != current).find(|address| {
        client(Some(&Pin { certificate: pin.certificate.clone(), address: *address }), Duration::from_secs(3))
            .and_then(|client| client.get(format!("https://worker.nola.invalid:{}/", address.port())).send().map_err(|e| e.to_string())).is_ok()
    }) else { return false };
    MOVED.lock().unwrap_or_else(|e| e.into_inner()).insert(pin.certificate.clone(), address);
    true
}

pub(super) fn pin(host: &mut String, certificate: String) -> Result<Pin, String> {
    let url = url::Url::parse(host).map_err(|_| "Invalid worker host")?;
    if url.scheme() != "https"
        || !crate::verify_runtime::model::secure_endpoint(host)
        || url.path() != "/"
    {
        return Err("Expected the paired HTTPS worker address".into());
    }
    let address = url
        .socket_addrs(|| None)
        .map_err(|_| "Cannot resolve worker host")?
        .into_iter()
        .next()
        .ok_or("Missing worker address")?;
    *host = format!("https://worker.nola.invalid:{}", address.port());
    Ok(Pin {
        certificate,
        address,
    })
}

pub(super) fn client(pin: Option<&Pin>, timeout: Duration) -> Result<Client, String> {
    let mut builder = match pin {
        Some(pin) => reqwest::blocking::ClientBuilder::from(reqwest::Client::builder().dns_resolver(Arc::new(CurrentAddress(pin.clone())))),
        None => Client::builder(),
    }
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout);
    if let Some(pin) = pin {
        let der = B64
            .decode(&pin.certificate)
            .map_err(|_| "Invalid certificate pin")?;
        let leaf = rustls::Certificate(der);
        let mut roots = rustls::RootCertStore::empty();
        roots.add(&leaf).map_err(|_| "Invalid paired certificate")?;
        let verifier = PinnedHost {
            leaf,
            verifier: rustls::client::WebPkiVerifier::new(roots, None),
        };
        let config = rustls::ClientConfig::builder()
            .with_safe_default_cipher_suites()
            .with_safe_default_kx_groups()
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| "TLS 1.3 unavailable")?
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        builder = builder
            .use_preconfigured_tls(config)
            .https_only(true);
    }
    builder
        .build()
        .map_err(|_| "Cannot configure worker transport".into())
}

pub(super) fn authenticate(client: &Client, cfg: &mut WorkerCliConfig) -> Result<(), String> {
    let home = crate::config::default_home_dir();
    if !home.is_absolute() {
        return Err("Worker identity requires a home directory".into());
    }
    let vault = nola_store::Vault::open_shared(&home.join(".nola/worker-identity.vault"))
        .map_err(|_| "Cannot open worker vault")?;
    let pin = cfg.pin.as_ref().ok_or("Missing paired identity")?;
    let fingerprint = nola_types::sha256_hex(
        &B64.decode(&pin.certificate)
            .map_err(|_| "Invalid certificate")?,
    );
    let token_hash = nola_types::sha256_hex(cfg.token.as_bytes());
    let trust_id = format!("worker_tls_pin_v1_{token_hash}");
    if vault
        .get_secret(&trust_id)
        .map_err(|_| "Cannot read paired identity")?
        .is_some_and(|saved| saved != fingerprint)
    {
        return Err("Paired certificate changed. Pair the worker again.".into());
    }
    let name = "worker_ed25519_v1";
    let raw = match vault
        .get_secret(name)
        .map_err(|_| "Cannot access worker identity")?
    {
        Some(raw) => raw,
        None => {
            let key = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .map_err(|_| "Cannot generate worker key")?;
            let encoded = B64.encode(key.as_ref());
            vault
                .set_secret(name, &encoded)
                .map_err(|_| "Cannot save worker identity")?;
            encoded
        }
    };
    let encoded = zeroize::Zeroizing::new(raw);
    let bytes = zeroize::Zeroizing::new(
        B64.decode(encoded.as_bytes())
            .map_err(|_| "Invalid worker identity")?,
    );
    let key = Ed25519KeyPair::from_pkcs8(&bytes).map_err(|_| "Invalid worker identity")?;
    let refused = "Worker authentication failed. Verify the paired host, identity and model source.";
    let exchange = |sig: Option<String>| -> Result<Value, reqwest::Error> {
        client.post(format!("{}/api/workers/session",cfg.host)).bearer_auth(&cfg.token)
            .json(&json!({"source":cfg.model_source,"key":hex::encode(key.public_key()),"signature":sig}))
            .send().and_then(|r|r.error_for_status()).and_then(|r|r.json::<Value>())
    };
    let challenge = match exchange(None) {
        Err(error) if error.status().is_none() && find_host(pin) => exchange(None),
        answer => answer,
    }.map_err(|_| refused)?;
    let nonce = challenge["challenge"]
        .as_str()
        .filter(|s| s.len() == 64)
        .ok_or("Missing worker challenge")?;
    let challenge = crate::verify_runtime::pairing::proof_message(
        &cfg.model_source,
        &token_hash,
        &fingerprint,
        nonce,
    );
    let signature = key.sign(challenge.as_bytes());
    let response = exchange(Some(hex::encode(signature))).map_err(|_| refused)?;
    let session = response["session"]
        .as_str()
        .filter(|s| s.len() == 64)
        .ok_or("Missing worker session")?;
    vault
        .set_secret(&trust_id, &fingerprint)
        .map_err(|_| "Cannot persist paired identity")?;
    cfg.token.push('.');
    cfg.token.push_str(session);
    Ok(())
}

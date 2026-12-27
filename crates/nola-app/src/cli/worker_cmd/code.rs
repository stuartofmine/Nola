// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use crate::verify_runtime::pair_code;

fn read(mut response: reqwest::blocking::Response) -> Option<Value> {
    if !response.status().is_success() {
        return None;
    }
    let mut data = zeroize::Zeroizing::new(Vec::new());
    response.by_ref().take(8193).read_to_end(&mut data).ok()?;
    if data.len() > 8192 {
        return None;
    }
    serde_json::from_slice(&data).ok()
}

pub(super) fn exchange(
    address: &str,
    code: &str,
    preview: bool,
    expected: Option<&str>,
    fingerprint: Option<&str>,
) -> Option<Vec<String>> {
    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let address = address
        .trim()
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let socket = address.parse::<std::net::SocketAddr>().ok()?;
    if socket.port() == 0 || socket.ip().is_unspecified() || socket.ip().is_multicast() {
        return None;
    }
    let origin = format!("https://{socket}");
    let (state, share) = pair_code::begin(code);
    // This one request transmits only a public PAKE element. No credentials, redirects,
    // proxy, cookies or trust decisions on the bootstrap channel.
    let transport = Client::builder()
        .use_rustls_tls()
        .no_proxy()
        .https_only(true)
        .danger_accept_invalid_certs(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
        .ok()?;
    let reply = read(
        transport
            .post(format!("{origin}/api/workers/code/start"))
            .json(&json!({"share":hex::encode(share)}))
            .send()
            .ok()?,
    )?;
    let meta = pair_code::open(state, &reply)?;
    let certificate = meta["certificate"].as_str()?;
    let source = meta["source"].as_str()?;
    let cap = meta["cap"].as_str()?;
    if meta["os"] != default_os_name()
        || !matches!(source, "host" | "worker" | "delegated")
        || !matches!(cap, "gui" | "default" | "headless")
    {
        return None;
    }
    let mut url = origin.clone();
    let pin = identity::pin(&mut url, certificate.to_owned()).ok()?;
    let client = identity::client(Some(&pin), Duration::from_secs(8)).ok()?;
    let token = if preview {
        // Never returned by preview; the real token is redeemed only after confirmation.
        format!("nola_wrk_{}", "0".repeat(48))
    } else {
        if expected != Some(source) {
            return None;
        }
        let der = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(certificate)
            .ok()?;
        if fingerprint.is_some_and(|f| f != nola_types::sha256_hex(&der)) {
            return None;
        }
        read(
            client
                .post(format!("{url}/api/workers/code/claim"))
                .json(&json!({"claim":meta["claim"]}))
                .send()
                .ok()?,
        )?["token"]
            .as_str()?
            .to_owned()
    };
    Some(
        [
            "--host",
            &origin,
            "--token",
            &token,
            "--os",
            default_os_name(),
            "--cap",
            cap,
            "--model-source",
            source,
            "--slots",
            if cfg!(windows) || cap == "gui" {
                "1"
            } else {
                "2"
            },
            "--trust",
            certificate,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    )
}

pub(super) fn interactive(args: &[String]) -> Result<Vec<String>, String> {
    let [flag, host, mode, source, rest @ ..] = args else {
        return Err(messages::options().into());
    };
    if flag != "--pair"
        || mode != "--model-source"
        || !matches!(source.as_str(), "host" | "worker" | "delegated")
        || rest.chunks(2).any(|p| {
            p.len() != 2
                || p[1].is_empty() || p[1].starts_with("--")
                || (p[0] == "--config" && source != "worker")
                || (p[0] == "--slots" && !matches!(p[1].parse::<usize>(), Ok(1..=32)))
                || (p[0] == "--tasks" && !matches!(p[1].as_str(), "all" | "models" | "commands"))
                || !matches!(
                    p[0].as_str(),
                    "--slots" | "--tasks" | "--config" | "--work-dir" | "--share-bot"
                )
        })
    {
        return Err(messages::options().into());
    }
    // Validate the local selection before consuming the single-use pairing code.
    let ids = rest
        .chunks_exact(2)
        .filter(|p| p[0] == "--share-bot")
        .map(|p| p[1].clone())
        .collect::<Vec<_>>();
    let tasks = rest
        .chunks_exact(2)
        .rev()
        .find(|p| p[0] == "--tasks")
        .map_or("models", |p| p[1].as_str());
    selected_bots(&ids, source, tasks, BotStore::Local)?;
    #[cfg(windows)]
    if tasks != "models" {
        if rest.chunks_exact(2).rev().find(|p| p[0] == "--slots")
            .is_some_and(|p| p[1].parse::<usize>() != Ok(1))
        {
            return Err(messages::options().into());
        }
        windows_sandbox::check()?;
    }
    let code = zeroize::Zeroizing::new(
        rpassword::prompt_password(messages::pin()).map_err(|_| messages::pairing())?,
    );
    let mut paired = exchange(host, &code, false, Some(source), None).ok_or_else(messages::pairing)?;
    paired.extend_from_slice(rest);
    Ok(paired)
}

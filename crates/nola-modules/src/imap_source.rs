// SPDX-License-Identifier: AGPL-3.0-only
//! Read-only IMAP4rev1 Email DataSource connector (Gmail / Outlook / iCloud / QQ / 163 / custom)
//! with OS-native TLS (`native-tls`) and Muse-style hard security filtering that blocks
//! one-time verification codes (OTPs), password-reset links, and login magic links
//! before any email content enters FTS5 RAG or LLM context.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use base64::Engine;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use native_tls::TlsConnector;
use regex::Regex;
use serde_json::{json, Value};

const DEFAULT_IMAP_PORT: u16 = 993;
const IMAP_IO_TIMEOUT: Duration = Duration::from_secs(12);
const DEFAULT_MAX_MESSAGES: usize = 50;
const HARD_MAX_MESSAGES: usize = 200;
const MAX_BODY_PEEK_BYTES: usize = 8192;

#[derive(Debug, Clone)]
pub struct ImapConnectionSpec {
    pub host: String,
    pub port: u16,
    pub use_tls: bool,
    pub username: String,
    pub password: String,
    pub mailbox: String,
    pub max_messages: usize,
}

#[derive(Debug, Clone)]
pub struct ImapEmailMessage {
    pub seq: usize,
    pub subject: String,
    pub from: String,
    pub to: String,
    pub date: String,
    pub message_id: String,
    pub body: String,
    pub security_redacted: bool,
    pub redaction_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImapProbeResult {
    pub host: String,
    pub port: u16,
    pub mailbox: String,
    pub message_count: usize,
}

#[derive(Debug, Clone)]
pub struct ImapFetchResult {
    pub mailbox: String,
    pub total_messages: usize,
    pub messages: Vec<ImapEmailMessage>,
    pub redacted_security_emails: usize,
}

#[derive(Debug, Clone)]
pub struct SanitizedEmail {
    pub body: String,
    pub redacted: bool,
    pub reason: Option<String>,
}

/// Built-in Muse-style email / connector presets for 1-click setup across Web & native apps.
pub fn builtin_connector_presets() -> Value {
    json!([
        {
            "id": "gmail_imap",
            "name": "Gmail",
            "kind": "imap",
            "host": "imap.gmail.com:993",
            "mailbox": "INBOX",
            "authType": "app_password",
            "helpUrl": "https://myaccount.google.com/apppasswords"
        },
        {
            "id": "outlook_imap",
            "name": "Outlook / Office 365",
            "kind": "imap",
            "host": "outlook.office365.com:993",
            "mailbox": "INBOX",
            "authType": "app_password",
            "helpUrl": "https://account.microsoft.com/security"
        },
        {
            "id": "icloud_imap",
            "name": "iCloud Mail",
            "kind": "imap",
            "host": "imap.mail.me.com:993",
            "mailbox": "INBOX",
            "authType": "app_password",
            "helpUrl": "https://account.apple.com"
        },
        {
            "id": "qq_imap",
            "name": "QQ Mail",
            "kind": "imap",
            "host": "imap.qq.com:993",
            "mailbox": "INBOX",
            "authType": "app_password",
            "helpUrl": "https://mail.qq.com"
        },
        {
            "id": "netease_163_imap",
            "name": "163 Mail",
            "kind": "imap",
            "host": "imap.163.com:993",
            "mailbox": "INBOX",
            "authType": "app_password",
            "helpUrl": "https://mail.163.com"
        }
    ])
}

/// Muse-style hard security filter: blocks OTP / 2FA verification codes, password resets,
/// and login magic links before any email body is indexed into FTS5 or exposed to an LLM.
pub fn sanitize_email_for_ai(subject: &str, from: &str, raw_body: &str) -> SanitizedEmail {
    let combined_lower = format!(
        "{}\n{}\n{}",
        subject.to_ascii_lowercase(),
        from.to_ascii_lowercase(),
        raw_body.to_ascii_lowercase()
    );

    const OTP_KEYWORDS: &[&str] = &[
        "verification code",
        "verify your",
        "one-time passcode",
        "one-time password",
        "one time passcode",
        "one time password",
        "security code",
        "login code",
        "sign-in code",
        "signin code",
        "passcode",
        "two-factor",
        "2fa code",
        "mfa code",
        "authentication code",
        "confirm your login",
        "验证码",
        "动态码",
        "校验码",
        "安全码",
        "一次性密码",
        "登录验证",
        "認証コード",
        "確認コード",
        "인증 코드",
        "인증번호",
    ];
    if OTP_KEYWORDS.iter().any(|kw| combined_lower.contains(kw)) {
        return SanitizedEmail {
            body: "[REDACTED BY NOLA SECURITY FILTER: verification code / OTP email blocked]"
                .to_string(),
            redacted: true,
            reason: Some("otp_or_verification_code".to_string()),
        };
    }

    const RESET_KEYWORDS: &[&str] = &[
        "reset your password",
        "password reset",
        "recover your account",
        "magic link",
        "magic sign-in",
        "sign-in link",
        "login link",
        "重置密码",
        "找回密码",
        "登录链接",
        "パスワードをリセット",
        "비밀번호 재설정",
    ];
    if RESET_KEYWORDS.iter().any(|kw| combined_lower.contains(kw)) {
        return SanitizedEmail {
            body: "[REDACTED BY NOLA SECURITY FILTER: password reset / login link email blocked]"
                .to_string(),
            redacted: true,
            reason: Some("password_reset_or_magic_link".to_string()),
        };
    }

    const SENSITIVE_URL_PATTERNS: &[&str] = &[
        "reset-password",
        "reset_password",
        "password-reset",
        "password_reset",
        "magic-link",
        "magic_link",
        "verify-email",
        "auth/callback",
        "oauth/callback",
    ];
    if SENSITIVE_URL_PATTERNS
        .iter()
        .any(|pat| combined_lower.contains(pat))
    {
        return SanitizedEmail {
            body: "[REDACTED BY NOLA SECURITY FILTER: sensitive authentication link blocked]"
                .to_string(),
            redacted: true,
            reason: Some("sensitive_auth_link".to_string()),
        };
    }

    // Inline redaction for any sensitive query parameters (e.g. ?token=..., &otp=..., &code=...)
    let sanitized = Regex::new(r"(?i)([?&](?:token|otp|code|auth|secret|sig|signature)=)[^&\s<>]+")
        .map(|re| re.replace_all(raw_body, "${1}[REDACTED]").into_owned())
        .unwrap_or_else(|_| raw_body.to_string());

    SanitizedEmail {
        body: sanitized,
        redacted: false,
        reason: None,
    }
}

fn infer_preset_host(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "gmail" || lower.ends_with("@gmail.com") || lower.ends_with("@googlemail.com") {
        Some("imap.gmail.com")
    } else if lower == "outlook"
        || lower.ends_with("@outlook.com")
        || lower.ends_with("@hotmail.com")
        || lower.ends_with("@live.com")
    {
        Some("outlook.office365.com")
    } else if lower == "icloud"
        || lower.ends_with("@icloud.com")
        || lower.ends_with("@me.com")
        || lower.ends_with("@mac.com")
    {
        Some("imap.mail.me.com")
    } else if lower == "qq" || lower.ends_with("@qq.com") {
        Some("imap.qq.com")
    } else if lower == "163" || lower.ends_with("@163.com") {
        Some("imap.163.com")
    } else {
        None
    }
}

/// Parse an IMAP connection spec from a DataSource record + Vault secret.
pub fn parse_imap_spec(
    location: &str,
    metadata: &Value,
    vault_secret: Option<&str>,
) -> Result<ImapConnectionSpec, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("missing IMAP server location (e.g. imap.gmail.com:993)".into());
    }

    let mut use_tls = true;
    let rest = if let Some(s) = loc.strip_prefix("imaps://") {
        s
    } else if let Some(s) = loc.strip_prefix("imap+test://") {
        let allow_test = std::env::var("NOLA_ALLOW_TEST_IMAP_LOOPBACK")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if !allow_test {
            return Err("insecure imap+test:// is disabled outside test environments".into());
        }
        use_tls = false;
        s
    } else if let Some(s) = loc.strip_prefix("imap://") {
        // Default to TLS on port 993 unless explicitly test loopback
        s
    } else {
        loc
    };

    let (host_port_part, path_mailbox) = match rest.split_once('/') {
        Some((hp, mb)) => (hp.trim(), Some(mb.trim())),
        None => (rest.trim(), None),
    };

    let (host, port) = if let Some(preset) = infer_preset_host(host_port_part) {
        (preset.to_string(), DEFAULT_IMAP_PORT)
    } else if let Some((h, p_str)) = host_port_part.rsplit_once(':') {
        let p = p_str
            .parse::<u16>()
            .map_err(|_| format!("invalid IMAP port in '{loc}'"))?;
        (h.trim().to_string(), p)
    } else {
        (host_port_part.to_string(), DEFAULT_IMAP_PORT)
    };

    if host.is_empty() {
        return Err(format!("invalid IMAP host in '{loc}'"));
    }

    let username = metadata
        .get("username")
        .or_else(|| metadata.get("email"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if loc.contains('@') && !loc.contains("://") {
                Some(loc)
            } else {
                None
            }
        })
        .ok_or_else(|| "missing IMAP username/email in data source metadata".to_string())?
        .to_string();

    let password = vault_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "missing IMAP app password (save an app password in the data source settings)".to_string()
        })?
        .to_string();

    let mailbox = metadata
        .get("mailbox")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| path_mailbox.filter(|s| !s.is_empty()))
        .unwrap_or("INBOX")
        .to_string();

    let max_messages = metadata
        .get("maxMessages")
        .or_else(|| metadata.get("max_messages"))
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, HARD_MAX_MESSAGES))
        .unwrap_or(DEFAULT_MAX_MESSAGES);

    Ok(ImapConnectionSpec {
        host,
        port,
        use_tls,
        username,
        password,
        mailbox,
        max_messages,
    })
}

trait ImapStream: Read + Write {}
impl<T: Read + Write> ImapStream for T {}

fn connect_imap_stream(spec: &ImapConnectionSpec) -> Result<Box<dyn ImapStream>, String> {
    let allow_loopback = !spec.use_tls
        && std::env::var("NOLA_ALLOW_TEST_IMAP_LOOPBACK")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let addrs: Vec<_> = (spec.host.as_str(), spec.port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {}:{}: {e}", spec.host, spec.port))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("no addresses resolved for {}:{}", spec.host, spec.port));
    }
    let chosen = addrs
        .into_iter()
        .find(|addr| allow_loopback || !nola_tools::web::is_forbidden_ip(addr.ip()))
        .ok_or_else(|| {
            format!(
                "refused to connect to private/loopback IMAP address for {}",
                spec.host
            )
        })?;

    let tcp = TcpStream::connect_timeout(&chosen, IMAP_IO_TIMEOUT)
        .map_err(|e| format!("failed to connect to {}:{}: {e}", spec.host, spec.port))?;
    let _ = tcp.set_read_timeout(Some(IMAP_IO_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(IMAP_IO_TIMEOUT));

    if spec.use_tls {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            let connector = TlsConnector::new().map_err(|e| format!("TLS init failed: {e}"))?;
            let tls = connector
                .connect(&spec.host, tcp)
                .map_err(|e| format!("TLS handshake failed for {}: {e}", spec.host))?;
            Ok(Box::new(tls))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let mut root_store = rustls::RootCertStore::empty();
            root_store.add_trust_anchors(webpki_roots::TLS_SERVER_ROOTS.iter().map(|ta| {
                rustls::OwnedTrustAnchor::from_subject_spki_name_constraints(
                    ta.subject,
                    ta.spki,
                    ta.name_constraints,
                )
            }));
            let config = std::sync::Arc::new(
                rustls::ClientConfig::builder()
                    .with_safe_defaults()
                    .with_root_certificates(root_store)
                    .with_no_client_auth(),
            );
            let server_name = rustls::ServerName::try_from(spec.host.as_str())
                .map_err(|_| format!("invalid TLS server name: {}", spec.host))?;
            let conn = rustls::ClientConnection::new(config, server_name)
                .map_err(|e| format!("TLS init failed: {e}"))?;
            Ok(Box::new(rustls::StreamOwned::new(conn, tcp)))
        }
    } else {
        Ok(Box::new(tcp))
    }
}

fn escape_imap_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        if ch == '\\' || ch == '"' {
            out.push('\\');
        }
        if ch != '\r' && ch != '\n' {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

struct ImapSession {
    reader: BufReader<Box<dyn ImapStream>>,
    tag_counter: u32,
}

impl ImapSession {
    fn open(spec: &ImapConnectionSpec) -> Result<Self, String> {
        let stream = connect_imap_stream(spec)?;
        let mut session = Self {
            reader: BufReader::new(stream),
            tag_counter: 0,
        };
        let mut greeting = String::new();
        session
            .reader
            .read_line(&mut greeting)
            .map_err(|e| format!("failed to read IMAP greeting: {e}"))?;
        if !greeting.trim_start().starts_with("* OK") && !greeting.trim_start().starts_with("* PREAUTH") {
            return Err(format!("unexpected IMAP greeting: {}", greeting.trim()));
        }
        Ok(session)
    }

    fn next_tag(&mut self) -> String {
        self.tag_counter += 1;
        format!("A{:04}", self.tag_counter)
    }

    fn send_command(&mut self, cmd: &str) -> Result<Vec<String>, String> {
        let tag = self.next_tag();
        let line = format!("{tag} {cmd}\r\n");
        self.reader
            .get_mut()
            .write_all(line.as_bytes())
            .map_err(|e| format!("IMAP write failed: {e}"))?;
        self.reader
            .get_mut()
            .flush()
            .map_err(|e| format!("IMAP flush failed: {e}"))?;

        let mut lines = Vec::new();
        let ok_prefix = format!("{tag} OK");
        let no_prefix = format!("{tag} NO");
        let bad_prefix = format!("{tag} BAD");

        loop {
            let mut buf = String::new();
            let n = self
                .reader
                .read_line(&mut buf)
                .map_err(|e| format!("IMAP read failed: {e}"))?;
            if n == 0 {
                return Err("IMAP server closed connection unexpectedly".into());
            }
            let trimmed = buf.trim_end_matches(&['\r', '\n'][..]).to_string();
            if trimmed.starts_with(&ok_prefix) {
                return Ok(lines);
            }
            if trimmed.starts_with(&no_prefix) || trimmed.starts_with(&bad_prefix) {
                return Err(format!("IMAP command rejected: {trimmed}"));
            }
            // Handle IMAP literal `{N}` continuation cleanly so binary/multiline bodies never desync
            if let Some(lit_len) = parse_imap_literal_len(&trimmed) {
                lines.push(trimmed);
                let keep_len = lit_len.min(MAX_BODY_PEEK_BYTES * 2);
                let mut lit_buf = vec![0u8; keep_len];
                self.reader
                    .read_exact(&mut lit_buf)
                    .map_err(|e| format!("IMAP literal read failed: {e}"))?;
                let mut remaining = lit_len.saturating_sub(keep_len);
                let mut discard = [0u8; 4096];
                while remaining > 0 {
                    let chunk = remaining.min(discard.len());
                    self.reader
                        .read_exact(&mut discard[..chunk])
                        .map_err(|e| format!("IMAP literal drain failed: {e}"))?;
                    remaining -= chunk;
                }
                lines.push(String::from_utf8_lossy(&lit_buf).into_owned());
            } else {
                lines.push(trimmed);
            }
        }
    }

    fn login(&mut self, user: &str, pass: &str) -> Result<(), String> {
        let cmd = format!("LOGIN {} {}", escape_imap_quoted(user), escape_imap_quoted(pass));
        self.send_command(&cmd)
            .map(|_| ())
            .map_err(|_| "IMAP authentication failed (check email address and app password)".to_string())
    }

    fn examine(&mut self, mailbox: &str) -> Result<usize, String> {
        let cmd = format!("EXAMINE {}", escape_imap_quoted(mailbox));
        let lines = self.send_command(&cmd)?;
        let mut exists = 0usize;
        for line in lines {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 && parts[0] == "*" && parts[2].eq_ignore_ascii_case("EXISTS") {
                if let Ok(n) = parts[1].parse::<usize>() {
                    exists = n;
                }
            }
        }
        Ok(exists)
    }

    fn logout(mut self) {
        let _ = self.send_command("LOGOUT");
    }
}

fn parse_imap_literal_len(line: &str) -> Option<usize> {
    let trimmed = line.trim_end();
    if !trimmed.ends_with('}') {
        return None;
    }
    let open = trimmed.rfind('{')?;
    let inner = &trimmed[open + 1..trimmed.len() - 1];
    inner.parse::<usize>().ok()
}

/// Decode common RFC 2047 MIME encoded-words (`=?UTF-8?B?...?=` and `=?UTF-8?Q?...?=`).
fn decode_rfc2047(input: &str) -> String {
    let Ok(re) = Regex::new(r"(?i)=\?([^?]+)\?([BQ])\?([^?]+)\?=") else {
        return input.to_string();
    };
    re.replace_all(input, |caps: &regex::Captures| {
        let encoding = caps[2].to_ascii_uppercase();
        let payload = &caps[3];
        if encoding == "B" {
            base64::engine::general_purpose::STANDARD
                .decode(payload.as_bytes())
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_else(|| caps[0].to_string())
        } else {
            let mut bytes = Vec::with_capacity(payload.len());
            let raw = payload.as_bytes();
            let mut i = 0;
            while i < raw.len() {
                if raw[i] == b'_' {
                    bytes.push(b' ');
                    i += 1;
                } else if raw[i] == b'=' && i + 2 < raw.len() {
                    if let Ok(hex_str) = std::str::from_utf8(&raw[i + 1..i + 3]) {
                        if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                            bytes.push(val);
                            i += 3;
                            continue;
                        }
                    }
                    bytes.push(raw[i]);
                    i += 1;
                } else {
                    bytes.push(raw[i]);
                    i += 1;
                }
            }
            String::from_utf8(bytes).unwrap_or_else(|_| caps[0].to_string())
        }
    })
    .into_owned()
}

fn parse_headers_block(raw: &str) -> (String, String, String, String, String) {
    let mut subject = String::new();
    let mut from = String::new();
    let mut to = String::new();
    let mut date = String::new();
    let mut message_id = String::new();

    for line in raw.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = decode_rfc2047(v.trim());
            match key.as_str() {
                "subject" => subject = val,
                "from" => from = val,
                "to" => to = val,
                "date" => date = val,
                "message-id" => message_id = val,
                _ => {}
            }
        }
    }
    (subject, from, to, date, message_id)
}

fn strip_basic_html(raw: &str) -> String {
    if !raw.contains('<') {
        return raw.trim().to_string();
    }
    let no_script =
        Regex::new(r"(?is)<script\b[^>]*>.*?</script>|<style\b[^>]*>.*?</style>")
            .map(|re| re.replace_all(raw, " ").into_owned())
            .unwrap_or_else(|_| raw.to_string());
    // Strip inline formatting tags with empty string so split words (`<b>ver</b><b>ification</b>`)
    // cannot evade security keyword matching; replace block/other tags with space.
    let no_inline =
        Regex::new(r"(?is)</?(?:b|strong|i|em|u|span|font|mark|small|sub|sup)\b[^>]*>")
            .map(|re| re.replace_all(&no_script, "").into_owned())
            .unwrap_or(no_script);
    let no_tags = Regex::new(r"(?s)<[^>]+>")
        .map(|re| re.replace_all(&no_inline, " ").into_owned())
        .unwrap_or(no_inline);
    // Decode quoted-printable soft line breaks and hex escapes before entity decoding.
    let qp_decoded = decode_quoted_printable_best_effort(&no_tags);
    qp_decoded
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_quoted_printable_best_effort(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if bytes[i + 1] == b'\r' && i + 2 < bytes.len() && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                ) {
                    out.push(((hi << 4) | lo) as u8);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Real bounded read-only IMAP probe (`LOGIN` + `EXAMINE` + `LOGOUT`).
pub fn probe_imap_mailbox(spec: &ImapConnectionSpec) -> Result<ImapProbeResult, String> {
    let mut session = ImapSession::open(spec)?;
    session.login(&spec.username, &spec.password)?;
    let count = session.examine(&spec.mailbox)?;
    session.logout();
    Ok(ImapProbeResult {
        host: spec.host.clone(),
        port: spec.port,
        mailbox: spec.mailbox.clone(),
        message_count: count,
    })
}

/// Fetch recent messages read-only via `BODY.PEEK` and apply Muse-style OTP/reset security filtering.
pub fn fetch_recent_imap_messages(spec: &ImapConnectionSpec) -> Result<ImapFetchResult, String> {
    let mut session = ImapSession::open(spec)?;
    session.login(&spec.username, &spec.password)?;
    let total = session.examine(&spec.mailbox)?;

    let mut messages = Vec::new();
    let mut redacted_security_emails = 0usize;

    if total > 0 {
        let start = total.saturating_sub(spec.max_messages) + 1;
        for seq in (start..=total).rev() {
            let hdr_lines = session
                .send_command(&format!(
                    "FETCH {seq} (BODY.PEEK[HEADER.FIELDS (FROM TO SUBJECT DATE MESSAGE-ID)])"
                ))
                .unwrap_or_default();
            let hdr_raw = hdr_lines
                .iter()
                .skip(1)
                .filter(|l| l.as_str() != ")")
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            let (subject, from, to, date, message_id) = parse_headers_block(&hdr_raw);

            let body_lines = session
                .send_command(&format!(
                    "FETCH {seq} (BODY.PEEK[TEXT]<0.{MAX_BODY_PEEK_BYTES}>)"
                ))
                .unwrap_or_default();
            let raw_body = body_lines
                .iter()
                .skip(1)
                .filter(|l| l.as_str() != ")")
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            let clean_body = strip_basic_html(&raw_body);
            let sanitized = sanitize_email_for_ai(&subject, &from, &clean_body);
            let safe_subject = if sanitized.redacted {
                redacted_security_emails += 1;
                "[Redacted security email]".to_string()
            } else {
                subject
            };
            messages.push(ImapEmailMessage {
                seq,
                subject: safe_subject,
                from,
                to,
                date,
                message_id,
                body: sanitized.body,
                security_redacted: sanitized.redacted,
                redaction_reason: sanitized.reason,
            });
        }
    }

    session.logout();
    Ok(ImapFetchResult {
        mailbox: spec.mailbox.clone(),
        total_messages: total,
        messages,
        redacted_security_emails,
    })
}

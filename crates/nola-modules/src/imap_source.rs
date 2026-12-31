// SPDX-License-Identifier: AGPL-3.0-only
//! Read-only IMAP4rev1 Email DataSource connector (Gmail / iCloud / QQ / 163 / custom)
//! with OS-native TLS (`native-tls`) and Muse-style hard security filtering that blocks
//! one-time verification codes (OTPs), password-reset links, and login magic links
//! before any email content enters FTS5 RAG or LLM context.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use mail_parser::{Address, MessageParser};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use native_tls::TlsConnector;
use regex::Regex;
use serde_json::{json, Value};

const DEFAULT_IMAP_PORT: u16 = 993;
const IMAP_IO_TIMEOUT: Duration = Duration::from_secs(12);
const DEFAULT_MAX_MESSAGES: usize = 50;
const HARD_MAX_MESSAGES: usize = 200;
/// Enough for long headers and the text of a mail; attachments follow the text.
const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_BODY_CHARS: usize = 24_000;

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
pub const WRONG_PASSWORD: &str = "IMAP authentication failed (check email address and app password)";
pub const MICROSOFT_REFUSES_PASSWORDS: &str = "Microsoft no longer accepts passwords for reading mail over IMAP, not even app passwords";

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
    // Line breaks and invisible characters inside a phrase must not hide it.
    let combined_lower = [subject, from, raw_body].join("\n").to_lowercase()
        .replace(|c| matches!(c, '\u{ad}' | '\u{34f}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'), "")
        .split_whitespace().collect::<Vec<_>>().join(" ");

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
        "驗證碼",
        "動態碼",
        "動態密碼",
        "动态密码",
        "一次性密碼",
        "安全碼",
        "bestätigungscode",
        "sicherheitscode",
        "código de verificación",
        "código de seguridad",
        "code de vérification",
        "code de sécurité",
        "код подтверждения",
        "проверочный код",
        "código de verificação",
        "código de segurança",
        "codice di verifica",
        "codice di sicurezza",
        "kode verifikasi",
        "رمز التحقق",
        "सत्यापन कोड",
    ];
    // "482913 is your Example code"
    let code_first = Regex::new(r"\b\d{4,8} (?:is|ist|es|est|è|é|adalah) (?:your|ihr|dein|tu|su|votre|il tuo|o seu|seu|kode)\b").is_ok_and(|re| re.is_match(&combined_lower));
    if code_first || OTP_KEYWORDS.iter().any(|kw| combined_lower.contains(kw)) {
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
        "重設密碼",
        "重置密碼",
        "登入連結",
        "passwort zurücksetzen",
        "restablecer tu contraseña",
        "restablecer su contraseña",
        "réinitialiser votre mot de passe",
        "réinitialisation du mot de passe",
        "сброс пароля",
        "сбросить пароль",
        "redefinir sua senha",
        "reimposta la password",
        "reimpostare la password",
        "atur ulang kata sandi",
        "إعادة تعيين كلمة المرور",
        "पासवर्ड रीसेट",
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

    // Inline redaction for any sensitive query/fragment parameters (e.g. ?token=..., &access_token=..., #token=...)
    let sanitized = redact_inline_url_secrets(raw_body);

    SanitizedEmail {
        body: sanitized,
        redacted: false,
        reason: None,
    }
}

fn redact_inline_url_secrets(text: &str) -> String {
    Regex::new(r"(?i)((?:[?#&]|&amp;)(?:access_token|id_token|reset_token|verify_token|auth_token|login_token|session_token|token|otp|code|auth|secret|sig|signature)=)[^&\s<>#]+")
        .map(|re| re.replace_all(text, "${1}[REDACTED]").into_owned())
        .unwrap_or_else(|_| text.to_string())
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
    } else if lower == "qq" || lower.ends_with("@qq.com") || lower.ends_with("@foxmail.com") {
        Some("imap.qq.com")
    } else if lower == "163" || lower.ends_with("@163.com") {
        Some("imap.163.com")
    } else if lower == "126" || lower.ends_with("@126.com") {
        Some("imap.126.com")
    } else if lower.ends_with("@yeah.net") {
        Some("imap.yeah.net")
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

/// A refused command leaves the session usable; a lost connection does not.
enum Fault { Refused(String), Lost(String) }

impl From<Fault> for String {
    fn from(fault: Fault) -> Self { match fault { Fault::Refused(m) | Fault::Lost(m) => m } }
}

struct ImapSession {
    reader: BufReader<Box<dyn ImapStream>>,
    tag_counter: u32,
}

impl ImapSession {
    fn open(spec: &ImapConnectionSpec) -> Result<Self, String> {
        let stream = connect_imap_stream(spec)?;
        let mut session = Self { reader: BufReader::new(stream), tag_counter: 0 };
        let greeting = session.read_line().map_err(|e| format!("failed to read IMAP greeting: {}", String::from(e)))?;
        if !greeting.trim_start().starts_with("* OK") && !greeting.trim_start().starts_with("* PREAUTH") {
            return Err(format!("unexpected IMAP greeting: {}", greeting.trim()));
        }
        session.login(spec)?;
        Ok(session)
    }

    fn read_line(&mut self) -> Result<String, Fault> {
        let mut buf = Vec::new();
        match (&mut self.reader).take(64 * 1024).read_until(b'\n', &mut buf) {
            Ok(0) => Err(Fault::Lost("IMAP server closed connection unexpectedly".into())),
            Ok(_) => Ok(String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string()),
            Err(e) => Err(Fault::Lost(format!("IMAP read failed: {e}"))),
        }
    }

    fn send_command(&mut self, cmd: &str) -> Result<(Vec<String>, Option<Vec<u8>>), Fault> {
        let tag = self.send(cmd)?;
        self.answer(&tag)
    }

    fn send(&mut self, cmd: &str) -> Result<String, Fault> {
        self.tag_counter += 1;
        let tag = format!("A{:04}", self.tag_counter);
        let stream = self.reader.get_mut();
        stream.write_all(format!("{tag} {cmd}\r\n").as_bytes()).and_then(|()| stream.flush())
            .map_err(|e| Fault::Lost(format!("IMAP write failed: {e}")))?;
        Ok(tag)
    }

    /// The lines of the answer and the raw bytes of its last literal.
    fn answer(&mut self, tag: &str) -> Result<(Vec<String>, Option<Vec<u8>>), Fault> {
        let mut pending = std::collections::HashMap::new();
        pending.insert(tag.to_string(), 0usize);
        let (_, result) = self.answer_next(&mut pending)?;
        result
    }

    /// Receive untagged lines and literals until ANY tag in `pending` completes (RFC 3501 §5.5 allows out-of-order tagged completions).
    fn answer_next<T>(&mut self, pending: &mut std::collections::HashMap<String, T>) -> Result<(T, Result<(Vec<String>, Option<Vec<u8>>), Fault>), Fault> {
        const MAX_IMAP_LITERAL_DRAIN: usize = MAX_MESSAGE_BYTES + 65_536;
        let (mut lines, mut literal) = (Vec::new(), None);
        loop {
            let line = self.read_line()?;
            if let Some(first_word) = line.split_whitespace().next() {
                if let Some(value) = pending.remove(first_word) {
                    let status = line[first_word.len()..].trim_start();
                    let outcome = if status.starts_with("OK") {
                        Ok((lines, literal))
                    } else {
                        Err(Fault::Refused(format!("IMAP command rejected: {line}")))
                    };
                    return Ok((value, outcome));
                }
            }
            // A literal `{N}` is N raw bytes in whatever charset the mail uses.
            if let Some(len) = parse_imap_literal_len(&line) {
                if len > MAX_IMAP_LITERAL_DRAIN {
                    return Err(Fault::Lost(format!("IMAP literal exceeds maximum allowed size ({len} bytes)")));
                }
                let mut kept = Vec::new();
                let mut body = (&mut self.reader).take(len as u64);
                let read = (&mut body).take(MAX_MESSAGE_BYTES as u64).read_to_end(&mut kept)
                    .and_then(|n| Ok(n as u64 + std::io::copy(&mut body, &mut std::io::sink())?))
                    .map_err(|e| Fault::Lost(format!("IMAP read failed: {e}")))?;
                if read < len as u64 { return Err(Fault::Lost("IMAP server closed connection unexpectedly".into())); }
                literal = Some(kept);
            }
            lines.push(line);
        }
    }

    fn login(&mut self, spec: &ImapConnectionSpec) -> Result<(), String> {
        let host = spec.host.to_ascii_lowercase();
        let microsoft = host.ends_with(".office365.com") || host.ends_with(".outlook.com");
        let cmd = format!("LOGIN {} {}", escape_imap_quoted(&spec.username), escape_imap_quoted(&spec.password));
        self.send_command(&cmd).map_err(|fault| match fault {
            Fault::Refused(_) if microsoft => MICROSOFT_REFUSES_PASSWORDS.into(),
            Fault::Refused(_) => WRONG_PASSWORD.into(),
            Fault::Lost(reason) => reason,
        })?;
        // 163, 126 and yeah.net open no mailbox for a client that has not named itself (RFC 2971).
        let names_itself = match self.send_command("CAPABILITY") {
            Ok((lines, _)) => lines.iter().any(|l| l.split_whitespace().any(|word| word.eq_ignore_ascii_case("ID"))),
            Err(Fault::Refused(_)) => false,
            Err(lost) => return Err(lost.into()),
        };
        if names_itself {
            if let Err(Fault::Lost(reason)) = self.send_command(r#"ID ("name" "Nola")"#) { return Err(reason); }
        }
        Ok(())
    }

    fn examine(&mut self, mailbox: &str) -> Result<usize, String> {
        let (lines, _) = self.send_command(&format!("EXAMINE {}", escape_imap_quoted(mailbox)))?;
        Ok(lines.iter().filter_map(|line| {
            let mut words = line.split_whitespace();
            match (words.next(), words.next(), words.next()) {
                (Some("*"), Some(n), Some(word)) if word.eq_ignore_ascii_case("EXISTS") => n.parse().ok(),
                _ => None,
            }
        }).last().unwrap_or(0))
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

fn address_line(list: Option<&Address<'_>>) -> String {
    list.into_iter().flat_map(Address::iter).map(|a| match (a.name(), a.address()) {
        (Some(name), Some(mail)) => format!("{name} <{mail}>"),
        (name, mail) => name.or(mail).unwrap_or_default().to_string(),
    }).collect::<Vec<_>>().join(", ")
}

/// Decode one mail as its reader would see it, then keep sign-in secrets out of it.
fn read_message(seq: usize, mut raw: Vec<u8>) -> Option<ImapEmailMessage> {
    if raw.len() >= MAX_MESSAGE_BYTES {
        // Close the parts the size limit cut open. The parser leaves an open part undecoded.
        let head = String::from_utf8_lossy(&raw).into_owned();
        let boundary = Regex::new(r#"(?i)boundary\s*=\s*(?:"([^"\r\n]+)"|([^\s;"]+))"#).ok()?;
        let open: Vec<_> = boundary.captures_iter(&head).filter_map(|c| c.get(1).or_else(|| c.get(2)).map(|m| m.as_str())).collect();
        for name in open.into_iter().rev() { raw.extend(format!("\r\n--{name}--\r\n").into_bytes()); }
    }
    let mail = MessageParser::default().parse(&raw)?;
    let subject = mail.subject().unwrap_or_default().trim().to_string();
    let (from, to) = (address_line(mail.from()), address_line(mail.to()));
    // Use HTML5 `nola_tools::web::extract_html_text` instead of `mail_parser::html_to_text`:
    // it preserves `[label](href)` URLs for auth-link redaction, breaks on block/table tags (`</div>`/`</td>`),
    // and strips `<style type="text/css">` regardless of attributes.
    let plain = mail.text_bodies()
        .filter(|part| part.is_text() && !part.is_text_html())
        .filter_map(|part| part.text_contents())
        .collect::<Vec<_>>()
        .join("\n\n");
    let shown = (0..mail.html_body_count())
        .filter_map(|i| mail.body_html(i))
        .map(|html| nola_tools::web::extract_html_text(&html))
        .collect::<Vec<_>>()
        .join("\n");
    let primary_text = if plain.trim().is_empty() { &shown } else { &plain };
    let mut safe = sanitize_email_for_ai(&subject, &from, primary_text);
    if !safe.redacted && !shown.is_empty() && !plain.trim().is_empty() {
        let whole = sanitize_email_for_ai("", "", &shown);
        if whole.redacted { safe = whole; }
    }
    let body = safe.body.replace(['\u{200b}', '\u{34f}', '\u{ad}', '\u{feff}'], "").lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    Some(ImapEmailMessage {
        seq,
        subject: if safe.redacted { "[Redacted security email]".into() } else { redact_inline_url_secrets(&subject) },
        from,
        to,
        date: mail.header_raw("Date").unwrap_or_default().trim().to_string(),
        message_id: mail.message_id().unwrap_or_default().to_string(),
        body: body.chars().take(MAX_BODY_CHARS).collect(),
        security_redacted: safe.redacted,
        redaction_reason: safe.reason,
    })
}

/// Real bounded read-only IMAP probe (`LOGIN` + `EXAMINE` + `LOGOUT`).
pub fn probe_imap_mailbox(spec: &ImapConnectionSpec) -> Result<ImapProbeResult, String> {
    let mut session = ImapSession::open(spec)?;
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
    let total = session.examine(&spec.mailbox)?;

    // A lost connection is an error: a shorter list would replace the good index with half of it.
    let (mut messages, mut refused) = (Vec::new(), None);
    // Asked for together, so that the wait for the server counts once and not per mail.
    let mut pending = std::collections::HashMap::new();
    for seq in (1..=total).rev().take(spec.max_messages) {
        let tag = session.send(&format!("FETCH {seq} (BODY.PEEK[]<0.{MAX_MESSAGE_BYTES}>)"))?;
        pending.insert(tag, seq);
    }
    while !pending.is_empty() {
        let (seq, outcome) = session.answer_next(&mut pending)?;
        match outcome {
            Ok((_, raw)) => messages.extend(raw.and_then(|raw| read_message(seq, raw))),
            Err(Fault::Refused(reason)) => refused = Some(reason),
            Err(lost) => return Err(lost.into()),
        }
    }
    messages.sort_by(|a, b| b.seq.cmp(&a.seq));
    if let Some(reason) = refused.filter(|_| messages.is_empty()) { return Err(reason); }
    let redacted_security_emails = messages.iter().filter(|m| m.security_redacted).count();

    session.logout();
    Ok(ImapFetchResult {
        mailbox: spec.mailbox.clone(),
        total_messages: total,
        messages,
        redacted_security_emails,
    })
}

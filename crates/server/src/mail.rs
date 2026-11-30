//! Outgoing email (SMTP via lettre) and TLS/HTTP client helpers.
//!
//! All TLS uses rustls with the pure-Rust `rustls-rustcrypto` crypto provider (no ring /
//! aws-lc) and the Mozilla root store from `webpki-roots`.

use std::sync::Arc;
use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Attachment as MimeAttachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

/// Transport security of the SMTP connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpSecurity {
    /// Plain connection upgraded with STARTTLS (required).
    StartTls,
    /// Implicit TLS (SMTPS, usually port 465).
    Tls,
    /// No encryption at all.
    None,
}

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
    /// Empty = no authentication.
    pub username: String,
    pub password: String,
    /// Sender, e.g. `MecoFax <fax@example.com>`.
    pub from: String,
}

#[derive(Debug, Clone)]
pub struct Attachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct OutgoingMail {
    pub to: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// Inline PNG referenced from the HTML as `cid:<content id>`.
    pub inline_png: Option<(String, Vec<u8>)>,
    pub attachments: Vec<Attachment>,
}

const TIMEOUT: Duration = Duration::from_secs(30);

/// Install rustls-rustcrypto as the process-wide default rustls `CryptoProvider`.
/// Idempotent: does nothing if a provider is already installed.
pub fn init_tls() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Another thread may win the race; that is fine.
        let _ = rustls_rustcrypto::provider().install_default();
    }
}

fn root_store() -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

/// rustls client configuration using the rustls-rustcrypto provider and webpki roots.
pub fn tls_client_config() -> rustls::ClientConfig {
    rustls::ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()
        .expect("rustls-rustcrypto supports the default protocol versions")
        .with_root_certificates(root_store())
        .with_no_client_auth()
}

/// HTTP client (for webhooks) on rustls + rustcrypto, 30 s timeout.
pub fn http_client() -> reqwest::Client {
    init_tls();
    let mut tls = tls_client_config();
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .timeout(TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("MecoFax/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("HTTP client configuration is valid")
}

fn parse_mailbox(s: &str, what: &str) -> Result<Mailbox, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(format!("{what} address is empty"));
    }
    s.parse::<Mailbox>()
        .map_err(|e| format!("invalid {what} address \"{s}\": {e}"))
}

enum Part {
    Single(SinglePart),
    Multi(MultiPart),
}

fn build_message(cfg: &SmtpConfig, mail: OutgoingMail) -> Result<Message, String> {
    let from = parse_mailbox(&cfg.from, "sender")?;
    if mail.to.is_empty() {
        return Err("no recipient address".into());
    }
    let mut builder = Message::builder().from(from).subject(mail.subject);
    for to in &mail.to {
        builder = builder.to(parse_mailbox(to, "recipient")?);
    }

    // Body: text or text+html alternative.
    let mut body = match mail.html {
        Some(html) => Part::Multi(MultiPart::alternative_plain_html(mail.text, html)),
        None => Part::Single(SinglePart::plain(mail.text)),
    };
    // Inline image: wrap body in multipart/related.
    if let Some((cid, png)) = mail.inline_png {
        let image =
            MimeAttachment::new_inline(cid).body(png, ContentType::parse("image/png").unwrap());
        let related = match body {
            Part::Single(s) => MultiPart::related().singlepart(s),
            Part::Multi(m) => MultiPart::related().multipart(m),
        };
        body = Part::Multi(related.singlepart(image));
    }
    // Attachments: wrap in multipart/mixed.
    if !mail.attachments.is_empty() {
        let mut mixed = match body {
            Part::Single(s) => MultiPart::mixed().singlepart(s),
            Part::Multi(m) => MultiPart::mixed().multipart(m),
        };
        for a in mail.attachments {
            let ct = ContentType::parse(&a.content_type)
                .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
            mixed = mixed.singlepart(MimeAttachment::new(a.filename).body(a.data, ct));
        }
        body = Part::Multi(mixed);
    }
    match body {
        Part::Single(s) => builder.singlepart(s),
        Part::Multi(m) => builder.multipart(m),
    }
    .map_err(|e| format!("could not build email: {e}"))
}

fn transport(cfg: &SmtpConfig) -> Result<AsyncSmtpTransport<Tokio1Executor>, String> {
    let host = cfg.host.trim();
    if host.is_empty() {
        return Err("SMTP server is not configured".into());
    }
    let tls = match cfg.security {
        SmtpSecurity::None => Tls::None,
        SmtpSecurity::StartTls | SmtpSecurity::Tls => {
            init_tls();
            let params = TlsParameters::new(host.to_string())
                .map_err(|e| format!("TLS setup failed: {e}"))?;
            if cfg.security == SmtpSecurity::Tls {
                Tls::Wrapper(params)
            } else {
                Tls::Required(params)
            }
        }
    };
    let mut b = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
        .port(cfg.port)
        .tls(tls)
        .timeout(Some(TIMEOUT));
    if !cfg.username.is_empty() {
        b = b.credentials(Credentials::new(cfg.username.clone(), cfg.password.clone()));
    }
    Ok(b.build())
}

fn describe_smtp_error(e: &lettre::transport::smtp::Error) -> String {
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        let t = s.to_string();
        if !msg.contains(&t) {
            msg.push_str(": ");
            msg.push_str(&t);
        }
        src = s.source();
    }
    if e.is_permanent() {
        format!("rejected by the mail server: {msg}")
    } else if e.is_transient() {
        format!("temporary mail server error: {msg}")
    } else if e.is_timeout() {
        format!("timeout talking to the mail server: {msg}")
    } else {
        msg
    }
}

/// Send one email.
pub async fn send_mail(cfg: &SmtpConfig, mail: OutgoingMail) -> Result<(), String> {
    let message = build_message(cfg, mail)?;
    let transport = transport(cfg)?;
    match tokio::time::timeout(TIMEOUT + Duration::from_secs(5), transport.send(message)).await {
        Err(_) => Err("timeout talking to the mail server".into()),
        Ok(Err(e)) => Err(describe_smtp_error(&e)),
        Ok(Ok(_)) => Ok(()),
    }
}

/// A tiny plaintext SMTP server for tests.
#[doc(hidden)]
pub mod fake_smtp {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::mpsc;

    #[derive(Debug, Clone)]
    pub struct ReceivedMail {
        pub from: String,
        pub to: Vec<String>,
        pub data: String,
    }

    /// Start the server on 127.0.0.1 with an ephemeral port.
    pub async fn start() -> (u16, mpsc::UnboundedReceiver<ReceivedMail>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake smtp");
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = handle(stream, tx).await;
                });
            }
        });
        (port, rx)
    }

    fn addr(arg: &str) -> String {
        let arg = arg.split_once(':').map(|(_, a)| a).unwrap_or(arg).trim();
        let arg = arg.split_whitespace().next().unwrap_or("");
        arg.trim_start_matches('<')
            .trim_end_matches('>')
            .to_string()
    }

    async fn handle(
        stream: TcpStream,
        tx: mpsc::UnboundedSender<ReceivedMail>,
    ) -> std::io::Result<()> {
        let (r, mut w) = stream.into_split();
        let mut r = BufReader::new(r);
        w.write_all(b"220 fake.smtp ESMTP ready\r\n").await?;
        let mut from = String::new();
        let mut to = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            if r.read_line(&mut line).await? == 0 {
                return Ok(());
            }
            let cmd = line.trim_end().to_string();
            let upper = cmd.to_ascii_uppercase();
            if upper.starts_with("EHLO") {
                w.write_all(
                    b"250-fake.smtp\r\n250-8BITMIME\r\n250-AUTH PLAIN LOGIN\r\n250 SMTPUTF8\r\n",
                )
                .await?;
            } else if upper.starts_with("HELO") {
                w.write_all(b"250 fake.smtp\r\n").await?;
            } else if upper.starts_with("AUTH PLAIN") {
                if upper.split_whitespace().count() < 3 {
                    w.write_all(b"334 \r\n").await?;
                    line.clear();
                    r.read_line(&mut line).await?;
                }
                w.write_all(b"235 2.7.0 Authentication successful\r\n")
                    .await?;
            } else if upper.starts_with("AUTH LOGIN") {
                if upper.split_whitespace().count() < 3 {
                    w.write_all(b"334 VXNlcm5hbWU6\r\n").await?;
                    line.clear();
                    r.read_line(&mut line).await?;
                }
                w.write_all(b"334 UGFzc3dvcmQ6\r\n").await?;
                line.clear();
                r.read_line(&mut line).await?;
                w.write_all(b"235 2.7.0 Authentication successful\r\n")
                    .await?;
            } else if upper.starts_with("MAIL FROM") {
                from = addr(&cmd);
                to.clear();
                w.write_all(b"250 2.1.0 Ok\r\n").await?;
            } else if upper.starts_with("RCPT TO") {
                to.push(addr(&cmd));
                w.write_all(b"250 2.1.5 Ok\r\n").await?;
            } else if upper == "DATA" {
                w.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                    .await?;
                let mut data = String::new();
                loop {
                    line.clear();
                    if r.read_line(&mut line).await? == 0 {
                        return Ok(());
                    }
                    let l = line.trim_end_matches(['\r', '\n']);
                    if l == "." {
                        break;
                    }
                    let l = l.strip_prefix('.').unwrap_or(l);
                    data.push_str(l);
                    data.push_str("\r\n");
                }
                let _ = tx.send(ReceivedMail {
                    from: std::mem::take(&mut from),
                    to: std::mem::take(&mut to),
                    data,
                });
                w.write_all(b"250 2.0.0 Ok: queued\r\n").await?;
            } else if upper == "RSET" {
                from.clear();
                to.clear();
                w.write_all(b"250 2.0.0 Ok\r\n").await?;
            } else if upper == "NOOP" {
                w.write_all(b"250 2.0.0 Ok\r\n").await?;
            } else if upper == "QUIT" {
                w.write_all(b"221 2.0.0 Bye\r\n").await?;
                return Ok(());
            } else {
                w.write_all(b"502 5.5.2 Command not recognized\r\n").await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(port: u16, user: &str) -> SmtpConfig {
        SmtpConfig {
            host: "127.0.0.1".into(),
            port,
            security: SmtpSecurity::None,
            username: user.into(),
            password: "secret".into(),
            from: "MecoFax <fax@example.com>".into(),
        }
    }

    #[tokio::test]
    async fn sends_multipart_mail_to_fake_server() {
        let (port, mut rx) = fake_smtp::start().await;
        let mail = OutgoingMail {
            to: vec!["office@example.org".into()],
            subject: "Fax von Müller (2 Seiten)".into(),
            text: "Neues Fax".into(),
            html: Some("<p>Neues Fax</p><img src=\"cid:preview\">".into()),
            inline_png: Some(("preview".into(), vec![0x89, b'P', b'N', b'G'])),
            attachments: vec![Attachment {
                filename: "fax-2026-11-30.pdf".into(),
                content_type: "application/pdf".into(),
                data: b"%PDF-1.7 test".to_vec(),
            }],
        };
        send_mail(&cfg(port, "user"), mail).await.unwrap();
        let got = rx.recv().await.unwrap();
        assert_eq!(got.from, "fax@example.com");
        assert_eq!(got.to, vec!["office@example.org".to_string()]);
        assert!(got.data.contains("multipart/mixed"));
        assert!(got.data.contains("multipart/related"));
        assert!(got.data.contains("multipart/alternative"));
        assert!(got.data.contains("fax-2026-11-30.pdf"));
        // Subject is RFC 2047 encoded because of the umlaut.
        assert!(got.data.contains("Subject:"));
    }

    #[tokio::test]
    async fn plain_mail_without_auth() {
        let (port, mut rx) = fake_smtp::start().await;
        let mail = OutgoingMail {
            to: vec!["a@example.org".into(), "b@example.org".into()],
            subject: "Test".into(),
            text: "Hello\n.\nline starting with dot".into(),
            ..Default::default()
        };
        send_mail(&cfg(port, ""), mail).await.unwrap();
        let got = rx.recv().await.unwrap();
        assert_eq!(got.to.len(), 2);
        assert!(got.data.contains("Subject: Test"));
        assert!(!got.data.contains("multipart/mixed"));
    }

    #[tokio::test]
    async fn invalid_addresses_are_reported() {
        let mut c = cfg(1, "");
        c.from = "not an address".into();
        let err = send_mail(
            &c,
            OutgoingMail {
                to: vec!["a@b.de".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(err.contains("sender"), "{err}");
        let err = send_mail(
            &cfg(1, ""),
            OutgoingMail {
                to: vec!["nope".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(err.contains("recipient"), "{err}");
        let err = send_mail(&cfg(1, ""), OutgoingMail::default())
            .await
            .unwrap_err();
        assert!(err.contains("recipient"), "{err}");
    }

    #[tokio::test]
    async fn connection_errors_are_strings() {
        // Port 1 on localhost: connection refused.
        let err = send_mail(
            &cfg(1, ""),
            OutgoingMail {
                to: vec!["a@b.de".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(!err.is_empty());
    }

    #[tokio::test]
    async fn tls_and_http_clients_build() {
        init_tls();
        init_tls();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
        let c = tls_client_config();
        assert!(c.alpn_protocols.is_empty());
        let _client = http_client();
        // STARTTLS transport builds with the installed provider.
        let mut cfg = cfg(587, "u");
        cfg.host = "smtp.example.com".into();
        cfg.security = SmtpSecurity::StartTls;
        assert!(transport(&cfg).is_ok());
        cfg.security = SmtpSecurity::Tls;
        assert!(transport(&cfg).is_ok());
    }
}

//! Email over SMTP with `lettre` and rustls.
//!
//! The server comes from `LOOKOUT_SMTP_URL`: `smtps://` (implicit TLS) or
//! `smtp://...?tls=required` (STARTTLS that must succeed). Certificates are
//! always verified. Plain `smtp://` without credentials is accepted for a
//! local relay. Every message has a plain-text and an HTML part; page-derived
//! text is HTML-escaped in the HTML part and nothing in either part is a link
//! except the Lookout one.

use lettre::message::{Mailbox, MultiPart};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use super::{ChangeEvent, Delivered, Notifier, NotifyError, slack::truncate};
use crate::config::SmtpConfig;

/// Most recipients per channel.
pub const MAX_RECIPIENTS: usize = 20;
const SUBJECT_MAX: usize = 150;

/// A connection-pooling SMTP client, built once from configuration.
#[derive(Clone)]
pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    tls: bool,
}

impl std::fmt::Debug for Mailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mailer").finish_non_exhaustive()
    }
}

impl Mailer {
    /// `config` was validated when it was loaded (TLS mode, sender).
    pub fn new(config: &SmtpConfig, timeout: std::time::Duration) -> Result<Self, String> {
        let url = config.url.expose();
        let plain = url.starts_with("smtp://") && !url.contains("tls=required");
        let builder = if plain {
            // Validated: no credentials, so nothing secret goes in the clear.
            let parsed = url::Url::parse(url).map_err(|_| "invalid LOOKOUT_SMTP_URL")?;
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(
                parsed.host_str().unwrap_or_default(),
            )
            .port(parsed.port().unwrap_or(25))
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::from_url(url)
                // lettre's message can echo the URL; keep it out of logs.
                .map_err(|_| "LOOKOUT_SMTP_URL could not be used".to_owned())?
        };
        let from = config
            .from
            .parse()
            .map_err(|_| "invalid LOOKOUT_SMTP_FROM")?;
        Ok(Self {
            transport: builder.timeout(Some(timeout)).build(),
            from,
            tls: !plain,
        })
    }

    /// True when the SMTP transport encrypts connections with TLS (`smtps://`
    /// or `smtp://...?tls=required`).
    pub fn uses_tls(&self) -> bool {
        self.tls
    }

    /// Send a single-use password reset link.
    pub async fn send_password_reset(
        &self,
        to: &str,
        reset_url: &str,
        expires_minutes: u64,
    ) -> Result<(), String> {
        let recipient: Mailbox = to
            .trim()
            .parse()
            .map_err(|_| "invalid recipient address".to_owned())?;
        let message = build_password_reset(&self.from, &recipient, reset_url, expires_minutes)?;
        self.transport
            .send(message)
            .await
            .map(|_| ())
            .map_err(|e| classify(&e).message)
    }
}

/// Build a multipart plain + HTML password reset email.
pub fn build_password_reset(
    from: &Mailbox,
    to: &Mailbox,
    reset_url: &str,
    expires_minutes: u64,
) -> Result<Message, String> {
    let url_line = one_line(reset_url);
    let plain = format!(
        "Someone requested a password reset for your Lookout account.\n\n\
         Reset your password:\n{url_line}\n\n\
         This link can be used once and expires in {expires_minutes} minutes.\n\
         If you did not request this, you can safely ignore this email.\n"
    );
    let html = format!(
        "<!doctype html><html><body>\
         <p>Someone requested a password reset for your Lookout account.</p>\
         <p><a href=\"{}\">Reset your password</a></p>\
         <p>This link can be used once and expires in {expires_minutes} minutes.</p>\
         <p>If you did not request this, you can safely ignore this email.</p>\
         </body></html>",
        escape_html(&url_line)
    );
    Message::builder()
        .from(from.clone())
        .to(to.clone())
        .subject("[Lookout] Reset your password")
        .multipart(MultiPart::alternative_plain_html(plain, html))
        .map_err(|e| e.to_string())
}

pub struct EmailNotifier<'a> {
    pub mailer: &'a Mailer,
    pub to: Vec<Mailbox>,
}

impl Notifier for EmailNotifier<'_> {
    fn name(&self) -> &'static str {
        "email"
    }

    async fn notify(&self, event: &ChangeEvent) -> Result<Delivered, NotifyError> {
        let message = build(&self.mailer.from, &self.to, event)
            .map_err(|e| NotifyError::permanent(format!("could not build the email: {e}")))?;
        match self.mailer.transport.send(message).await {
            Ok(response) => Ok(Delivered {
                status: response.code().to_string().parse().unwrap_or(250),
            }),
            Err(e) => Err(classify(&e)),
        }
    }
}

/// Short, safe text for an SMTP failure: the reply code or the kind of
/// failure, never the server's full reply (which may quote addresses).
fn classify(err: &lettre::transport::smtp::Error) -> NotifyError {
    let status = err.status().and_then(|c| c.to_string().parse::<u16>().ok());
    let (message, retryable) = if let Some(code) = status {
        (format!("SMTP {code}"), !err.is_permanent())
    } else if err.is_timeout() {
        ("SMTP timed out".to_owned(), true)
    } else if err.is_tls() {
        (
            "SMTP TLS handshake or certificate check failed".to_owned(),
            true,
        )
    } else {
        ("SMTP connection failed".to_owned(), true)
    };
    NotifyError {
        message,
        status,
        retryable,
    }
}

/// Parse and check a list of recipient addresses.
pub fn parse_recipients(list: &[String]) -> Result<Vec<Mailbox>, String> {
    if list.is_empty() || list.len() > MAX_RECIPIENTS {
        return Err(format!("must list 1 to {MAX_RECIPIENTS} addresses"));
    }
    list.iter()
        .map(|a| {
            a.trim()
                .parse::<Mailbox>()
                .map_err(|_| format!("\"{}\" is not an email address", truncate(a, 100)))
        })
        .collect()
}

/// The message: subject, plain text and HTML.
pub fn build(from: &Mailbox, to: &[Mailbox], event: &ChangeEvent) -> Result<Message, String> {
    let test = if event.test { "[test] " } else { "" };
    let subject = truncate(
        &format!(
            "{test}[Lookout] {} change: {}",
            event.severity.as_str(),
            one_line(&event.name)
        ),
        SUBJECT_MAX,
    );
    let mut builder = Message::builder().from(from.clone()).subject(subject);
    for mailbox in to {
        builder = builder.to(mailbox.clone());
    }
    builder
        .multipart(MultiPart::alternative_plain_html(plain(event), html(event)))
        .map_err(|e| e.to_string())
}

fn plain(event: &ChangeEvent) -> String {
    let mut out = format!(
        "Lookout recorded a {} change.\n\nWatch: {}\nURL: {}\nDetected: {}\n",
        event.severity.as_str(),
        one_line(&event.name),
        one_line(&event.url),
        event.detected_at.to_rfc3339(),
    );
    if !event.digest.is_empty() {
        out.push_str(&format!(
            "Also: {} earlier change(s) were held back by throttling.\n",
            event.digest.len()
        ));
    }
    if !event.signals.is_empty() {
        out.push_str("\nSignals:\n");
        for s in &event.signals {
            out.push_str(&format!(
                "- [{}] {}\n",
                s.severity.as_str(),
                one_line(&s.message)
            ));
        }
    }
    if !event.diff_excerpt.is_empty() {
        out.push_str(&format!("\nDiff excerpt:\n{}\n", event.diff_excerpt));
    }
    out.push_str(&format!("\nOpen in Lookout: {}\n", event.change_url));
    out
}

fn html(event: &ChangeEvent) -> String {
    let e = escape_html;
    let mut out = format!(
        "<!doctype html><html><body>\
         <p>Lookout recorded a <strong>{}</strong> change.</p>\
         <table><tr><th align=\"left\">Watch</th><td>{}</td></tr>\
         <tr><th align=\"left\">URL</th><td><code>{}</code></td></tr>\
         <tr><th align=\"left\">Detected</th><td>{}</td></tr></table>",
        e(event.severity.as_str()),
        e(&event.name),
        e(&event.url),
        e(&event.detected_at.to_rfc3339()),
    );
    if !event.digest.is_empty() {
        out.push_str(&format!(
            "<p>Also: {} earlier change(s) were held back by throttling.</p>",
            event.digest.len()
        ));
    }
    if !event.signals.is_empty() {
        out.push_str("<ul>");
        for s in &event.signals {
            out.push_str(&format!(
                "<li>[{}] {}</li>",
                e(s.severity.as_str()),
                e(&s.message)
            ));
        }
        out.push_str("</ul>");
    }
    if !event.diff_excerpt.is_empty() {
        out.push_str(&format!("<pre>{}</pre>", e(&event.diff_excerpt)));
    }
    out.push_str(&format!(
        "<p><a href=\"{}\">Open in Lookout</a></p></body></html>",
        e(&event.change_url)
    ));
    out
}

/// Escape text for HTML element content and quoted attributes.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Collapse line breaks so untrusted text cannot fake extra lines.
fn one_line(text: &str) -> String {
    text.split(['\r', '\n']).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signals::Severity;

    fn event() -> ChangeEvent {
        let mut e = ChangeEvent::test(&url::Url::parse("https://lookout.example/").unwrap());
        e.test = false;
        e.severity = Severity::Critical;
        e.name = "Home <img src=x onerror=alert(1)>\r\nBcc: victim@example.com".into();
        e.diff_excerpt = "+<script>steal()</script>\n".into();
        e
    }

    /// AI output is advisory and never part of an alert (docs/ai.md).
    #[test]
    fn ai_text_is_never_sent() {
        let mut e = event();
        e.ai_summary = Some("AI says benign".into());
        e.ai_verdict = Some("benign_churn".into());
        let from: Mailbox = "Lookout <lookout@example.com>".parse().unwrap();
        let to = parse_recipients(&["ops@example.com".into()]).unwrap();
        let raw = String::from_utf8(build(&from, &to, &e).unwrap().formatted()).unwrap();
        assert!(!raw.contains("AI says") && !raw.contains("benign_churn"));
    }

    #[test]
    fn parts_are_escaped_and_headers_cannot_be_injected() {
        let from: Mailbox = "Lookout <lookout@example.com>".parse().unwrap();
        let to = parse_recipients(&["ops@example.com".into()]).unwrap();
        let raw = String::from_utf8(build(&from, &to, &event()).unwrap().formatted()).unwrap();
        assert!(raw.contains("multipart/alternative"));
        assert!(raw.contains("text/plain") && raw.contains("text/html"));
        // The CR/LF in the name never starts a new header line.
        let headers = &raw[..raw.find("\r\n\r\n").unwrap()];
        assert!(!headers.lines().any(|l| l.starts_with("Bcc")), "{headers}");
        let html = html(&event());
        assert!(
            !html.contains("<script>") && !html.contains("<img"),
            "{html}"
        );
        assert!(html.contains("&lt;script&gt;"));
        assert!(plain(&event()).contains("Watch: Home <img src=x onerror=alert(1)>  Bcc:"));
    }

    #[test]
    fn recipients_are_validated() {
        assert!(parse_recipients(&[]).is_err());
        assert!(parse_recipients(&["not an address".into()]).is_err());
        let many: Vec<String> = (0..21).map(|i| format!("a{i}@example.com")).collect();
        assert!(parse_recipients(&many).is_err());
        assert_eq!(
            parse_recipients(&["A <a@example.com>".into(), "b@example.com".into()])
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn html_escaping() {
        assert_eq!(
            escape_html("<a href=\"x\">'&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;"
        );
    }

    #[test]
    fn password_reset_email_escapes_link_and_has_both_parts() {
        let from: Mailbox = "Lookout <lookout@example.com>".parse().unwrap();
        let to: Mailbox = "user@example.com".parse().unwrap();
        let msg = build_password_reset(
            &from,
            &to,
            "https://lookout.example/reset-password?token=abc&x=\"1\"",
            60,
        )
        .unwrap();
        let raw = String::from_utf8(msg.formatted()).unwrap();
        assert!(raw.contains("multipart/alternative"));
        assert!(raw.contains("text/plain") && raw.contains("text/html"));
        assert!(raw.contains("Reset your password"));
        assert!(raw.contains("60 minutes"));
        assert!(!raw.contains("x=\"1\">"));
    }
}

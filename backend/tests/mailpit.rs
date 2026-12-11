//! The email notifier against a real SMTP server (Mailpit), checked through
//! Mailpit's API. CI runs Mailpit as a service and sets `MAILPIT_SMTP` and
//! `MAILPIT_API`; locally the test is skipped unless they are set.

mod support;

use std::time::Duration;

use lookout::alert::email::{EmailNotifier, Mailer, parse_recipients};
use lookout::alert::{ChangeEvent, Notifier};
use lookout::config::{Secret, SmtpConfig};
use lookout::signals::Severity;
use serde_json::Value;

#[tokio::test]
async fn email_arrives_in_mailpit_with_both_parts() {
    let (Ok(smtp), Ok(api)) = (std::env::var("MAILPIT_SMTP"), std::env::var("MAILPIT_API")) else {
        eprintln!("skipping: set MAILPIT_SMTP and MAILPIT_API to run against Mailpit");
        return;
    };
    let mailer = Mailer::new(
        &SmtpConfig {
            url: Secret::new(smtp),
            from: "Lookout <lookout@example.com>".into(),
        },
        Duration::from_secs(5),
    )
    .unwrap();
    let subject_tag = uuid::Uuid::new_v4().simple().to_string();
    let mut event = ChangeEvent::test(&url::Url::parse("https://lookout.example/").unwrap());
    event.test = false;
    event.severity = Severity::High;
    event.name = format!("Mailpit {subject_tag} <b>");
    event.diff_excerpt = "+<script>x()</script>\n".into();
    let notifier = EmailNotifier {
        mailer: &mailer,
        to: parse_recipients(&["ops@example.com".into()]).unwrap(),
    };
    notifier
        .notify(&event)
        .await
        .expect("Mailpit accepts the message");

    // Mailpit is plain HTTP on loopback; use a bare client for its API.
    let client = reqwest::Client::new();
    let get = |path: String| {
        let request = client.get(format!("{api}{path}"));
        async move {
            let bytes = request.send().await.unwrap().bytes().await.unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let search = get(format!("/api/v1/search?query=subject:{subject_tag}")).await;
    let id = search["messages"][0]["ID"]
        .as_str()
        .expect("message stored");
    let message = get(format!("/api/v1/message/{id}")).await;
    assert!(
        message["Text"]
            .as_str()
            .unwrap()
            .contains("+<script>x()</script>")
    );
    let html = message["HTML"].as_str().unwrap();
    assert!(
        html.contains("&lt;script&gt;") && !html.contains("<script>"),
        "{html}"
    );
    assert_eq!(message["To"][0]["Address"], "ops@example.com");
}

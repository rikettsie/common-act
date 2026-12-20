//! Every mailer honours the same contract, and the SMTP mailer really
//! delivers to Mailpit (the development mail catcher, also run in CI).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use common_act::config::Config;
use common_act::mail::fake::FakeMailer;
use common_act::mail::smtp::SmtpMailer;
use common_act::mail::{Mailer, OutgoingEmail};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn mailpit_smtp_url() -> String {
    std::env::var("MAILPIT_SMTP_URL").unwrap_or_else(|_| "smtp://localhost:1025".to_owned())
}

fn mailpit_api_host() -> String {
    std::env::var("MAILPIT_API_HOST").unwrap_or_else(|_| "localhost:8025".to_owned())
}

fn email(subject: &str) -> OutgoingEmail {
    OutgoingEmail {
        to: "Alice Démo <alice@example.org>".parse().unwrap(),
        from_name: "Conseil syndical – Résidence Démo".to_owned(),
        reply_to: vec!["cs@example.org".parse().unwrap()],
        subject: subject.to_owned(),
        text: "Bonjour, ceci est la version texte.".to_owned(),
        html: "<p>Bonjour, ceci est la version <strong>HTML</strong>.</p>".to_owned(),
    }
}

/// What every [`Mailer`] must do.
async fn mailer_contract<M: Mailer>(mailer: &M) {
    assert_eq!(mailer.send(&email("Contrat 1")).await, Ok(()));
    assert_eq!(
        mailer.send(&email("Contrat 2")).await,
        Ok(()),
        "a mailer can send twice"
    );
}

fn smtp_mailer() -> SmtpMailer {
    let url = mailpit_smtp_url();
    let config = Config::from_lookup(|name| match name {
        "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
        "SMTP_URL" => Some(url.clone()),
        "MAIL_FROM_ADDRESS" => Some("notifications@commonact.test".to_owned()),
        _ => None,
    })
    .unwrap();
    SmtpMailer::new(&config.smtp_url, config.mail_from_address).unwrap()
}

/// Minimal HTTP GET against Mailpit's API, returning the JSON body.
async fn mailpit_get(path: &str) -> Value {
    let host = mailpit_api_host();
    let mut stream = TcpStream::connect(&host)
        .await
        .expect("Mailpit API reachable");
    let request =
        format!("GET {path} HTTP/1.0\r\nHost: {host}\r\nAccept: application/json\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (_, body) = response
        .split_once("\r\n\r\n")
        .expect("HTTP response with a body");
    serde_json::from_str(body).unwrap()
}

#[tokio::test]
async fn fake_mailer_honours_the_contract_and_records_emails() {
    let mailer = FakeMailer::default();
    mailer_contract(&mailer).await;
    let subjects: Vec<String> = mailer
        .sent()
        .into_iter()
        .map(|email| email.subject)
        .collect();
    assert_eq!(subjects, vec!["Contrat 1", "Contrat 2"]);
}

#[tokio::test]
async fn smtp_mailer_honours_the_contract() {
    mailer_contract(&smtp_mailer()).await;
}

#[tokio::test]
async fn smtp_mailer_delivers_both_bodies_with_sender_and_reply_to() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let subject = format!("Livraison {}-{nanos}", std::process::id());
    smtp_mailer().send(&email(&subject)).await.unwrap();

    let list = mailpit_get("/api/v1/messages?limit=50").await;
    let summary = list["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["Subject"] == subject.as_str())
        .expect("the email reached Mailpit")
        .clone();
    let message = mailpit_get(&format!(
        "/api/v1/message/{}",
        summary["ID"].as_str().unwrap()
    ))
    .await;

    assert_eq!(message["To"][0]["Address"], "alice@example.org");
    assert_eq!(message["From"]["Address"], "notifications@commonact.test");
    assert_eq!(message["From"]["Name"], "Conseil syndical – Résidence Démo");
    assert_eq!(message["ReplyTo"][0]["Address"], "cs@example.org");
    assert!(message["Text"].as_str().unwrap().contains("version texte"));
    assert!(
        message["HTML"]
            .as_str()
            .unwrap()
            .contains("<strong>HTML</strong>")
    );
}

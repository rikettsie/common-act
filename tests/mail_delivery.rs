//! Every mailer honours the same contract, and the SMTP mailer really
//! delivers to Mailpit (the development mail catcher, also run in CI).
//!
//! Each run marks its emails with a unique tag and deletes them from
//! Mailpit afterwards, so the development inbox only shows what the
//! application itself sends.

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
        from_name: "Test d'envoi SMTP".to_owned(),
        reply_to: vec!["cs@example.org".parse().unwrap()],
        cc: Vec::new(),
        subject: subject.to_owned(),
        text: "Bonjour, ceci est la version texte.".to_owned(),
        html: "<p>Bonjour, ceci est la version <strong>HTML</strong>.</p>".to_owned(),
    }
}

/// A tag unique to this test run, put in the subject of its emails.
fn run_tag() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("test-{}-{nanos}", std::process::id())
}

/// What every [`Mailer`] must do.
async fn mailer_contract<M: Mailer>(mailer: &M, tag: &str) {
    assert_eq!(
        mailer.send(&email(&format!("Contrat 1 {tag}"))).await,
        Ok(())
    );
    assert_eq!(
        mailer.send(&email(&format!("Contrat 2 {tag}"))).await,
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

/// Minimal HTTP request to Mailpit's API, returning the response body.
async fn mailpit_request(method: &str, path: &str, body: &str) -> String {
    let host = mailpit_api_host();
    let mut stream = TcpStream::connect(&host)
        .await
        .expect("Mailpit API reachable");
    let request = format!(
        "{method} {path} HTTP/1.0\r\nHost: {host}\r\nAccept: application/json\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (_, body) = response
        .split_once("\r\n\r\n")
        .expect("HTTP response with a body");
    body.to_owned()
}

/// GET against Mailpit's API, returning the JSON body.
async fn mailpit_get(path: &str) -> Value {
    serde_json::from_str(&mailpit_request("GET", path, "").await).unwrap()
}

/// Deletes from Mailpit the messages whose subject carries `tag`. Mailpit
/// deletes everything when given no identifier: never send an empty list.
async fn delete_from_mailpit(tag: &str) {
    let found = mailpit_get(&format!("/api/v1/search?query={tag}&limit=50")).await;
    let ids: Vec<&str> = found["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["Subject"].as_str().unwrap_or("").contains(tag))
        .filter_map(|message| message["ID"].as_str())
        .collect();
    if ids.is_empty() {
        return;
    }
    let body = serde_json::json!({ "IDs": ids }).to_string();
    mailpit_request("DELETE", "/api/v1/messages", &body).await;
}

#[tokio::test]
async fn fake_mailer_honours_the_contract_and_records_emails() {
    let mailer = FakeMailer::default();
    mailer_contract(&mailer, "fake").await;
    let subjects: Vec<String> = mailer
        .sent()
        .into_iter()
        .map(|email| email.subject)
        .collect();
    assert_eq!(subjects, vec!["Contrat 1 fake", "Contrat 2 fake"]);
}

#[tokio::test]
async fn smtp_mailer_honours_the_contract() {
    let tag = run_tag();
    mailer_contract(&smtp_mailer(), &tag).await;
    delete_from_mailpit(&tag).await;
}

#[tokio::test]
async fn smtp_mailer_delivers_both_bodies_with_sender_and_reply_to() {
    let tag = run_tag();
    let subject = format!("Livraison {tag}");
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
    assert_eq!(message["From"]["Name"], "Test d'envoi SMTP");
    assert_eq!(message["ReplyTo"][0]["Address"], "cs@example.org");
    assert!(message["Text"].as_str().unwrap().contains("version texte"));
    assert!(
        message["HTML"]
            .as_str()
            .unwrap()
            .contains("<strong>HTML</strong>")
    );
    delete_from_mailpit(&tag).await;
}

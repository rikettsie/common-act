//! The SMTP mailer against a scripted SMTP server: accepted, refused (5xx)
//! and deferred (4xx) emails, and an unreachable server.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use std::net::SocketAddr;

use common_act::config::Config;
use common_act::mail::smtp::SmtpMailer;
use common_act::mail::{MailError, Mailer, OutgoingEmail};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const RECIPIENT: &str = "alice@example.org";

fn email() -> OutgoingEmail {
    OutgoingEmail {
        to: RECIPIENT.parse().unwrap(),
        from_name: "Conseil syndical – Résidence Démo".to_owned(),
        reply_to: vec![],
        cc: Vec::new(),
        subject: "Test".to_owned(),
        text: "Bonjour".to_owned(),
        html: "<p>Bonjour</p>".to_owned(),
    }
}

/// An SMTP server that accepts everything except `RCPT TO`, which gets
/// `rcpt_reply`. Serves a single connection.
async fn scripted_server(rcpt_reply: &'static str) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"220 scripted ESMTP\r\n").await.unwrap();
        let mut in_data = false;
        while let Ok(Some(line)) = lines.next_line().await {
            let reply: &str = if in_data {
                if line == "." {
                    in_data = false;
                    "250 queued\r\n"
                } else {
                    continue;
                }
            } else {
                let command = line.to_ascii_uppercase();
                if command.starts_with("EHLO") || command.starts_with("HELO") {
                    "250 scripted\r\n"
                } else if command.starts_with("MAIL FROM") {
                    "250 ok\r\n"
                } else if command.starts_with("RCPT TO") {
                    rcpt_reply
                } else if command.starts_with("DATA") {
                    in_data = true;
                    "354 go ahead\r\n"
                } else if command.starts_with("QUIT") {
                    let _ = write.write_all(b"221 bye\r\n").await;
                    break;
                } else {
                    "250 ok\r\n"
                }
            };
            if write.write_all(reply.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    addr
}

fn mailer_for(addr: SocketAddr) -> SmtpMailer {
    let url = format!("smtp://{addr}");
    let config = Config::from_lookup(|name| match name {
        "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
        "SMTP_URL" => Some(url.clone()),
        _ => None,
    })
    .unwrap();
    SmtpMailer::new(&config.smtp_url, config.mail_from_address).unwrap()
}

#[tokio::test]
async fn accepted_email_is_sent() {
    let mailer = mailer_for(scripted_server("250 ok\r\n").await);
    assert_eq!(mailer.send(&email()).await, Ok(()));
}

#[tokio::test]
async fn refused_recipient_is_a_permanent_failure_without_the_address() {
    let mailer =
        mailer_for(scripted_server("550 5.1.1 <alice@example.org>: no such user\r\n").await);
    let error = mailer.send(&email()).await.unwrap_err();
    assert!(matches!(error, MailError::Permanent(_)), "{error:?}");
    assert!(!error.to_string().contains(RECIPIENT), "{error}");
    assert!(error.to_string().contains("550"), "{error}");
}

#[tokio::test]
async fn deferred_email_is_a_temporary_failure() {
    let mailer = mailer_for(scripted_server("451 4.3.0 try again later\r\n").await);
    let error = mailer.send(&email()).await.unwrap_err();
    assert!(matches!(error, MailError::Temporary(_)), "{error:?}");
}

#[tokio::test]
async fn unreachable_server_is_a_temporary_failure() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let error = mailer_for(addr).send(&email()).await.unwrap_err();
    assert!(matches!(error, MailError::Temporary(_)), "{error:?}");
}

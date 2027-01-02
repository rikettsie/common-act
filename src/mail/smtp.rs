//! Sending email over SMTP, with `lettre`.

use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::Error as SmtpError;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::config::SmtpUrl;
use crate::mail::{EMAIL_LOGO_CID, EMAIL_LOGO_PNG, MailError, Mailer, OutgoingEmail};

/// Longest wait for the SMTP server at each step.
const SMTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Sends email through an SMTP server: Mailpit in development, the email
/// provider in production.
#[derive(Clone)]
pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from_address: Address,
    /// Whether to send to the domains reserved for testing (`.test`…): in
    /// development only, where Mailpit catches everything.
    deliver_to_test_domains: bool,
}

/// Top-level domains that can never receive mail (RFC 2606 and 6761):
/// fictional members of a demo use them, and sending there would only
/// produce bounces that harm the sender's reputation.
const RESERVED_TOP_LEVEL_DOMAINS: [&str; 4] = ["test", "example", "invalid", "localhost"];

/// Whether `domain` is reserved for testing, such as `example.test`.
fn is_reserved_domain(domain: &str) -> bool {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    let top = domain.rsplit('.').next().unwrap_or_default();
    RESERVED_TOP_LEVEL_DOMAINS.contains(&top)
}

impl SmtpMailer {
    /// Prepares a mailer for the server at `url`. No connection is opened yet.
    ///
    /// # Errors
    ///
    /// Returns [`MailError::Permanent`] if the URL cannot be used.
    pub fn new(url: &SmtpUrl, from_address: Address) -> Result<Self, MailError> {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(url.expose())
            .map_err(|_| MailError::Permanent("invalid SMTP_URL".to_owned()))?
            .timeout(Some(SMTP_TIMEOUT))
            .build();
        Ok(Self {
            transport,
            from_address,
            deliver_to_test_domains: false,
        })
    }

    /// The same mailer, sending to the domains reserved for testing too
    /// (`DELIVER_TO_TEST_DOMAINS`, for development with Mailpit).
    #[must_use]
    pub fn delivering_to_test_domains(mut self, deliver: bool) -> Self {
        self.deliver_to_test_domains = deliver;
        self
    }

    fn message(&self, email: &OutgoingEmail) -> Result<Message, MailError> {
        let from = Mailbox::new(Some(email.from_name.clone()), self.from_address.clone());
        let builder = email.reply_to.iter().fold(
            Message::builder().from(from).to(email.to.clone()),
            |builder, mailbox| builder.reply_to(mailbox.clone()),
        );
        let builder = email
            .cc
            .iter()
            .fold(builder, |builder, mailbox| builder.cc(mailbox.clone()));
        builder
            .subject(&email.subject)
            .multipart(body(email)?)
            .map_err(|_| MailError::Permanent("the email could not be built".to_owned()))
    }
}

/// Plain text, or HTML with the footer logo carried alongside it.
fn body(email: &OutgoingEmail) -> Result<MultiPart, MailError> {
    let png = ContentType::parse("image/png")
        .map_err(|_| MailError::Permanent("the logo type could not be set".to_owned()))?;
    let logo = Attachment::new_inline(EMAIL_LOGO_CID.to_owned()).body(EMAIL_LOGO_PNG.to_vec(), png);
    Ok(MultiPart::alternative()
        .singlepart(SinglePart::plain(email.text.clone()))
        .multipart(
            MultiPart::related()
                .singlepart(SinglePart::html(email.html.clone()))
                .singlepart(logo),
        ))
}

impl Mailer for SmtpMailer {
    async fn send(&self, email: &OutgoingEmail) -> Result<(), MailError> {
        if !self.deliver_to_test_domains && is_reserved_domain(email.to.email.domain()) {
            tracing::info!("email not sent: the recipient is on a domain reserved for testing");
            return Ok(());
        }
        let message = self.message(email)?;
        self.transport
            .send(message)
            .await
            .map(|_| ())
            .map_err(|error| classify(&error))
    }
}

/// Turns an SMTP failure into a [`MailError`]. Only the status code is kept:
/// the server's reply text often quotes the recipient's address.
fn classify(error: &SmtpError) -> MailError {
    let code = error.status().map_or_else(
        || "no SMTP code".to_owned(),
        |code| format!("SMTP code {code}"),
    );
    if error.is_permanent() {
        MailError::Permanent(format!("the mail server refused the email ({code})"))
    } else {
        MailError::Temporary(format!("the mail server could not take the email ({code})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::templates::{Footer, FooterKind, test_email};

    #[test]
    fn domains_reserved_for_testing_are_recognised() {
        for domain in [
            "example.test",
            "demo.example",
            "x.invalid",
            "localhost",
            "a.b.TEST.",
        ] {
            assert!(is_reserved_domain(domain), "{domain}");
        }
        for domain in ["example.org", "commonact.fr", "testing.fr", "test.com"] {
            assert!(!is_reserved_domain(domain), "{domain}");
        }
    }

    fn unreachable_mailer() -> SmtpMailer {
        // Port 1 on the loopback: nothing listens, so a real attempt fails at once.
        let url = crate::config::Config::from_lookup(|name| match name {
            "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
            "SMTP_URL" => Some("smtp://127.0.0.1:1".to_owned()),
            _ => None,
        })
        .unwrap()
        .smtp_url;
        SmtpMailer::new(&url, "notifications@commonact.fr".parse().unwrap()).unwrap()
    }

    fn email_to(address: &str) -> OutgoingEmail {
        let footer = Footer {
            kind: FooterKind::Platform,
            community_name: String::new(),
            privacy_url: String::new(),
        };
        test_email(address.parse().unwrap(), &footer).unwrap()
    }

    #[tokio::test]
    async fn emails_to_test_domains_are_skipped_without_any_attempt() {
        let mailer = unreachable_mailer();
        assert!(mailer.send(&email_to("owner1@example.test")).await.is_ok());
        assert!(
            mailer.send(&email_to("someone@example.org")).await.is_err(),
            "a real address is attempted (and fails here)"
        );
    }

    #[tokio::test]
    async fn development_may_deliver_to_test_domains() {
        let mailer = unreachable_mailer().delivering_to_test_domains(true);
        assert!(mailer.send(&email_to("owner1@example.test")).await.is_err());
    }

    #[test]
    fn the_copy_recipients_are_written_in_the_message() {
        let mut email = email_to("gestion@cabinet.test");
        email.cc = vec!["cs@example.test".parse().unwrap()];
        let formatted = unreachable_mailer().message(&email).unwrap().formatted();
        let headers = String::from_utf8_lossy(&formatted);
        assert!(headers.contains("Cc: cs@example.test"), "{headers}");
    }

    #[test]
    fn html_emails_carry_the_footer_logo_they_point_to() {
        let footer = Footer {
            kind: FooterKind::NoPersonalLinks,
            community_name: "Résidence Essai".to_owned(),
            privacy_url: "https://essai.example.test/privacy".to_owned(),
        };
        let email = test_email("someone@example.test".parse().unwrap(), &footer).unwrap();
        assert!(
            email
                .html
                .contains(&format!("src=\"cid:{EMAIL_LOGO_CID}\""))
        );

        let message = Message::builder()
            .from("noreply@example.test".parse().unwrap())
            .to(email.to.clone())
            .subject(&email.subject)
            .multipart(body(&email).unwrap())
            .unwrap();
        let raw = String::from_utf8(message.formatted()).unwrap();
        assert!(raw.contains("multipart/related"));
        assert!(raw.contains(&format!("Content-ID: <{EMAIL_LOGO_CID}>")));
        assert!(raw.contains("Content-Type: image/png"));
    }
}

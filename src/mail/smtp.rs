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
        })
    }

    fn message(&self, email: &OutgoingEmail) -> Result<Message, MailError> {
        let from = Mailbox::new(Some(email.from_name.clone()), self.from_address.clone());
        let builder = email.reply_to.iter().fold(
            Message::builder().from(from).to(email.to.clone()),
            |builder, mailbox| builder.reply_to(mailbox.clone()),
        );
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

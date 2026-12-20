//! Sending email over SMTP, with `lettre`.

use std::time::Duration;

use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::Error as SmtpError;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::config::SmtpUrl;
use crate::mail::{MailError, Mailer, OutgoingEmail};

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
            .multipart(MultiPart::alternative_plain_html(
                email.text.clone(),
                email.html.clone(),
            ))
            .map_err(|_| MailError::Permanent("the email could not be built".to_owned()))
    }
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

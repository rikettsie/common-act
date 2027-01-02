//! Outgoing email: the [`Mailer`] trait, its SMTP implementation, a fake
//! for tests, and the shared templates.
//!
//! Each kind of email is its own job, written at send time from identifiers
//! (see `tech.md`): personal links are created just before sending and never
//! stored in clear.

pub mod fake;
pub mod smtp;
pub mod templates;

use std::future::Future;

use lettre::message::Mailbox;

use crate::jobs::JobError;

/// Content-ID of the logo shown in the footer of every HTML email. The
/// image travels inside the email (`cid:`), so opening it loads nothing
/// from a server.
pub const EMAIL_LOGO_CID: &str = "logo@common-act";

/// The footer logo: line art, readable on light and dark mail clients.
pub(crate) const EMAIL_LOGO_PNG: &[u8] = include_bytes!("../../static/brand/logo-line-email.png");

/// An email ready to send, to exactly one recipient: links are personal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingEmail {
    /// The recipient.
    pub to: Mailbox,
    /// Name shown as the sender, e.g. « Conseil syndical – Résidence Démo ».
    /// The sender address itself comes from the configuration.
    pub from_name: String,
    /// Where replies go, if anywhere (e.g. the CS for the Syndic's emails).
    pub reply_to: Vec<Mailbox>,
    /// Who receives a copy, if anyone (e.g. the CS when a subject is shown
    /// to the Syndic). They see the recipient, and the recipient sees them.
    pub cc: Vec<Mailbox>,
    /// The subject line.
    pub subject: String,
    /// Plain-text body.
    pub text: String,
    /// HTML body, with no remote resource.
    pub html: String,
}

/// Why an email could not be sent. Messages never contain the recipient's
/// address: they may end up in `jobs.last_error`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MailError {
    /// Worth trying again later: server unreachable, SMTP 4xx.
    #[error("temporary mail failure: {0}")]
    Temporary(String),
    /// Will not work by retrying: address refused, SMTP 5xx.
    #[error("permanent mail failure: {0}")]
    Permanent(String),
}

impl From<MailError> for JobError {
    fn from(error: MailError) -> Self {
        match error {
            MailError::Temporary(_) => Self::Retryable(error.to_string()),
            MailError::Permanent(_) => Self::Permanent(error.to_string()),
        }
    }
}

/// Sends emails. The application uses SMTP; tests use [`fake::FakeMailer`].
pub trait Mailer: Send + Sync + 'static {
    /// Sends `email`.
    fn send(&self, email: &OutgoingEmail) -> impl Future<Output = Result<(), MailError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_mail_failure_is_retried() {
        let error = JobError::from(MailError::Temporary("server unreachable".to_owned()));
        assert!(matches!(error, JobError::Retryable(_)));
    }

    #[test]
    fn permanent_mail_failure_abandons_the_job() {
        let error = JobError::from(MailError::Permanent("address refused".to_owned()));
        assert!(matches!(error, JobError::Permanent(_)));
    }
}

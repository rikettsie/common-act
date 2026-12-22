//! The emails about subjects: pending (04), opened (05), reminders to the CS (09), abandoned (17), and the daily comment digest (14).

use askama::Template;
use lettre::message::Mailbox;

use super::{Footer, FooterKind, compose, from_cs, members_footer};
use crate::mail::OutgoingEmail;

/// A subject as the subject emails (04, 05, 09) mention it: never its
/// description (`trmails/README.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// Who proposed the subject.
    pub author: &'a str,
    /// When it was proposed, as « 12/06/2026 ».
    pub date: &'a str,
    /// Its title; `None` for a private subject, whose title never leaves
    /// the application (`trmails/README.md`).
    pub title: Option<&'a str>,
    /// Its page in the application (sign-in required).
    pub url: &'a str,
    /// Its tags, shown with a public subject only.
    pub tags: &'a [String],
}

#[derive(Template)]
#[template(path = "email/subject_pending.html")]
struct SubjectPendingHtml<'a> {
    subject: &'a SubjectMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/subject_pending.txt")]
struct SubjectPendingText<'a> {
    subject: &'a SubjectMention<'a>,
    footer: &'a Footer,
}

/// Email 04 (`trmails/04-sujet-en-attente.md`): a new subject waits for
/// the CS.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn subject_pending_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    subject: &SubjectMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        match subject.title {
            Some(title) => format!("À valider : « {title} »"),
            None => "À valider : un nouveau sujet privé".to_owned(),
        },
        &SubjectPendingText {
            subject,
            footer: &footer,
        },
        &SubjectPendingHtml {
            subject,
            footer: &footer,
        },
    )
}

#[derive(Template)]
#[template(path = "email/subject_opened.html")]
struct SubjectOpenedHtml<'a> {
    subject: &'a SubjectMention<'a>,
    for_author: bool,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/subject_opened.txt")]
struct SubjectOpenedText<'a> {
    subject: &'a SubjectMention<'a>,
    for_author: bool,
    footer: &'a Footer,
}

/// Email 05 (`trmails/05-sujet-ouvert.md`): a subject is open; its author
/// gets the short variant.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn subject_opened_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    subject: &SubjectMention<'_>,
    for_author: bool,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        match (subject.title, for_author) {
            (Some(title), true) => format!("Votre sujet est ouvert : « {title} »"),
            (Some(title), false) => format!("Nouveau sujet : « {title} »"),
            (None, true) => "Votre sujet privé est ouvert".to_owned(),
            (None, false) => "Un sujet privé vous est ouvert".to_owned(),
        },
        &SubjectOpenedText {
            subject,
            for_author,
            footer: &footer,
        },
        &SubjectOpenedHtml {
            subject,
            for_author,
            footer: &footer,
        },
    )
}

#[derive(Template)]
#[template(path = "email/subject_reminder.html")]
struct SubjectReminderHtml<'a> {
    subject: &'a SubjectMention<'a>,
    days: i32,
    overdue_after: i32,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/subject_reminder.txt")]
struct SubjectReminderText<'a> {
    subject: &'a SubjectMention<'a>,
    days: i32,
    overdue_after: i32,
    footer: &'a Footer,
}

/// Email 09, validation variant (`trmails/09-rappel-cs.md`): a subject has
/// been waiting for the CS for `days` days; past `overdue_after` days it is
/// flagged as overdue to every member.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn subject_reminder_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    subject: &SubjectMention<'_>,
    days: i32,
    overdue_after: i32,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("Rappel : sujet en attente depuis {days} jours"),
        &SubjectReminderText {
            subject,
            days,
            overdue_after,
            footer: &footer,
        },
        &SubjectReminderHtml {
            subject,
            days,
            overdue_after,
            footer: &footer,
        },
    )
}

/// An abandoned subject, as its author's email shows it
/// (`trmails/17-sujet-abandonne.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectAbandonedMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// Its title; `None` for a private subject, whose title never leaves
    /// the application.
    pub title: Option<&'a str>,
    /// The CS's reason.
    pub reason: &'a str,
    /// The subject's page (sign-in required).
    pub url: &'a str,
}

#[derive(Template)]
#[template(path = "email/subject_abandoned.html")]
struct SubjectAbandonedHtml<'a> {
    subject: &'a SubjectAbandonedMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/subject_abandoned.txt")]
struct SubjectAbandonedText<'a> {
    subject: &'a SubjectAbandonedMention<'a>,
    footer: &'a Footer,
}

/// Email 17 (`trmails/17-sujet-abandonne.md`): the CS abandoned the
/// recipient's subject, with its reason.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn subject_abandoned_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    subject: &SubjectAbandonedMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    let title = match subject.title {
        Some(title) => format!("Sujet abandonné : « {title} »"),
        None => "Votre sujet privé a été abandonné".to_owned(),
    };
    compose(
        to,
        from_cs(community_name),
        vec![],
        title,
        &SubjectAbandonedText {
            subject,
            footer: &footer,
        },
        &SubjectAbandonedHtml {
            subject,
            footer: &footer,
        },
    )
}

/// A subject in the digest: its title, unless private, and how many new
/// comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestItem {
    /// The title; `None` for a private subject.
    pub title: Option<String>,
    /// New comments by others.
    pub count: i64,
    /// The subject's page (sign-in required).
    pub url: String,
}

impl DigestItem {
    /// « Interphone : 2 nouveaux commentaires ».
    pub fn line(&self) -> String {
        let title = self
            .title
            .as_deref()
            .unwrap_or("Un sujet privé auquel vous participez");
        format!("{title} : {}", new_comments(self.count))
    }
}

/// « 1 nouveau commentaire », « 3 nouveaux commentaires ».
fn new_comments(count: i64) -> String {
    if count == 1 {
        "1 nouveau commentaire".to_owned()
    } else {
        format!("{count} nouveaux commentaires")
    }
}

/// The daily digest, as email 14 shows it (`trmails/14-digest-commentaires.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subjects with new comments, most recent activity first.
    pub items: &'a [DigestItem],
    /// Where to turn the digest off (sign-in required).
    pub settings_url: &'a str,
}

impl DigestMention<'_> {
    /// New comments in all.
    pub fn total(&self) -> i64 {
        self.items.iter().map(|item| item.count).sum()
    }
}

#[derive(Template)]
#[template(path = "email/comment_digest.html")]
struct DigestHtml<'a> {
    digest: &'a DigestMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/comment_digest.txt")]
struct DigestText<'a> {
    digest: &'a DigestMention<'a>,
    footer: &'a Footer,
}

/// Email 14 (`trmails/14-digest-commentaires.md`): how many comments
/// others posted, subject by subject; never their text or authors.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn digest_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    digest: &DigestMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("{} à {community_name}", new_comments(digest.total())),
        &DigestText {
            digest,
            footer: &footer,
        },
        &DigestHtml {
            digest,
            footer: &footer,
        },
    )
}

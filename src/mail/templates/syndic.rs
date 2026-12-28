//! The emails to and about the Syndic: a decision handed over (12), its follow-up (13), and a subject shown for information (15).

use askama::Template;
use lettre::message::Mailbox;

use super::{Footer, FooterKind, compose, from_cs, members_footer};
use crate::mail::OutgoingEmail;

/// A decision handed to the Syndic, as email 12 shows it
/// (`trmails/12-transmission-syndic.md`): formal, a written record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffMention<'a> {
    /// The community's name.
    pub community_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// The proposal adopted, as paragraphs.
    pub proposal: &'a [String],
    /// How the decision was taken.
    pub basis: HandoffBasis<'a>,
    /// What the CS asks the Syndic to do, as paragraphs.
    pub request: &'a [String],
    /// The personal link to acknowledge.
    pub acknowledge_url: &'a str,
    /// The personal link to report the work done.
    pub done_url: &'a str,
    /// The subject in the application (sign-in required).
    pub dossier_url: &'a str,
}

/// How a decision handed to the Syndic was taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffBasis<'a> {
    /// Voted in the application and certified by the CS.
    Vote {
        /// When the CS certified the result, as « 12/01/2027 ».
        certified_on: &'a str,
        /// Tantièmes for.
        yes: i64,
        /// Tantièmes against.
        no: i64,
        /// Tantièmes abstaining.
        abstain: i64,
        /// The tantièmes of the households that voted, in whole percent.
        turnout_percent: i64,
    },
    /// Taken outside the application (0053).
    Outside {
        /// Where it comes from, e.g. « Assemblée générale du 12/06/2025 ».
        source: &'a str,
        /// When, as « 12/06/2025 ».
        decided_on: &'a str,
    },
}

#[derive(Template)]
#[template(path = "email/handoff.html")]
struct HandoffHtml<'a> {
    handoff: &'a HandoffMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/handoff.txt")]
struct HandoffText<'a> {
    handoff: &'a HandoffMention<'a>,
    footer: &'a Footer,
}

/// Email 12 (`trmails/12-transmission-syndic.md`): a decision to carry
/// out, to one Syndic contact; replies reach the CS.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn handoff_email(
    to: Mailbox,
    reply_to: Vec<Mailbox>,
    handoff: &HandoffMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::Syndic,
        community_name: handoff.community_name.to_owned(),
        privacy_url: String::new(),
    };
    compose(
        to,
        from_cs(handoff.community_name),
        reply_to,
        format!(
            "[{}] Décision des copropriétaires à exécuter : {}",
            handoff.community_name, handoff.title
        ),
        &HandoffText {
            handoff,
            footer: &footer,
        },
        &HandoffHtml {
            handoff,
            footer: &footer,
        },
    )
}

/// A step the Syndic took, as email 13 shows it (`trmails/13-suivi-syndic.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyndicUpdateMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// When, as « 12/01/2027 ».
    pub date: &'a str,
    /// Done, rather than acknowledged.
    pub done: bool,
    /// Whether the Syndic left a comment on the subject.
    pub with_comment: bool,
    /// Whether a CS member recorded the step for the Syndic.
    pub recorded_by_cs: bool,
    /// The subject's page (sign-in required).
    pub url: &'a str,
}

impl SyndicUpdateMention<'_> {
    /// The new status, as members read it.
    pub fn status(&self) -> &'static str {
        if self.done {
            "Réalisé"
        } else {
            "Pris en compte par le Syndic"
        }
    }
}

#[derive(Template)]
#[template(path = "email/syndic_update.html")]
struct SyndicUpdateHtml<'a> {
    update: &'a SyndicUpdateMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/syndic_update.txt")]
struct SyndicUpdateText<'a> {
    update: &'a SyndicUpdateMention<'a>,
    footer: &'a Footer,
}

/// Email 13 (`trmails/13-suivi-syndic.md`): the Syndic acknowledged a
/// decision, or reported it done.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn syndic_update_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    update: &SyndicUpdateMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    let subject = if update.done {
        format!("Le Syndic signale comme terminé : « {} »", update.title)
    } else {
        format!("Le Syndic a pris en charge : « {} »", update.title)
    };
    compose(
        to,
        from_cs(community_name),
        vec![],
        subject,
        &SyndicUpdateText {
            update,
            footer: &footer,
        },
        &SyndicUpdateHtml {
            update,
            footer: &footer,
        },
    )
}

/// A subject shown to the Syndic, as email 15 shows it
/// (`trmails/15-sujet-visible-syndic.md`): for information only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownToSyndicMention<'a> {
    /// The community's name.
    pub community_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// Its status, as members read it.
    pub status: &'a str,
    /// The message joined by whoever showed it, if any.
    pub message: Option<&'a str>,
    /// The subject in the application (sign-in required).
    pub dossier_url: &'a str,
}

#[derive(Template)]
#[template(path = "email/shown_to_syndic.html")]
struct ShownToSyndicHtml<'a> {
    shown: &'a ShownToSyndicMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/shown_to_syndic.txt")]
struct ShownToSyndicText<'a> {
    shown: &'a ShownToSyndicMention<'a>,
    footer: &'a Footer,
}

/// Email 15 (`trmails/15-sujet-visible-syndic.md`): a subject shown to one
/// Syndic contact, no action asked; replies reach the CS.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn shown_to_syndic_email(
    to: Mailbox,
    reply_to: Vec<Mailbox>,
    shown: &ShownToSyndicMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::Syndic,
        community_name: shown.community_name.to_owned(),
        privacy_url: String::new(),
    };
    compose(
        to,
        from_cs(shown.community_name),
        reply_to,
        format!(
            "[{}] Pour information : {}",
            shown.community_name, shown.title
        ),
        &ShownToSyndicText {
            shown,
            footer: &footer,
        },
        &ShownToSyndicHtml {
            shown,
            footer: &footer,
        },
    )
}

//! The emails about polls: opened (06), reminder (07), closed (08), certification reminder (09), certified (10) and not certified (11).

use askama::Template;
use lettre::message::Mailbox;

use super::{Footer, FooterKind, compose, from_cs, members_footer};
use crate::mail::OutgoingEmail;

/// A poll as email 06 shows it (`trmails/06-scrutin-ouvert.md`): no
/// partial results, no comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollOpenedMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title: polls only exist on public subjects.
    pub title: &'a str,
    /// The proposal, as paragraphs.
    pub proposal: &'a [String],
    /// The last day to vote, as « 12/01/2027 ».
    pub last_day: &'a str,
    /// The household's weight, in general tantièmes.
    pub weight: i64,
    /// The other member of the household, who shares the vote, if any.
    pub shared_with: Option<&'a str>,
    /// Whether names are hidden.
    pub anonymous: bool,
    /// The subject's page, to read the discussion or change the vote
    /// (sign-in required).
    pub url: &'a str,
    /// The recipient's personal link: one use, final (0027).
    pub vote_url: &'a str,
}

#[derive(Template)]
#[template(path = "email/poll_opened.html")]
struct PollOpenedHtml<'a> {
    poll: &'a PollOpenedMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/poll_opened.txt")]
struct PollOpenedText<'a> {
    poll: &'a PollOpenedMention<'a>,
    footer: &'a Footer,
}

/// Email 06 (`trmails/06-scrutin-ouvert.md`): a poll opened, with the
/// recipient's personal link to vote, so the footer says not to forward it.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn poll_opened_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    poll: &PollOpenedMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::PersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("Votez avant le {} : « {} »", poll.last_day, poll.title),
        &PollOpenedText {
            poll,
            footer: &footer,
        },
        &PollOpenedHtml {
            poll,
            footer: &footer,
        },
    )
}

/// A poll as email 07 shows it (`trmails/07-rappel-vote.md`): the
/// participation, never partial results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollReminderMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// The proposal, as paragraphs.
    pub proposal: &'a [String],
    /// The last day to vote, as « 12/01/2027 ».
    pub last_day: &'a str,
    /// Households that voted so far.
    pub voters: i64,
    /// Households called to vote.
    pub electors: i64,
    /// The tantièmes of the households that voted, in whole percent.
    pub turnout_percent: i64,
    /// The subject's page (sign-in required).
    pub url: &'a str,
    /// A new personal link, replacing the one of email 06.
    pub vote_url: &'a str,
}

impl PollReminderMention<'_> {
    /// « 1 foyer sur 2 a voté », « 3 foyers sur 20 ont voté ».
    pub fn turnout(&self) -> String {
        if self.voters == 1 {
            format!("1 foyer sur {} a voté", self.electors)
        } else {
            format!("{} foyers sur {} ont voté", self.voters, self.electors)
        }
    }
}

#[derive(Template)]
#[template(path = "email/poll_reminder.html")]
struct PollReminderHtml<'a> {
    poll: &'a PollReminderMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/poll_reminder.txt")]
struct PollReminderText<'a> {
    poll: &'a PollReminderMention<'a>,
    footer: &'a Footer,
}

/// Email 07 (`trmails/07-rappel-vote.md`): two days left, the household has
/// not voted; with a new personal link.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn poll_reminder_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    poll: &PollReminderMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::PersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("Plus que deux jours pour voter : « {} »", poll.title),
        &PollReminderText {
            poll,
            footer: &footer,
        },
        &PollReminderHtml {
            poll,
            footer: &footer,
        },
    )
}

/// A closed poll as email 08 shows it (`trmails/08-certification-requise.md`):
/// totals and participation, never the voters' names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollClosedMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// Tantièmes that voted yes.
    pub yes: i64,
    /// Tantièmes that voted no.
    pub no: i64,
    /// Tantièmes that abstained.
    pub abstain: i64,
    /// The provisional outcome, as « proposition adoptée ».
    pub outcome: &'a str,
    /// Households that voted.
    pub voters: i64,
    /// Households called to vote.
    pub electors: i64,
    /// The tantièmes of the households that voted, in whole percent.
    pub turnout_percent: i64,
    /// CS members needed to certify.
    pub cs_majority: i64,
    /// CS members in office when the poll closed.
    pub cs_size: i64,
    /// The last day to certify, as « 12/01/2027 ».
    pub last_day: &'a str,
    /// The subject's page, with the results (sign-in required).
    pub url: &'a str,
}

impl PollClosedMention<'_> {
    /// « 1 foyer sur 2 a voté », « 3 foyers sur 4 ont voté ».
    pub fn turnout(&self) -> String {
        if self.voters == 1 {
            format!("1 foyer sur {} a voté", self.electors)
        } else {
            format!("{} foyers sur {} ont voté", self.voters, self.electors)
        }
    }

    /// « 1 membre du conseil syndical sur 1 », « 3 membres … sur 5 ».
    pub fn majority(&self) -> String {
        let members = if self.cs_majority == 1 {
            "membre"
        } else {
            "membres"
        };
        format!(
            "{} {members} du conseil syndical sur {}",
            self.cs_majority, self.cs_size
        )
    }
}

#[derive(Template)]
#[template(path = "email/poll_closed.html")]
struct PollClosedHtml<'a> {
    poll: &'a PollClosedMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/poll_closed.txt")]
struct PollClosedText<'a> {
    poll: &'a PollClosedMention<'a>,
    footer: &'a Footer,
}

/// Email 08 (`trmails/08-certification-requise.md`): a poll closed, the CS
/// has to certify its result.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn poll_closed_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    poll: &PollClosedMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("À certifier : résultat du vote « {} »", poll.title),
        &PollClosedText {
            poll,
            footer: &footer,
        },
        &PollClosedHtml {
            poll,
            footer: &footer,
        },
    )
}

/// A closed poll's frozen totals, as emails 10 and 11 show them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenResults {
    /// Tantièmes that voted yes.
    pub yes: i64,
    /// Tantièmes that voted no.
    pub no: i64,
    /// Tantièmes that abstained.
    pub abstain: i64,
    /// Households that voted.
    pub voters: i64,
    /// Households called to vote.
    pub electors: i64,
    /// The tantièmes of the households that voted, in whole percent.
    pub turnout_percent: i64,
}

impl FrozenResults {
    /// « 1 foyer sur 2 a voté », « 3 foyers sur 4 ont voté ».
    pub fn turnout(&self) -> String {
        if self.voters == 1 {
            format!("1 foyer sur {} a voté", self.electors)
        } else {
            format!("{} foyers sur {} ont voté", self.voters, self.electors)
        }
    }
}

/// A certified result as email 10 shows it (`trmails/10-resultat-certifie.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollCertifiedMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// The proposal, as paragraphs.
    pub proposal: &'a [String],
    /// Whether the proposal was adopted.
    pub adopted: bool,
    /// The outcome, as « proposition adoptée ».
    pub outcome: &'a str,
    /// The frozen totals.
    pub results: &'a FrozenResults,
    /// The subject's page (sign-in required).
    pub url: &'a str,
    /// The decision register (sign-in required).
    pub register_url: &'a str,
}

#[derive(Template)]
#[template(path = "email/poll_certified.html")]
struct PollCertifiedHtml<'a> {
    poll: &'a PollCertifiedMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/poll_certified.txt")]
struct PollCertifiedText<'a> {
    poll: &'a PollCertifiedMention<'a>,
    footer: &'a Footer,
}

/// Email 10 (`trmails/10-resultat-certifie.md`): the CS certified a result.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn poll_certified_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    poll: &PollCertifiedMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    let subject = if poll.adopted {
        format!("Décision adoptée : « {} »", poll.title)
    } else {
        format!("Proposition rejetée : « {} »", poll.title)
    };
    compose(
        to,
        from_cs(community_name),
        vec![],
        subject,
        &PollCertifiedText {
            poll,
            footer: &footer,
        },
        &PollCertifiedHtml {
            poll,
            footer: &footer,
        },
    )
}

/// A refused certification as email 11 shows it
/// (`trmails/11-resultat-non-certifie.md`): the reasons, unsigned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollNotCertifiedMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// The CS members' reasons for refusing.
    pub reasons: &'a [String],
    /// The frozen totals.
    pub results: &'a FrozenResults,
    /// The subject's page (sign-in required).
    pub url: &'a str,
}

#[derive(Template)]
#[template(path = "email/poll_not_certified.html")]
struct PollNotCertifiedHtml<'a> {
    poll: &'a PollNotCertifiedMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/poll_not_certified.txt")]
struct PollNotCertifiedText<'a> {
    poll: &'a PollNotCertifiedMention<'a>,
    footer: &'a Footer,
}

/// Email 11 (`trmails/11-resultat-non-certifie.md`): the CS refused to
/// certify a result; the subject stays open.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn poll_not_certified_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    poll: &PollNotCertifiedMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("Vote non certifié : « {} »", poll.title),
        &PollNotCertifiedText {
            poll,
            footer: &footer,
        },
        &PollNotCertifiedHtml {
            poll,
            footer: &footer,
        },
    )
}

/// A certification still waiting, as email 09 shows it
/// (`trmails/09-rappel-cs.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificationReminderMention<'a> {
    /// The recipient's first name, to greet them.
    pub recipient_first_name: &'a str,
    /// The subject's title.
    pub title: &'a str,
    /// The last day to certify, as « 12/01/2027 ».
    pub last_day: &'a str,
    /// Certifications so far.
    pub approvals: i64,
    /// Certifications needed.
    pub majority: i64,
    /// The subject's page, where to decide (sign-in required).
    pub url: &'a str,
}

impl CertificationReminderMention<'_> {
    /// « 1 certification sur les 2 nécessaires ».
    pub fn progress(&self) -> String {
        let noun = if self.approvals == 1 {
            "certification"
        } else {
            "certifications"
        };
        format!(
            "{} {noun} sur les {} nécessaires",
            self.approvals, self.majority
        )
    }
}

#[derive(Template)]
#[template(path = "email/certification_reminder.html")]
struct CertificationReminderHtml<'a> {
    poll: &'a CertificationReminderMention<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/certification_reminder.txt")]
struct CertificationReminderText<'a> {
    poll: &'a CertificationReminderMention<'a>,
    footer: &'a Footer,
}

/// Email 09, certification variant (`trmails/09-rappel-cs.md`): a CS
/// member has not decided on a result yet.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn certification_reminder_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    poll: &CertificationReminderMention<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = members_footer(community_name, privacy_url);
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("Rappel : résultat à certifier jusqu'au {}", poll.last_day),
        &CertificationReminderText {
            poll,
            footer: &footer,
        },
        &CertificationReminderHtml {
            poll,
            footer: &footer,
        },
    )
}

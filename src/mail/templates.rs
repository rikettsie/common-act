//! Shared email templates: an HTML and a plain-text layout, and the common
//! footer (`trmails/README.md`). Every email extends both layouts.

use askama::Template;
use lettre::message::Mailbox;

use crate::mail::OutgoingEmail;

/// Which footer an email carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FooterKind {
    /// To members, with personal links: adds « ne transférez pas ».
    PersonalLinks,
    /// To members, without personal links.
    NoPersonalLinks,
    /// To the property manager.
    Syndic,
    /// The invitation, whose body already presents the tool and links to
    /// the privacy notice: only « ne transférez pas ».
    Invitation,
}

/// The footer's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Footer {
    /// Which variant to show.
    pub kind: FooterKind,
    /// The community's name, e.g. « Résidence Démo ».
    pub community_name: String,
    /// Address of the privacy notice.
    pub privacy_url: String,
}

#[derive(Template)]
#[template(path = "email/test_email.html")]
struct TestEmailHtml<'a> {
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/test_email.txt")]
struct TestEmailText<'a> {
    footer: &'a Footer,
}

/// The email sent by `common-act send-test-email`, to check that sending
/// and deliverability work.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn test_email(to: Mailbox, footer: &Footer) -> Result<OutgoingEmail, askama::Error> {
    Ok(OutgoingEmail {
        to,
        from_name: "Common Act".to_owned(),
        reply_to: vec![],
        subject: "Test d'envoi — Common Act".to_owned(),
        text: TestEmailText { footer }.render()?,
        html: TestEmailHtml { footer }.render()?,
    })
}

#[derive(Template)]
#[template(path = "email/login_link.html")]
struct LoginLinkHtml<'a> {
    community_name: &'a str,
    login_url: &'a str,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/login_link.txt")]
struct LoginLinkText<'a> {
    community_name: &'a str,
    login_url: &'a str,
    footer: &'a Footer,
}

/// Email 03 (`trmails/03-lien-connexion.md`): the login link.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn login_link_email(
    to: Mailbox,
    community_name: &str,
    login_url: &str,
    privacy_url: &str,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::PersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: "Votre lien de connexion à Common Act".to_owned(),
        text: LoginLinkText {
            community_name,
            login_url,
            footer: &footer,
        }
        .render()?,
        html: LoginLinkHtml {
            community_name,
            login_url,
            footer: &footer,
        }
        .render()?,
    })
}

/// What email 16 reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TantiemesChange<'a> {
    /// The lot's number.
    pub lot_number: &'a str,
    /// Its tantièmes before the change.
    pub old: i32,
    /// Its tantièmes now.
    pub new: i32,
    /// Which version of the email.
    pub audience: TantiemesChangeAudience<'a>,
}

/// The two versions of email 16, with what each shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TantiemesChangeAudience<'a> {
    /// A CS member, other than the author.
    Cs {
        /// Who made the change.
        author: &'a str,
        /// The community's new total.
        total: i64,
        /// The lots page.
        lots_url: &'a str,
    },
    /// The lot's owner.
    Owner {
        /// Their new voting weight.
        weight: i64,
        /// The community's home page.
        home_url: &'a str,
    },
}

#[derive(Template)]
#[template(path = "email/tantiemes_changed.html")]
struct TantiemesChangedHtml<'a> {
    change: &'a TantiemesChange<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/tantiemes_changed.txt")]
struct TantiemesChangedText<'a> {
    change: &'a TantiemesChange<'a>,
    footer: &'a Footer,
}

/// Email 16 (`trmails/16-tantiemes-modifies.md`): a lot's tantièmes were
/// corrected.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn tantiemes_changed_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    change: &TantiemesChange<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::NoPersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("Tantièmes modifiés : lot {}", change.lot_number),
        text: TantiemesChangedText {
            change,
            footer: &footer,
        }
        .render()?,
        html: TantiemesChangedHtml {
            change,
            footer: &footer,
        }
        .render()?,
    })
}

/// What email 01 says to one owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation<'a> {
    /// The owner's first name.
    pub first_name: &'a str,
    /// The owner's last name.
    pub last_name: &'a str,
    /// Who answers for the community's personal data.
    pub data_controller: &'a str,
    /// The owner's general tantièmes today.
    pub tantiemes: i64,
    /// The numbers of the lots they own today.
    pub lots: &'a [String],
    /// The confirmation page to join.
    pub join_url: &'a str,
    /// The confirmation page to decline.
    pub decline_url: &'a str,
    /// Whether this is the single reminder.
    pub reminder: bool,
}

impl Invitation<'_> {
    /// « lot 12 » or « lots 12, C1 ».
    pub fn lots_label(&self) -> String {
        match self.lots {
            [single] => format!("lot {single}"),
            lots => format!("lots {}", lots.join(", ")),
        }
    }
}

#[derive(Template)]
#[template(path = "email/invitation.html")]
struct InvitationHtml<'a> {
    invitation: &'a Invitation<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/invitation.txt")]
struct InvitationText<'a> {
    invitation: &'a Invitation<'a>,
    footer: &'a Footer,
}

/// Email 01 (`trmails/01-invitation.md`): an owner's invitation, or its
/// single reminder.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn invitation_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    invitation: &Invitation<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::Invitation,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    let subject =
        format!("Invitation : l'outil de concertation des copropriétaires de {community_name}");
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: if invitation.reminder {
            format!("Rappel : {subject}")
        } else {
            subject
        },
        text: InvitationText {
            invitation,
            footer: &footer,
        }
        .render()?,
        html: InvitationHtml {
            invitation,
            footer: &footer,
        }
        .render()?,
    })
}

/// What email 02 says to an invited co-member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoMemberInvitation<'a> {
    /// The inviting owner's first name.
    pub owner_first_name: &'a str,
    /// The inviting owner's last name.
    pub owner_last_name: &'a str,
    /// The confirmation page to accept.
    pub accept_url: &'a str,
    /// The confirmation page for « ce n'est pas moi ».
    pub decline_url: &'a str,
}

#[derive(Template)]
#[template(path = "email/co_member_invitation.html")]
struct CoMemberInvitationHtml<'a> {
    invitation: &'a CoMemberInvitation<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/co_member_invitation.txt")]
struct CoMemberInvitationText<'a> {
    invitation: &'a CoMemberInvitation<'a>,
    footer: &'a Footer,
}

/// Email 02 (`trmails/02-invitation-co-membre.md`): an owner invites a
/// co-member. No lots, tantièmes or subjects.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn co_member_invitation_email(
    to: Mailbox,
    community_name: &str,
    privacy_url: &str,
    invitation: &CoMemberInvitation<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::PersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!(
            "{} {} vous invite sur Common Act ({community_name})",
            invitation.owner_first_name, invitation.owner_last_name
        ),
        text: CoMemberInvitationText {
            invitation,
            footer: &footer,
        }
        .render()?,
        html: CoMemberInvitationHtml {
            invitation,
            footer: &footer,
        }
        .render()?,
    })
}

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

fn members_footer(community_name: &str, privacy_url: &str) -> Footer {
    Footer {
        kind: FooterKind::NoPersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    }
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: match subject.title {
            Some(title) => format!("À valider : « {title} »"),
            None => "À valider : un nouveau sujet privé".to_owned(),
        },
        text: SubjectPendingText {
            subject,
            footer: &footer,
        }
        .render()?,
        html: SubjectPendingHtml {
            subject,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: match (subject.title, for_author) {
            (Some(title), true) => format!("Votre sujet est ouvert : « {title} »"),
            (Some(title), false) => format!("Nouveau sujet : « {title} »"),
            (None, true) => "Votre sujet privé est ouvert".to_owned(),
            (None, false) => "Un sujet privé vous est ouvert".to_owned(),
        },
        text: SubjectOpenedText {
            subject,
            for_author,
            footer: &footer,
        }
        .render()?,
        html: SubjectOpenedHtml {
            subject,
            for_author,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("Rappel : sujet en attente depuis {days} jours"),
        text: SubjectReminderText {
            subject,
            days,
            overdue_after,
            footer: &footer,
        }
        .render()?,
        html: SubjectReminderHtml {
            subject,
            days,
            overdue_after,
            footer: &footer,
        }
        .render()?,
    })
}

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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("Votez avant le {} : « {} »", poll.last_day, poll.title),
        text: PollOpenedText {
            poll,
            footer: &footer,
        }
        .render()?,
        html: PollOpenedHtml {
            poll,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("Plus que deux jours pour voter : « {} »", poll.title),
        text: PollReminderText {
            poll,
            footer: &footer,
        }
        .render()?,
        html: PollReminderHtml {
            poll,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("À certifier : résultat du vote « {} »", poll.title),
        text: PollClosedText {
            poll,
            footer: &footer,
        }
        .render()?,
        html: PollClosedHtml {
            poll,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject,
        text: PollCertifiedText {
            poll,
            footer: &footer,
        }
        .render()?,
        html: PollCertifiedHtml {
            poll,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("Vote non certifié : « {} »", poll.title),
        text: PollNotCertifiedText {
            poll,
            footer: &footer,
        }
        .render()?,
        html: PollNotCertifiedHtml {
            poll,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("Rappel : résultat à certifier jusqu'au {}", poll.last_day),
        text: CertificationReminderText {
            poll,
            footer: &footer,
        }
        .render()?,
        html: CertificationReminderHtml {
            poll,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: title,
        text: SubjectAbandonedText {
            subject,
            footer: &footer,
        }
        .render()?,
        html: SubjectAbandonedHtml {
            subject,
            footer: &footer,
        }
        .render()?,
    })
}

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
    /// When the CS certified the result, as « 12/01/2027 ».
    pub certified_on: &'a str,
    /// Tantièmes for, against and abstaining.
    pub yes: i64,
    /// Tantièmes against.
    pub no: i64,
    /// Tantièmes abstaining.
    pub abstain: i64,
    /// The tantièmes of the households that voted, in whole percent.
    pub turnout_percent: i64,
    /// What the CS asks the Syndic to do, as paragraphs.
    pub request: &'a [String],
    /// The personal link to acknowledge.
    pub acknowledge_url: &'a str,
    /// The personal link to report the work done.
    pub done_url: &'a str,
    /// The subject in the application (sign-in required).
    pub dossier_url: &'a str,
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {}", handoff.community_name),
        reply_to,
        subject: format!(
            "[{}] Décision des copropriétaires à exécuter : {}",
            handoff.community_name, handoff.title
        ),
        text: HandoffText {
            handoff,
            footer: &footer,
        }
        .render()?,
        html: HandoffHtml {
            handoff,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject,
        text: SyndicUpdateText {
            update,
            footer: &footer,
        }
        .render()?,
        html: SyndicUpdateHtml {
            update,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {}", shown.community_name),
        reply_to,
        subject: format!(
            "[{}] Pour information : {}",
            shown.community_name, shown.title
        ),
        text: ShownToSyndicText {
            shown,
            footer: &footer,
        }
        .render()?,
        html: ShownToSyndicHtml {
            shown,
            footer: &footer,
        }
        .render()?,
    })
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
    Ok(OutgoingEmail {
        to,
        from_name: format!("Conseil syndical – {community_name}"),
        reply_to: vec![],
        subject: format!("{} à {community_name}", new_comments(digest.total())),
        text: DigestText {
            digest,
            footer: &footer,
        }
        .render()?,
        html: DigestHtml {
            digest,
            footer: &footer,
        }
        .render()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn footer(kind: FooterKind) -> Footer {
        Footer {
            kind,
            community_name: "Résidence Démo".to_owned(),
            privacy_url: "https://demo.commonact.fr/privacy".to_owned(),
        }
    }

    fn render(kind: FooterKind) -> OutgoingEmail {
        test_email("alice@example.org".parse().unwrap(), &footer(kind)).unwrap()
    }

    const DO_NOT_FORWARD: &str = "Ne transférez pas cet e-mail";

    #[test]
    fn personal_links_footer_warns_against_forwarding() {
        let email = render(FooterKind::PersonalLinks);
        assert!(email.text.contains(DO_NOT_FORWARD));
        assert!(email.html.contains(DO_NOT_FORWARD));
    }

    #[test]
    fn footer_without_personal_links_does_not_warn() {
        let email = render(FooterKind::NoPersonalLinks);
        assert!(!email.text.contains(DO_NOT_FORWARD));
        assert!(email.text.contains("Note d'information sur vos données"));
    }

    #[test]
    fn syndic_footer_presents_the_tool_without_privacy_notice() {
        let email = render(FooterKind::Syndic);
        assert!(email.text.contains("Envoyé via Common Act"));
        assert!(!email.text.contains("Note d'information"));
    }

    #[test]
    fn both_bodies_carry_the_community_name_and_the_privacy_link() {
        let email = render(FooterKind::NoPersonalLinks);
        for body in [&email.text, &email.html] {
            assert!(body.contains("Résidence Démo"));
            assert!(body.contains("https://demo.commonact.fr/privacy"));
        }
    }

    #[test]
    fn html_body_loads_no_remote_resource() {
        let html = render(FooterKind::PersonalLinks).html.to_lowercase();
        for forbidden in ["<link", "<script", "url(", "@import", "srcset="] {
            assert!(!html.contains(forbidden), "found {forbidden}");
        }
        let sources: Vec<&str> = html.split(" src=\"").skip(1).collect();
        assert_eq!(sources.len(), html.matches("<img").count());
        for source in sources {
            assert!(source.starts_with("cid:"), "remote image: {source}");
        }
    }

    #[test]
    fn text_body_contains_no_html() {
        let text = render(FooterKind::PersonalLinks).text;
        assert!(!text.contains('<') && !text.contains('>'), "{text}");
    }

    #[test]
    fn community_name_is_escaped_in_html_only() {
        let footer = Footer {
            community_name: "Les <Tilleuls> & Co".to_owned(),
            ..footer(FooterKind::NoPersonalLinks)
        };
        let email = test_email("alice@example.org".parse().unwrap(), &footer).unwrap();
        assert!(!email.html.contains("<Tilleuls>"));
        assert!(email.text.contains("Les <Tilleuls> & Co"));
    }

    #[test]
    fn login_link_email_carries_the_link_and_the_personal_links_warning() {
        let email = login_link_email(
            "alice@example.org".parse().unwrap(),
            "Résidence Démo",
            "https://demo.commonact.fr/login/link/abc",
            "https://demo.commonact.fr/privacy",
        )
        .unwrap();
        assert_eq!(email.from_name, "Conseil syndical – Résidence Démo");
        for body in [&email.text, &email.html] {
            assert!(body.contains("https://demo.commonact.fr/login/link/abc"));
            assert!(body.contains("15 minutes"));
            assert!(body.contains(DO_NOT_FORWARD));
        }
    }

    fn tantiemes_email(audience: TantiemesChangeAudience<'_>) -> OutgoingEmail {
        let change = TantiemesChange {
            lot_number: "12",
            old: 420,
            new: 410,
            audience,
        };
        tantiemes_changed_email(
            "alice@example.org".parse().unwrap(),
            "Résidence Démo",
            "https://demo.commonact.fr/privacy",
            &change,
        )
        .unwrap()
    }

    #[test]
    fn tantiemes_email_to_the_cs_names_the_author_and_the_total() {
        let email = tantiemes_email(TantiemesChangeAudience::Cs {
            author: "Alice Martin",
            total: 9990,
            lots_url: "https://demo.commonact.fr/lots",
        });
        assert_eq!(email.subject, "Tantièmes modifiés : lot 12");
        for body in [&email.text, &email.html] {
            assert!(body.contains("Alice Martin a modifié les tantièmes généraux du lot 12"));
            assert!(body.contains("420 → 410"));
            assert!(body.contains("9990 tantièmes"));
            assert!(body.contains("https://demo.commonact.fr/lots"));
            assert!(!body.contains(DO_NOT_FORWARD));
        }
    }

    #[test]
    fn tantiemes_email_to_the_owner_gives_their_new_weight() {
        let email = tantiemes_email(TantiemesChangeAudience::Owner {
            weight: 425,
            home_url: "https://demo.commonact.fr/",
        });
        for body in [&email.text, &email.html] {
            assert!(body.contains("votre lot 12"));
            assert!(body.contains("425 tantièmes"));
            assert!(body.contains("scrutins déjà ouverts ne changent pas"));
        }
    }

    fn invitation(reminder: bool, lots: &[String]) -> OutgoingEmail {
        invitation_email(
            "alice@example.org".parse().unwrap(),
            "Résidence Démo",
            "https://demo.commonact.fr/privacy",
            &Invitation {
                first_name: "Alice",
                last_name: "Martin",
                data_controller: "Paul Président",
                tantiemes: 435,
                lots,
                join_url: "https://demo.commonact.fr/invitation/abc",
                decline_url: "https://demo.commonact.fr/invitation/abc/decline",
                reminder,
            },
        )
        .unwrap()
    }

    #[test]
    fn invitation_presents_the_tool_the_controller_and_the_owner_s_lots() {
        let email = invitation(false, &["12".to_owned(), "C1".to_owned()]);
        assert_eq!(
            email.subject,
            "Invitation : l'outil de concertation des copropriétaires de Résidence Démo"
        );
        for body in [&email.text, &email.html] {
            assert!(body.contains("Bonjour Alice Martin"));
            assert!(body.contains("Responsable : Paul Président"));
            assert!(body.contains("435 tantièmes généraux, lots 12, C1"));
            assert!(body.contains("https://demo.commonact.fr/invitation/abc/decline"));
            assert!(body.contains("https://demo.commonact.fr/privacy"));
            assert!(body.contains(DO_NOT_FORWARD));
            assert!(
                !body.contains("Outil géré bénévolement"),
                "no doubled footer"
            );
        }
    }

    #[test]
    fn reminder_says_so_in_its_subject() {
        let email = invitation(true, &["12".to_owned()]);
        assert!(email.subject.starts_with("Rappel : Invitation"));
        assert!(email.text.contains("435 tantièmes généraux, lot 12)"));
    }

    #[test]
    fn co_member_invitation_names_the_owner_and_the_shared_vote_only() {
        let email = co_member_invitation_email(
            "bob@example.org".parse().unwrap(),
            "Résidence Démo",
            "https://demo.commonact.fr/privacy",
            &CoMemberInvitation {
                owner_first_name: "Alice",
                owner_last_name: "Martin",
                accept_url: "https://demo.commonact.fr/invitation/abc",
                decline_url: "https://demo.commonact.fr/invitation/abc/decline",
            },
        )
        .unwrap();
        assert_eq!(
            email.subject,
            "Alice Martin vous invite sur Common Act (Résidence Démo)"
        );
        for body in [&email.text, &email.html] {
            assert!(body.contains("co-membre de son compte"));
            assert!(body.contains("dernier vote exprimé"));
            assert!(body.contains("https://demo.commonact.fr/invitation/abc/decline"));
            assert!(body.contains(DO_NOT_FORWARD));
            assert!(!body.contains("tantième"), "no tantièmes in email 02");
        }
    }

    fn mention() -> SubjectMention<'static> {
        SubjectMention {
            recipient_first_name: "Claire",
            author: "Alice Martin",
            date: "20/12/2026",
            title: Some("Remplacer l'interphone"),
            url: "https://demo.commonact.fr/subjects/abc",
            tags: &[],
        }
    }

    #[test]
    fn pending_subject_email_names_the_subject_and_links_to_it() {
        let email = subject_pending_email(
            "claire@example.org".parse().unwrap(),
            "Résidence Démo",
            "https://demo.commonact.fr/privacy",
            &mention(),
        )
        .unwrap();
        assert_eq!(email.subject, "À valider : « Remplacer l'interphone »");
        for body in [&email.text, &email.html] {
            assert!(body.contains("Bonjour Claire"));
            assert!(body.contains("Alice Martin a proposé un nouveau sujet le 20/12/2026"));
            assert!(body.contains("https://demo.commonact.fr/subjects/abc"));
            assert!(!body.contains(DO_NOT_FORWARD));
        }
    }

    #[test]
    fn opened_subject_email_has_a_short_variant_for_its_author() {
        let email = |for_author| {
            subject_opened_email(
                "claire@example.org".parse().unwrap(),
                "Résidence Démo",
                "https://demo.commonact.fr/privacy",
                &mention(),
                for_author,
            )
            .unwrap()
        };
        let to_members = email(false);
        assert_eq!(
            to_members.subject,
            "Nouveau sujet : « Remplacer l'interphone »"
        );
        assert!(to_members.text.contains("Proposé par Alice Martin"));
        let to_author = email(true);
        assert_eq!(
            to_author.subject,
            "Votre sujet est ouvert : « Remplacer l'interphone »"
        );
        assert!(to_author.text.contains("Votre sujet a été validé"));
    }

    #[test]
    fn reminder_says_how_long_the_subject_has_waited() {
        let email = subject_reminder_email(
            "claire@example.org".parse().unwrap(),
            "Résidence Démo",
            "https://demo.commonact.fr/privacy",
            &mention(),
            3,
            7,
        )
        .unwrap();
        assert_eq!(email.subject, "Rappel : sujet en attente depuis 3 jours");
        assert!(email.text.contains("attend une validation depuis 3 jours"));
        assert!(email.text.contains("Passé 7 jours"));
    }
}

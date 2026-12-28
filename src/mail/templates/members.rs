//! The emails about joining and taking part: login links (03), invitations (01, 02) and corrected tantièmes (16).

use askama::Template;
use lettre::message::Mailbox;

use super::{Footer, FooterKind, compose, from_cs};
use crate::mail::OutgoingEmail;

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
    compose(
        to,
        from_cs(community_name),
        vec![],
        "Votre lien de connexion à Common Act".to_owned(),
        &LoginLinkText {
            community_name,
            login_url,
            footer: &footer,
        },
        &LoginLinkHtml {
            community_name,
            login_url,
            footer: &footer,
        },
    )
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
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!("Tantièmes modifiés : lot {}", change.lot_number),
        &TantiemesChangedText {
            change,
            footer: &footer,
        },
        &TantiemesChangedHtml {
            change,
            footer: &footer,
        },
    )
}

/// What email 18 says to an owner's former address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressReplaced<'a> {
    /// The owner's first name.
    pub first_name: &'a str,
    /// The owner's last name.
    pub last_name: &'a str,
    /// The community's name.
    pub community_name: &'a str,
}

#[derive(Template)]
#[template(path = "email/address_replaced.html")]
struct AddressReplacedHtml<'a> {
    notice: &'a AddressReplaced<'a>,
    footer: &'a Footer,
}

#[derive(Template)]
#[template(path = "email/address_replaced.txt")]
struct AddressReplacedText<'a> {
    notice: &'a AddressReplaced<'a>,
    footer: &'a Footer,
}

/// Email 18 (`trmails/18-adresse-modifiee.md`): the CS replaced a signed-up
/// owner's address; sent to the former one, replies going to the CS.
///
/// # Errors
///
/// Returns the template error, if rendering fails.
pub fn address_replaced_email(
    to: Mailbox,
    reply_to: Vec<Mailbox>,
    privacy_url: &str,
    notice: &AddressReplaced<'_>,
) -> Result<OutgoingEmail, askama::Error> {
    let footer = Footer {
        kind: FooterKind::NoPersonalLinks,
        community_name: notice.community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    };
    compose(
        to,
        from_cs(notice.community_name),
        reply_to,
        format!(
            "Votre adresse e-mail a été remplacée – {}",
            notice.community_name
        ),
        &AddressReplacedText {
            notice,
            footer: &footer,
        },
        &AddressReplacedHtml {
            notice,
            footer: &footer,
        },
    )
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
    compose(
        to,
        from_cs(community_name),
        vec![],
        if invitation.reminder {
            format!("Rappel : {subject}")
        } else {
            subject
        },
        &InvitationText {
            invitation,
            footer: &footer,
        },
        &InvitationHtml {
            invitation,
            footer: &footer,
        },
    )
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
    compose(
        to,
        from_cs(community_name),
        vec![],
        format!(
            "{} {} vous invite sur Common Act ({community_name})",
            invitation.owner_first_name, invitation.owner_last_name
        ),
        &CoMemberInvitationText {
            invitation,
            footer: &footer,
        },
        &CoMemberInvitationHtml {
            invitation,
            footer: &footer,
        },
    )
}

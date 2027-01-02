//! Shared email templates: an HTML and a plain-text layout, and the common
//! footer (`trmails/README.md`). Every email extends both layouts.

use askama::Template;
use lettre::message::Mailbox;

use crate::mail::OutgoingEmail;

mod members;
mod polls;
mod subjects;
mod syndic;

pub use members::*;
pub use polls::*;
pub use subjects::*;
pub use syndic::*;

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
    /// Sent by the platform, outside any community (the test email): no
    /// community, no privacy notice to link to.
    Platform,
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

/// The sender's name of the emails the CS sends: « Conseil syndical –
/// Résidence Démo ».
fn from_cs(community_name: &str) -> String {
    format!("Conseil syndical – {community_name}")
}

/// An email from its two renderings, plain text and HTML.
fn compose(
    to: Mailbox,
    from_name: String,
    reply_to: Vec<Mailbox>,
    subject: String,
    text: &impl Template,
    html: &impl Template,
) -> Result<OutgoingEmail, askama::Error> {
    Ok(OutgoingEmail {
        to,
        from_name,
        reply_to,
        cc: Vec::new(),
        subject,
        text: text.render()?,
        html: html.render()?,
    })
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
    compose(
        to,
        "Common Act".to_owned(),
        vec![],
        "Test d'envoi — Common Act".to_owned(),
        &TestEmailText { footer },
        &TestEmailHtml { footer },
    )
}

fn members_footer(community_name: &str, privacy_url: &str) -> Footer {
    Footer {
        kind: FooterKind::NoPersonalLinks,
        community_name: community_name.to_owned(),
        privacy_url: privacy_url.to_owned(),
    }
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
    fn the_platform_footer_links_to_no_privacy_notice() {
        let email = render(FooterKind::Platform);
        assert!(!email.text.contains("/privacy"));
        assert!(!email.html.contains("/privacy"));
        assert!(email.text.contains("Common Act"));
    }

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

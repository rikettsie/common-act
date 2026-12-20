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
        from_name: "common act".to_owned(),
        reply_to: vec![],
        subject: "Test d'envoi — common act".to_owned(),
        text: TestEmailText { footer }.render()?,
        html: TestEmailHtml { footer }.render()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn footer(kind: FooterKind) -> Footer {
        Footer {
            kind,
            community_name: "Résidence Démo".to_owned(),
            privacy_url: "https://demo.commonact.fr/donnees-personnelles".to_owned(),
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
        assert!(email.text.contains("Envoyé via common act"));
        assert!(!email.text.contains("Note d'information"));
    }

    #[test]
    fn both_bodies_carry_the_community_name_and_the_privacy_link() {
        let email = render(FooterKind::NoPersonalLinks);
        for body in [&email.text, &email.html] {
            assert!(body.contains("Résidence Démo"));
            assert!(body.contains("https://demo.commonact.fr/donnees-personnelles"));
        }
    }

    #[test]
    fn html_body_loads_no_remote_resource() {
        let html = render(FooterKind::PersonalLinks).html.to_lowercase();
        for forbidden in ["<img", " src=", "<link", "<script", "url(", "@import"] {
            assert!(!html.contains(forbidden), "found {forbidden}");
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
}

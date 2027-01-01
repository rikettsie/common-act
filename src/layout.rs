//! What every page shares: the header (community name, navigation for the
//! person signed in) and the footer (version, privacy notice). Each page's
//! template extends `base.html` and carries a [`Layout`].

use crate::app::{APP_VERSION, AppState};
use crate::auth::cs_member::{CsMember, has_cs_mandate};
use crate::auth::session::CurrentUser;
use crate::domain::enums::MembershipRole;
use crate::error::AppError;
use crate::routing::CurrentCommunity;

/// Which navigation entry a page belongs to, to mark it as current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Home,
    Subjects,
    Decisions,
    Household,
    Cs,
    Lots,
    Contacts,
    Settings,
    History,
    Login,
    Other,
}

/// One link of the navigation.
#[derive(Debug, Clone)]
pub(crate) struct NavLink {
    pub(crate) href: &'static str,
    pub(crate) label: &'static str,
    pub(crate) current: bool,
}

/// The shared parts of a page.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    /// The community's name, shown in the header; `None` off a community.
    pub(crate) community_name: Option<String>,
    /// Whether the community is paused (0051): a banner says so.
    pub(crate) community_paused: bool,
    pub(crate) links: Vec<NavLink>,
    /// The signed-in member's first name.
    pub(crate) signed_in_as: Option<String>,
    /// Whether to offer the login link (a visitor on a community).
    pub(crate) offer_login: bool,
    pub(crate) stylesheet: String,
    pub(crate) htmx: String,
    pub(crate) version: &'static str,
    /// Whether the footer links to the platform's legal and privacy pages
    /// (the bare domain's own pages; not the error pages of unknown hosts).
    pub(crate) platform_links: bool,
    /// Where this instance's source code is published, if it is.
    pub(crate) source_code_url: Option<&'static str>,
}

/// The Common Act project's site, linked from every footer. Deliberately
/// not configurable: it is the project's address, part of its identity like
/// its name, not a setting of one instance; every instance links to it.
const PROJECT_URL: &str = "https://commonact.fr";

/// Where this instance's source code is published (`SOURCE_CODE_URL`), set
/// once at startup.
static SOURCE_CODE_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Sets where this instance's source code is published, shown at the
/// bottom of every page. The AGPL asks an online service to offer its
/// source code to its users. Only the first call counts.
pub(crate) fn set_source_code_url(url: String) {
    let _already_set = SOURCE_CODE_URL.set(url);
}

impl Layout {
    /// A page that belongs to no community: the bare domain, or an error.
    pub(crate) fn bare() -> Self {
        Self {
            community_name: None,
            community_paused: false,
            links: Vec::new(),
            signed_in_as: None,
            offer_login: false,
            stylesheet: stylesheet_url(),
            htmx: htmx_url(),
            version: APP_VERSION,
            platform_links: false,
            source_code_url: SOURCE_CODE_URL.get().map(String::as_str),
        }
    }

    /// One of the platform's own pages, on the bare domain.
    pub(crate) fn platform() -> Self {
        Self {
            platform_links: true,
            ..Self::bare()
        }
    }

    /// A community page seen by someone not signed in.
    pub(crate) fn visitor(community: &CurrentCommunity, section: Section) -> Self {
        Self {
            community_name: Some(community.name.clone()),
            community_paused: community.paused,
            offer_login: section != Section::Login,
            ..Self::bare()
        }
    }

    /// A community page seen by a signed-in member.
    pub(crate) fn member(
        community: &CurrentCommunity,
        user: &CurrentUser,
        is_cs: bool,
        section: Section,
    ) -> Self {
        let mut entries: Vec<(&'static str, &'static str, Section)> = Vec::new();
        entries.push(("/subjects", "Sujets", Section::Subjects));
        if user.role != MembershipRole::Syndic {
            entries.push(("/decisions", "Décisions", Section::Decisions));
            entries.push(("/household", "Mon foyer", Section::Household));
        }
        entries.push(("/cs", "Conseil syndical", Section::Cs));
        let sees_lots = is_cs || (community.lots_visible && user.role != MembershipRole::Syndic);
        if sees_lots {
            entries.push(("/lots", "Lots", Section::Lots));
        }
        if is_cs {
            entries.push(("/contacts", "Contacts", Section::Contacts));
            entries.push(("/settings", "Réglages", Section::Settings));
            entries.push(("/history", "Historique", Section::History));
        }
        Self {
            community_name: Some(community.name.clone()),
            community_paused: community.paused,
            links: entries
                .into_iter()
                .map(|(href, label, entry)| NavLink {
                    href,
                    label,
                    current: entry == section,
                })
                .collect(),
            signed_in_as: Some(user.first_name.clone()),
            ..Self::bare()
        }
    }

    /// A CS page.
    pub(crate) fn cs(cs: &CsMember, section: Section) -> Self {
        Self::member(&cs.community, &cs.user, true, section)
    }

    /// A community page for whoever is there, signed in or not.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn for_viewer(
        state: &AppState,
        community: &CurrentCommunity,
        user: Option<&CurrentUser>,
        section: Section,
    ) -> Result<Self, AppError> {
        Ok(match user {
            Some(user) => {
                let is_cs = has_cs_mandate(&state.db, community.id, user.membership_id)
                    .await
                    .map_err(AppError::internal)?;
                Self::member(community, user, is_cs, section)
            }
            None => Self::visitor(community, section),
        })
    }

    /// The Common Act project's site, for the footer.
    pub(crate) fn project_url(&self) -> &'static str {
        PROJECT_URL
    }

    /// The title's last part: the community, or the platform.
    pub(crate) fn site_name(&self) -> &str {
        self.community_name.as_deref().unwrap_or("Common Act")
    }

    /// Where this release serves the static file `path`, e.g. `brand/logo.svg`.
    pub(crate) fn asset(&self, path: &str) -> String {
        format!("/static/{APP_VERSION}/{path}")
    }
}

/// Where this release's stylesheet is served.
pub(crate) fn stylesheet_url() -> String {
    format!("/static/{APP_VERSION}/app.css")
}

/// Where this release's htmx is served.
pub(crate) fn htmx_url() -> String {
    format!("/static/{APP_VERSION}/js/htmx.min.js")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::subdomain::Subdomain;

    fn community() -> CurrentCommunity {
        CurrentCommunity {
            id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
            subdomain: Subdomain::from_host_label("demo").unwrap(),
            name: "Résidence Démo".to_owned(),
            paused: false,
            lots_visible: false,
        }
    }

    fn user(role: MembershipRole) -> CurrentUser {
        CurrentUser {
            user_id: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
            membership_id: "0193f6a2-7b1c-7d3e-8f40-aaaaaaaaaaaa".parse().unwrap(),
            role,
            first_name: "Alice".to_owned(),
        }
    }

    fn labels(layout: &Layout) -> Vec<&str> {
        layout.links.iter().map(|link| link.label).collect()
    }

    #[test]
    fn an_owner_sees_their_household_and_the_cs() {
        let layout = Layout::member(
            &community(),
            &user(MembershipRole::Owner),
            false,
            Section::Cs,
        );
        assert_eq!(
            labels(&layout),
            ["Sujets", "Décisions", "Mon foyer", "Conseil syndical"]
        );
        assert!(layout.links[3].current);
    }

    #[test]
    fn a_cs_member_also_sees_the_cs_pages() {
        let layout = Layout::member(
            &community(),
            &user(MembershipRole::Owner),
            true,
            Section::Lots,
        );
        assert_eq!(
            labels(&layout),
            [
                "Sujets",
                "Décisions",
                "Mon foyer",
                "Conseil syndical",
                "Lots",
                "Contacts",
                "Réglages",
                "Historique"
            ]
        );
    }

    #[test]
    fn the_syndic_sees_subjects_but_has_no_household() {
        let layout = Layout::member(
            &community(),
            &user(MembershipRole::Syndic),
            false,
            Section::Home,
        );
        assert_eq!(labels(&layout), ["Sujets", "Conseil syndical"]);
    }

    #[test]
    fn a_visitor_is_offered_the_login_except_on_the_login_pages() {
        assert!(Layout::visitor(&community(), Section::Home).offer_login);
        assert!(!Layout::visitor(&community(), Section::Login).offer_login);
        assert!(
            Layout::visitor(&community(), Section::Home)
                .links
                .is_empty()
        );
    }
}

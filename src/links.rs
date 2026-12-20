//! Absolute links to a community's pages, as put in emails.

use crate::config::{BaseDomain, Config, PublicScheme};
use crate::domain::subdomain::Subdomain;

/// Builds absolute URLs such as `https://tilleuls.commonact.fr/connexion`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Links {
    scheme: PublicScheme,
    base_domain: BaseDomain,
    port: Option<u16>,
}

impl Links {
    /// Link settings from the configuration.
    pub fn from_config(config: &Config) -> Self {
        Self {
            scheme: config.public_scheme,
            base_domain: config.base_domain.clone(),
            port: config.public_port,
        }
    }

    /// The URL of `path` (starting with `/`) on the community's subdomain.
    pub fn community_url(&self, subdomain: &Subdomain, path: &str) -> String {
        let port = self.port.map(|port| format!(":{port}")).unwrap_or_default();
        format!(
            "{}://{}.{}{port}{path}",
            self.scheme.as_str(),
            subdomain,
            self.base_domain.as_str()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(scheme: PublicScheme, domain: &str, port: Option<u16>) -> Links {
        Links {
            scheme,
            base_domain: BaseDomain::parse(domain).unwrap(),
            port,
        }
    }

    #[test]
    fn production_link_has_no_port() {
        let subdomain = Subdomain::parse("tilleuls").unwrap();
        assert_eq!(
            links(PublicScheme::Https, "commonact.fr", None)
                .community_url(&subdomain, "/connexion"),
            "https://tilleuls.commonact.fr/connexion"
        );
    }

    #[test]
    fn development_link_keeps_the_proxy_port() {
        let subdomain = Subdomain::parse("demo").unwrap();
        assert_eq!(
            links(PublicScheme::Https, "localhost", Some(8443)).community_url(&subdomain, "/"),
            "https://demo.localhost:8443/"
        );
    }
}

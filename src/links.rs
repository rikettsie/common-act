//! Absolute links to a community's pages, as put in emails.

use crate::config::{BaseDomain, Config, PublicScheme};
use crate::domain::subdomain::Subdomain;

/// Builds absolute URLs such as `https://tilleuls.commonact.fr/login`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Links {
    scheme: PublicScheme,
    base_domain: BaseDomain,
    port: Option<u16>,
}

impl Links {
    /// Links over HTTPS on `base_domain`, without a port: production's.
    pub fn https(base_domain: BaseDomain) -> Self {
        Self {
            scheme: PublicScheme::Https,
            base_domain,
            port: None,
        }
    }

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

/// `text` percent-encoded for a URL query value or an RFC 6266 file name:
/// every byte but the unreserved characters of RFC 3986 becomes `%XX`.
pub(crate) fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_unreserved_characters_stay_as_they_are() {
        assert_eq!(super::percent_encode("a-b.c_d~e"), "a-b.c_d~e");
        assert_eq!(
            super::percent_encode("été & co/1"),
            "%C3%A9t%C3%A9%20%26%20co%2F1"
        );
    }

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
            links(PublicScheme::Https, "commonact.fr", None).community_url(&subdomain, "/login"),
            "https://tilleuls.commonact.fr/login"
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

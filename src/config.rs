//! Application configuration, read from environment variables at startup.

use std::net::SocketAddr;

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
const DEFAULT_DATABASE_MAX_CONNECTIONS: u32 = 10;
const DEFAULT_BASE_DOMAIN: &str = "localhost";
const DEFAULT_JOB_WORKERS: usize = 2;
const DEFAULT_SMTP_URL: &str = "smtp://localhost:1025";
const DEFAULT_MAIL_FROM_ADDRESS: &str = "notifications@localhost";
const DEFAULT_ATTACHMENTS_DIR: &str = "data/attachments";

/// Validated application configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Address the HTTP server listens on (`BIND_ADDR`).
    pub bind_addr: SocketAddr,
    /// Log output format (`LOG_FORMAT`).
    pub log_format: LogFormat,
    /// PostgreSQL connection string (`DATABASE_URL`, required).
    pub database_url: DatabaseUrl,
    /// Size of the connection pool (`DATABASE_MAX_CONNECTIONS`).
    pub database_max_connections: u32,
    /// Domain under which communities are served (`BASE_DOMAIN`).
    pub base_domain: BaseDomain,
    /// Number of background job workers (`JOB_WORKERS`).
    pub job_workers: usize,
    /// SMTP server used to send email (`SMTP_URL`; Mailpit by default).
    pub smtp_url: SmtpUrl,
    /// Sender address of every email (`MAIL_FROM_ADDRESS`).
    pub mail_from_address: lettre::Address,
    /// Scheme of the links sent by email (`PUBLIC_SCHEME`, default `https`).
    pub public_scheme: PublicScheme,
    /// Port of the links sent by email, if not the scheme's default (`PUBLIC_PORT`).
    pub public_port: Option<u16>,
    /// Directory of the attachment files, never served directly
    /// (`ATTACHMENTS_DIR`, default `data/attachments`).
    pub attachments_dir: std::path::PathBuf,
    /// Who gets the operator's alerts (0039); without it, alerts are only
    /// logged.
    pub alert_to: Option<lettre::Address>,
    /// The sender of alerts; the application's sender by default.
    pub alert_from: Option<lettre::Address>,
    /// A separate SMTP server for alerts; the application's by default.
    pub alert_smtp_url: Option<SmtpUrl>,
    /// Who gets the feedback messages (0045); `alert_to` by default.
    pub feedback_to: Option<lettre::Address>,
    /// Where this instance's source code is published, shown at the bottom
    /// of every page; nothing is shown without it.
    pub source_code_url: Option<String>,
    /// Whether to send to the domains reserved for testing (`.test`…):
    /// `true` in development only, where Mailpit catches everything.
    pub deliver_to_test_domains: bool,
}

/// The scheme of absolute links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicScheme {
    /// `https`, always in production.
    Https,
    /// `http`, only to run the app directly on a development machine.
    Http,
}

impl PublicScheme {
    /// The scheme as written in a URL.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Https => "https",
            Self::Http => "http",
        }
    }
}

/// An SMTP connection string such as `smtps://user:password@host:465`. It
/// usually contains a password, so its `Debug` output is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct SmtpUrl(String);

impl SmtpUrl {
    /// The connection string itself. Never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SmtpUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SmtpUrl(<redacted>)")
    }
}

/// The domain under which every community has its subdomain, such as
/// `commonact.fr` (`tilleuls.commonact.fr`) or `localhost` in development.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseDomain(String);

impl BaseDomain {
    /// Validates a domain name: lowercase ASCII labels of letters, digits and
    /// inner hyphens, separated by dots.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Invalid`] if the domain is malformed.
    pub fn parse(domain: &str) -> Result<Self, ConfigError> {
        let valid_label = |label: &str| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        };
        if domain.len() <= 253 && domain.split('.').all(valid_label) {
            Ok(Self(domain.to_owned()))
        } else {
            Err(ConfigError::Invalid {
                name: "BASE_DOMAIN",
                expected: "a lowercase domain name, such as commonact.fr or localhost",
            })
        }
    }

    /// The domain as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A PostgreSQL connection string. It usually contains a password, so its
/// `Debug` output is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct DatabaseUrl(String);

impl DatabaseUrl {
    /// The connection string itself. Never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for DatabaseUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DatabaseUrl(<redacted>)")
    }
}

/// How log lines are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Human-readable lines, for development.
    Pretty,
    /// One JSON object per line, for production.
    Json,
}

/// A configuration variable is missing or invalid.
///
/// The offending value is never included: some variables hold secrets.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    /// A required variable is not set.
    #[error("environment variable {name} is required but not set")]
    Missing {
        /// Name of the variable.
        name: &'static str,
    },
    /// A variable is set to a value that cannot be used.
    #[error("environment variable {name} is invalid: {expected}")]
    Invalid {
        /// Name of the variable.
        name: &'static str,
        /// What a valid value looks like.
        expected: &'static str,
    },
}

impl Config {
    /// Reads the configuration from the process environment.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming the first missing or invalid variable.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the configuration through `lookup`, which returns a variable's
    /// value by name. Lets tests supply variables without touching the
    /// process environment.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming the first missing or invalid variable.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let bind_addr = lookup("BIND_ADDR")
            .unwrap_or_else(|| DEFAULT_BIND_ADDR.to_owned())
            .parse()
            .map_err(|_| ConfigError::Invalid {
                name: "BIND_ADDR",
                expected: "an IP address and port, such as 127.0.0.1:8080",
            })?;

        let log_format = match lookup("LOG_FORMAT").as_deref() {
            None | Some("pretty") => LogFormat::Pretty,
            Some("json") => LogFormat::Json,
            Some(_) => {
                return Err(ConfigError::Invalid {
                    name: "LOG_FORMAT",
                    expected: "either \"pretty\" or \"json\"",
                });
            }
        };

        let database_url = lookup("DATABASE_URL")
            .filter(|url| !url.trim().is_empty())
            .map(DatabaseUrl)
            .ok_or(ConfigError::Missing {
                name: "DATABASE_URL",
            })?;

        let database_max_connections = match lookup("DATABASE_MAX_CONNECTIONS") {
            None => DEFAULT_DATABASE_MAX_CONNECTIONS,
            Some(value) => {
                value
                    .parse()
                    .ok()
                    .filter(|&n: &u32| n >= 1)
                    .ok_or(ConfigError::Invalid {
                        name: "DATABASE_MAX_CONNECTIONS",
                        expected: "a positive integer",
                    })?
            }
        };

        let base_domain = BaseDomain::parse(
            lookup("BASE_DOMAIN")
                .as_deref()
                .unwrap_or(DEFAULT_BASE_DOMAIN),
        )?;

        let job_workers = match lookup("JOB_WORKERS") {
            None => DEFAULT_JOB_WORKERS,
            Some(value) => {
                value
                    .parse()
                    .ok()
                    .filter(|&n: &usize| n >= 1)
                    .ok_or(ConfigError::Invalid {
                        name: "JOB_WORKERS",
                        expected: "a positive integer",
                    })?
            }
        };

        let smtp_url = SmtpUrl(lookup("SMTP_URL").unwrap_or_else(|| DEFAULT_SMTP_URL.to_owned()));
        if !(smtp_url.0.starts_with("smtp://") || smtp_url.0.starts_with("smtps://")) {
            return Err(ConfigError::Invalid {
                name: "SMTP_URL",
                expected: "an smtp:// or smtps:// URL",
            });
        }

        let mail_from_address = lookup("MAIL_FROM_ADDRESS")
            .as_deref()
            .unwrap_or(DEFAULT_MAIL_FROM_ADDRESS)
            .parse()
            .map_err(|_| ConfigError::Invalid {
                name: "MAIL_FROM_ADDRESS",
                expected: "an email address, such as notifications@commonact.fr",
            })?;

        let public_scheme = match lookup("PUBLIC_SCHEME").as_deref() {
            None | Some("https") => PublicScheme::Https,
            Some("http") => PublicScheme::Http,
            Some(_) => {
                return Err(ConfigError::Invalid {
                    name: "PUBLIC_SCHEME",
                    expected: "either \"https\" or \"http\"",
                });
            }
        };

        let public_port = lookup("PUBLIC_PORT")
            .map(|value| {
                value
                    .parse()
                    .ok()
                    .filter(|&port: &u16| port > 0)
                    .ok_or(ConfigError::Invalid {
                        name: "PUBLIC_PORT",
                        expected: "a port number between 1 and 65535",
                    })
            })
            .transpose()?;

        let optional_address = |name: &'static str| {
            lookup(name)
                .filter(|value| !value.trim().is_empty())
                .map(|value| {
                    value.trim().parse().map_err(|_| ConfigError::Invalid {
                        name,
                        expected: "an email address",
                    })
                })
                .transpose()
        };
        let alert_to = optional_address("ALERT_TO")?;
        let alert_from = optional_address("ALERT_FROM")?;
        let feedback_to = optional_address("FEEDBACK_TO")?;
        let deliver_to_test_domains =
            match lookup("DELIVER_TO_TEST_DOMAINS").as_deref().map(str::trim) {
                None | Some("" | "false") => false,
                Some("true") => true,
                Some(_) => {
                    return Err(ConfigError::Invalid {
                        name: "DELIVER_TO_TEST_DOMAINS",
                        expected: "either \"true\" or \"false\"",
                    });
                }
            };
        let source_code_url = lookup("SOURCE_CODE_URL")
            .map(|url| url.trim().to_owned())
            .filter(|url| !url.is_empty())
            .map(|url| {
                if url.starts_with("https://") && !url.contains(['"', '<', '>', ' ']) {
                    Ok(url)
                } else {
                    Err(ConfigError::Invalid {
                        name: "SOURCE_CODE_URL",
                        expected: "an https:// URL",
                    })
                }
            })
            .transpose()?;
        let alert_smtp_url = lookup("ALERT_SMTP_URL")
            .filter(|url| !url.trim().is_empty())
            .map(|url| {
                if url.starts_with("smtp://") || url.starts_with("smtps://") {
                    Ok(SmtpUrl(url))
                } else {
                    Err(ConfigError::Invalid {
                        name: "ALERT_SMTP_URL",
                        expected: "an smtp:// or smtps:// URL",
                    })
                }
            })
            .transpose()?;

        Ok(Self {
            bind_addr,
            log_format,
            database_url,
            database_max_connections,
            base_domain,
            job_workers,
            smtp_url,
            mail_from_address,
            public_scheme,
            public_port,
            attachments_dir: lookup("ATTACHMENTS_DIR")
                .filter(|dir| !dir.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_ATTACHMENTS_DIR.to_owned())
                .into(),
            alert_to,
            alert_from,
            alert_smtp_url,
            feedback_to,
            source_code_url,
            deliver_to_test_domains,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const TEST_DATABASE_URL: &str = "postgres://user:s3cr3t@localhost/test";

    /// Builds a config from `vars`, with a valid `DATABASE_URL` unless overridden.
    fn config_from(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let mut map: HashMap<String, String> =
            HashMap::from([("DATABASE_URL".to_owned(), TEST_DATABASE_URL.to_owned())]);
        map.extend(vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        Config::from_lookup(|name| map.get(name).cloned())
    }

    #[test]
    fn defaults_apply_when_optional_variables_are_unset() {
        let config = config_from(&[]).unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(config.log_format, LogFormat::Pretty);
        assert_eq!(config.database_max_connections, 10);
        assert_eq!(config.base_domain.as_str(), "localhost");
        assert_eq!(config.job_workers, 2);
        assert_eq!(config.smtp_url.expose(), "smtp://localhost:1025");
        assert_eq!(
            config.mail_from_address.to_string(),
            "notifications@localhost"
        );
        assert_eq!(config.public_scheme, PublicScheme::Https);
        assert_eq!(config.public_port, None);
    }

    #[test]
    fn variables_override_defaults() {
        let config = config_from(&[("BIND_ADDR", "0.0.0.0:3000"), ("LOG_FORMAT", "json")]).unwrap();
        assert_eq!(config.bind_addr, "0.0.0.0:3000".parse().unwrap());
        assert_eq!(config.log_format, LogFormat::Json);
    }

    #[test]
    fn invalid_bind_addr_is_rejected_with_its_name() {
        let error = config_from(&[("BIND_ADDR", "not-an-address")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "BIND_ADDR",
                ..
            }
        ));
    }

    #[test]
    fn invalid_log_format_is_rejected_with_its_name() {
        let error = config_from(&[("LOG_FORMAT", "xml")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "LOG_FORMAT",
                ..
            }
        ));
    }

    #[test]
    fn error_message_never_contains_the_value() {
        let secret_like = "s3cr3t-value";
        let error = config_from(&[("BIND_ADDR", secret_like)]).unwrap_err();
        assert!(!error.to_string().contains(secret_like));
    }

    #[test]
    fn missing_database_url_is_reported() {
        let error = Config::from_lookup(|_| None).unwrap_err();
        assert_eq!(
            error,
            ConfigError::Missing {
                name: "DATABASE_URL"
            }
        );
    }

    #[test]
    fn zero_max_connections_is_rejected() {
        let error = config_from(&[("DATABASE_MAX_CONNECTIONS", "0")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "DATABASE_MAX_CONNECTIONS",
                ..
            }
        ));
    }

    #[test]
    fn debug_output_never_shows_the_database_password() {
        let config = config_from(&[]).unwrap();
        assert!(!format!("{config:?}").contains("s3cr3t"));
    }

    #[test]
    fn base_domain_can_be_configured() {
        let config = config_from(&[("BASE_DOMAIN", "commonact.fr")]).unwrap();
        assert_eq!(config.base_domain.as_str(), "commonact.fr");
    }

    #[test]
    fn malformed_base_domains_are_rejected() {
        for domain in [
            "CommonAct.fr",
            ".commonact.fr",
            "commonact..fr",
            "-x.fr",
            "common act.fr",
            "",
        ] {
            assert!(
                matches!(
                    config_from(&[("BASE_DOMAIN", domain)]),
                    Err(ConfigError::Invalid {
                        name: "BASE_DOMAIN",
                        ..
                    })
                ),
                "{domain:?} should be rejected"
            );
        }
    }

    #[test]
    fn zero_job_workers_is_rejected() {
        let error = config_from(&[("JOB_WORKERS", "0")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "JOB_WORKERS",
                ..
            }
        ));
    }

    #[test]
    fn smtp_url_must_use_an_smtp_scheme() {
        let error = config_from(&[("SMTP_URL", "http://mail.example.org")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "SMTP_URL",
                ..
            }
        ));
    }

    #[test]
    fn malformed_sender_address_is_rejected() {
        let error = config_from(&[("MAIL_FROM_ADDRESS", "not an address")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "MAIL_FROM_ADDRESS",
                ..
            }
        ));
    }

    #[test]
    fn debug_output_never_shows_the_smtp_password() {
        let config =
            config_from(&[("SMTP_URL", "smtps://user:s3cr3t@smtp.example.org:465")]).unwrap();
        assert!(!format!("{config:?}").contains("s3cr3t"));
    }

    #[test]
    fn public_scheme_and_port_can_be_configured() {
        let config = config_from(&[("PUBLIC_SCHEME", "http"), ("PUBLIC_PORT", "8080")]).unwrap();
        assert_eq!(config.public_scheme, PublicScheme::Http);
        assert_eq!(config.public_port, Some(8080));
    }

    #[test]
    fn invalid_public_port_is_rejected() {
        let error = config_from(&[("PUBLIC_PORT", "0")]).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "PUBLIC_PORT",
                ..
            }
        ));
    }

    #[test]
    fn alerts_are_off_unless_configured_and_empty_values_count_as_unset() {
        let config = config_from(&[("ALERT_TO", ""), ("ALERT_SMTP_URL", " ")]).unwrap();
        assert_eq!(config.alert_to, None);
        assert_eq!(config.alert_from, None);
        assert!(config.alert_smtp_url.is_none());
    }

    #[test]
    fn alert_settings_are_read() {
        let config = config_from(&[
            ("ALERT_TO", "ops@example.org"),
            ("ALERT_FROM", "alerts@example.org"),
            ("ALERT_SMTP_URL", "smtps://user:secret@smtp.example.org:465"),
        ])
        .unwrap();
        assert_eq!(config.alert_to, Some("ops@example.org".parse().unwrap()));
        assert_eq!(
            config.alert_from,
            Some("alerts@example.org".parse().unwrap())
        );
        assert!(config.alert_smtp_url.is_some());
    }

    #[test]
    fn invalid_alert_settings_are_rejected() {
        for (name, value) in [
            ("ALERT_TO", "not an address"),
            ("ALERT_SMTP_URL", "https://x"),
        ] {
            let error = config_from(&[(name, value)]).unwrap_err();
            assert!(
                matches!(error, ConfigError::Invalid { name: n, .. } if n == name),
                "{name}"
            );
        }
    }
}

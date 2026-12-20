//! Application configuration, read from environment variables at startup.

use std::net::SocketAddr;

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";

/// Validated application configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Address the HTTP server listens on (`BIND_ADDR`).
    pub bind_addr: SocketAddr,
    /// Log output format (`LOG_FORMAT`).
    pub log_format: LogFormat,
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

        Ok(Self {
            bind_addr,
            log_format,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config_from(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_lookup(|name| vars.get(name).cloned())
    }

    #[test]
    fn defaults_apply_when_no_variable_is_set() {
        let config = config_from(&[]).unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(config.log_format, LogFormat::Pretty);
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
}

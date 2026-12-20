//! Secret tokens, as sent in emailed links and session cookies. Only their
//! SHA-256 hash is ever stored (`tokens.token_hash`, `sessions.id_hash`).

use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};

/// Random bytes per token: 256 bits.
const TOKEN_BYTES: usize = 32;
/// Length of a token's text form (two hexadecimal digits per byte).
const TOKEN_TEXT_LENGTH: usize = TOKEN_BYTES * 2;

/// A secret token, in its text form (lowercase hexadecimal). Its `Debug`
/// output is redacted so it can never end up in a log by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretToken(String);

/// The SHA-256 hash of a [`SecretToken`]: what the database stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenHash([u8; 32]);

/// The operating system's random generator failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system random generator is unavailable")]
pub struct RandomUnavailable;

impl SecretToken {
    /// Draws a new token from the system's cryptographic random generator.
    ///
    /// # Errors
    ///
    /// Returns [`RandomUnavailable`] if the generator fails.
    pub fn generate() -> Result<Self, RandomUnavailable> {
        let mut bytes = [0_u8; TOKEN_BYTES];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| RandomUnavailable)?;
        Ok(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }

    /// Reads a token from a URL or a cookie. Anything but 64 lowercase
    /// hexadecimal digits is refused.
    pub fn parse(text: &str) -> Option<Self> {
        let well_formed = text.len() == TOKEN_TEXT_LENGTH
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        well_formed.then(|| Self(text.to_owned()))
    }

    /// The token's text, to put in a link or a cookie. Never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The hash to store or look up.
    pub fn hash(&self) -> TokenHash {
        let hashed = digest(&SHA256, self.0.as_bytes());
        let mut bytes = [0_u8; 32];
        bytes.copy_from_slice(hashed.as_ref());
        TokenHash(bytes)
    }
}

impl std::fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretToken(<redacted>)")
    }
}

impl TokenHash {
    /// The hash as bytes, for the `bytea` columns.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_token_is_64_lowercase_hex_digits() {
        let token = SecretToken::generate().unwrap();
        assert_eq!(SecretToken::parse(token.expose()), Some(token));
    }

    #[test]
    fn two_generated_tokens_differ() {
        assert_ne!(
            SecretToken::generate().unwrap(),
            SecretToken::generate().unwrap()
        );
    }

    #[test]
    fn malformed_tokens_are_refused() {
        let valid = "a".repeat(64);
        for text in [
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
            format!("{}/", &valid[..63]),
            String::new(),
        ] {
            assert_eq!(SecretToken::parse(&text), None, "{text:?}");
        }
    }

    #[test]
    fn hash_is_stable_and_differs_between_tokens() {
        let a = SecretToken::parse(&"a".repeat(64)).unwrap();
        let b = SecretToken::parse(&"b".repeat(64)).unwrap();
        assert_eq!(a.hash(), a.hash());
        assert_ne!(a.hash(), b.hash());
        assert_eq!(a.hash().as_bytes().len(), 32);
    }

    #[test]
    fn debug_output_never_shows_the_token() {
        let token = SecretToken::parse(&"c".repeat(64)).unwrap();
        assert!(!format!("{token:?}").contains("ccc"));
    }
}

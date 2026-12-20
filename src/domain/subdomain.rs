//! Community subdomains (`<subdomain>.commonact.fr`), normalized and
//! simplified as described in decisions.md.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Longest subdomain allowed by DNS.
const MAX_LENGTH: usize = 63;

/// Names that would clash with the platform's own hosts. Must stay identical
/// to the `communities_subdomain_not_reserved` constraint (checked by a test).
pub(crate) const RESERVED: [&str; 13] = [
    "www", "app", "admin", "api", "mail", "smtp", "static", "assets", "status", "docs", "help",
    "support", "blog",
];

/// Generic words dropped when suggesting a subdomain from a community name.
const GENERIC_WORDS: [&str; 16] = [
    "residence",
    "copropriete",
    "immeuble",
    "syndicat",
    "batiment",
    "le",
    "la",
    "les",
    "l",
    "de",
    "du",
    "des",
    "d",
    "et",
    "au",
    "aux",
];

/// A valid community subdomain: lowercase ASCII letters, digits and single
/// inner hyphens, at most 63 characters, never a reserved name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, sqlx::Type)]
#[sqlx(transparent)]
pub struct Subdomain(String);

/// Why a text cannot become a subdomain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubdomainError {
    /// Nothing usable is left after normalization.
    #[error("the subdomain would be empty")]
    Empty,
    /// The normalized subdomain is longer than 63 characters.
    #[error("the subdomain is longer than {MAX_LENGTH} characters")]
    TooLong,
    /// The subdomain is reserved for the platform.
    #[error("this subdomain is reserved")]
    Reserved,
    /// The text would only become a subdomain after normalization.
    #[error("the text is not already a normalized subdomain")]
    NotCanonical,
}

impl Subdomain {
    /// Normalizes an edited subdomain (normalization only, no simplification).
    ///
    /// # Errors
    ///
    /// Returns [`SubdomainError`] if the result is empty, too long or reserved.
    pub fn parse(input: &str) -> Result<Self, SubdomainError> {
        let normalized = tokens(input).join("-");
        if normalized.len() > MAX_LENGTH {
            return Err(SubdomainError::TooLong);
        }
        Self::validated(normalized)
    }

    /// Suggests a subdomain from a community name: normalization, then
    /// generic words dropped (unless nothing would be left). A suggestion
    /// longer than 63 characters is shortened between two words.
    ///
    /// # Errors
    ///
    /// Returns [`SubdomainError`] if the result is empty or reserved.
    pub fn suggest(name: &str) -> Result<Self, SubdomainError> {
        let all = tokens(name);
        let meaningful: Vec<&str> = all
            .iter()
            .map(String::as_str)
            .filter(|token| !GENERIC_WORDS.contains(token))
            .collect();
        let chosen: Vec<&str> = if meaningful.is_empty() {
            all.iter().map(String::as_str).collect()
        } else {
            meaningful
        };
        Self::validated(shorten(&chosen))
    }

    /// Accepts a host label only if it is already a valid subdomain,
    /// unchanged. Unlike [`Subdomain::parse`], nothing is normalized: a
    /// request for `ti_lleuls` must never reach the community `ti-lleuls`.
    ///
    /// # Errors
    ///
    /// Returns [`SubdomainError::NotCanonical`] if the label differs from its
    /// normalized form, or the error of [`Subdomain::parse`].
    pub fn from_host_label(label: &str) -> Result<Self, SubdomainError> {
        let parsed = Self::parse(label)?;
        if parsed.0 == label {
            Ok(parsed)
        } else {
            Err(SubdomainError::NotCanonical)
        }
    }

    /// The subdomain as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validated(normalized: String) -> Result<Self, SubdomainError> {
        if normalized.is_empty() {
            Err(SubdomainError::Empty)
        } else if RESERVED.contains(&normalized.as_str()) {
            Err(SubdomainError::Reserved)
        } else {
            Ok(Self(normalized))
        }
    }
}

impl std::fmt::Display for Subdomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lowercases, removes accents, expands ligatures, and splits on every
/// character that is not an ASCII letter or digit.
fn tokens(input: &str) -> Vec<String> {
    let ascii: String = input
        .to_lowercase()
        .replace('œ', "oe")
        .replace('æ', "ae")
        .replace('ß', "ss")
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect();
    ascii
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Joins tokens with hyphens, keeping as many whole tokens as fit in 63
/// characters (a single overlong token is cut).
fn shorten(tokens: &[&str]) -> String {
    let mut result = String::new();
    for token in tokens {
        let separator = usize::from(!result.is_empty());
        if result.len() + separator + token.len() > MAX_LENGTH {
            if result.is_empty() {
                result.push_str(&token[..MAX_LENGTH]);
            }
            break;
        }
        if separator == 1 {
            result.push('-');
        }
        result.push_str(token);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use sqlx::PgPool;

    /// The format the database accepts (`communities_subdomain_format`).
    fn is_valid_label(label: &str) -> bool {
        let bytes = label.as_bytes();
        !label.is_empty()
            && label.len() <= MAX_LENGTH
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            && bytes.first() != Some(&b'-')
            && bytes.last() != Some(&b'-')
            && !label.contains("--")
    }

    #[test]
    fn decisions_examples_are_suggested_as_documented() {
        let cases = [
            ("Résidence Les Tilleuls", "tilleuls"),
            ("L'Orée du Bois", "oree-bois"),
            ("Copropriété du 12 rue Saint-Éloi", "12-rue-saint-eloi"),
            ("Les Jardins d'Œillets", "jardins-oeillets"),
        ];
        for (name, expected) in cases {
            assert_eq!(
                Subdomain::suggest(name).unwrap().as_str(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn name_made_only_of_generic_words_keeps_them() {
        assert_eq!(
            Subdomain::suggest("La Résidence").unwrap().as_str(),
            "la-residence"
        );
    }

    #[test]
    fn parse_normalizes_without_dropping_words() {
        assert_eq!(
            Subdomain::parse("Résidence Les Tilleuls").unwrap().as_str(),
            "residence-les-tilleuls"
        );
    }

    #[test]
    fn reserved_name_is_refused() {
        assert_eq!(Subdomain::parse("Admin"), Err(SubdomainError::Reserved));
    }

    #[test]
    fn text_without_letters_or_digits_is_empty() {
        assert_eq!(Subdomain::parse("« — »"), Err(SubdomainError::Empty));
    }

    #[test]
    fn parse_refuses_rather_than_truncates_a_long_name() {
        let long = "a".repeat(64);
        assert_eq!(Subdomain::parse(&long), Err(SubdomainError::TooLong));
    }

    #[test]
    fn suggest_shortens_a_long_name_between_words() {
        let name = "Résidence Les Grands Jardins Fleuris du Vieux Moulin Ensoleillé sur la Colline Verdoyante";
        assert_eq!(
            Subdomain::suggest(name).unwrap().as_str(),
            "grands-jardins-fleuris-vieux-moulin-ensoleille-sur-colline"
        );
    }

    #[test]
    fn suggest_cuts_a_single_word_longer_than_the_limit() {
        let word = "a".repeat(70);
        assert_eq!(Subdomain::suggest(&word).unwrap().as_str(), "a".repeat(63));
    }

    #[test]
    fn parse_accepts_exactly_63_characters() {
        let longest = "a".repeat(63);
        assert_eq!(Subdomain::parse(&longest).unwrap().as_str(), longest);
    }

    #[test]
    fn suggest_reports_a_reserved_name() {
        assert_eq!(
            Subdomain::suggest("Résidence Admin"),
            Err(SubdomainError::Reserved)
        );
    }

    #[test]
    fn eszett_is_expanded() {
        assert_eq!(
            Subdomain::parse("Großes Haus").unwrap().as_str(),
            "grosses-haus"
        );
    }

    #[test]
    fn host_label_must_already_be_normalized() {
        assert_eq!(
            Subdomain::from_host_label("tilleuls").unwrap().as_str(),
            "tilleuls"
        );
        for label in ["ti_lleuls", "Tilleuls", "tilleuls-", "élan"] {
            assert_eq!(
                Subdomain::from_host_label(label),
                Err(SubdomainError::NotCanonical),
                "{label}"
            );
        }
    }

    #[test]
    fn reserved_host_label_is_refused() {
        assert_eq!(
            Subdomain::from_host_label("www"),
            Err(SubdomainError::Reserved)
        );
    }

    #[test]
    fn subdomain_displays_as_its_text() {
        let subdomain = Subdomain::parse("tilleuls").unwrap();
        assert_eq!(subdomain.to_string(), subdomain.as_str());
    }

    proptest! {
        #[test]
        fn parsed_subdomain_is_always_a_valid_label(input in "\\PC{0,80}") {
            if let Ok(subdomain) = Subdomain::parse(&input) {
                prop_assert!(is_valid_label(subdomain.as_str()), "{:?}", subdomain);
                prop_assert!(!RESERVED.contains(&subdomain.as_str()));
            }
        }

        #[test]
        fn suggested_subdomain_is_always_a_valid_label(input in "\\PC{0,120}") {
            if let Ok(subdomain) = Subdomain::suggest(&input) {
                prop_assert!(is_valid_label(subdomain.as_str()), "{:?}", subdomain);
                prop_assert!(!RESERVED.contains(&subdomain.as_str()));
            }
        }

        #[test]
        fn suggestion_survives_parsing_unchanged(input in "\\PC{0,120}") {
            if let Ok(suggested) = Subdomain::suggest(&input) {
                prop_assert_eq!(Subdomain::parse(suggested.as_str()), Ok(suggested));
            }
        }

        #[test]
        fn parsing_is_idempotent(input in "\\PC{0,80}") {
            if let Ok(once) = Subdomain::parse(&input) {
                prop_assert_eq!(Subdomain::parse(once.as_str()), Ok(once));
            }
        }
    }

    #[sqlx::test]
    async fn reserved_list_matches_the_database_constraint(db: PgPool) {
        let definition: String = sqlx::query_scalar(
            "select pg_get_constraintdef(oid) from pg_constraint
             where conname = 'communities_subdomain_not_reserved'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        let mut in_database: Vec<&str> = definition.split('\'').skip(1).step_by(2).collect();
        in_database.sort_unstable();
        let mut in_rust = RESERVED.to_vec();
        in_rust.sort_unstable();
        assert_eq!(in_rust, in_database);
    }
}

//! The rules for a lot's fields and an owner's identity, shared by the CSV
//! import and the forms. Each returns the French message shown to the CS.

use lettre::Address;

use crate::domain::tantiemes::Tantiemes;

const MAX_NUMBER_CHARS: usize = 20;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_NAME_CHARS: usize = 100;

/// A lot number: 1 to 20 characters, as written.
pub(crate) fn lot_number(text: &str) -> Result<String, String> {
    let number = text.trim();
    if number.is_empty() {
        return Err("Numéro de lot manquant.".to_owned());
    }
    if number.chars().count() > MAX_NUMBER_CHARS {
        return Err(format!(
            "Numéro de lot trop long ({MAX_NUMBER_CHARS} caractères au plus)."
        ));
    }
    Ok(number.to_owned())
}

/// An optional description (appartement, cave…).
pub(crate) fn description(text: &str) -> Result<Option<String>, String> {
    let description = text.trim();
    if description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "Description trop longue ({MAX_DESCRIPTION_CHARS} caractères au plus)."
        ));
    }
    Ok((!description.is_empty()).then(|| description.to_owned()))
}

/// General tantièmes: a positive whole number, digits only.
pub(crate) fn tantiemes(text: &str) -> Result<Tantiemes, String> {
    let text = text.trim();
    let parsed = if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse::<i32>()
            .ok()
            .and_then(|amount| Tantiemes::new(amount).ok())
    } else {
        None
    };
    parsed.ok_or_else(|| {
        format!(
            "Tantièmes invalides « {text} » : un nombre entier positif est attendu, sans espace ni décimale."
        )
    })
}

/// A first or last name, `label` saying which.
pub(crate) fn person_name(text: &str, label: &str) -> Result<String, String> {
    let name = text.trim();
    if name.is_empty() {
        return Err(format!("{label} manquant."));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "{label} trop long ({MAX_NAME_CHARS} caractères au plus)."
        ));
    }
    Ok(name.to_owned())
}

/// An address the database also accepts: valid, with a dot in the domain.
pub(crate) fn email(text: &str) -> Result<Address, String> {
    let text = text.trim();
    text.parse::<Address>()
        .ok()
        .filter(|address| address.domain().contains('.'))
        .ok_or_else(|| format!("Adresse e-mail invalide « {text} »."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lot_number_is_trimmed_and_bounded() {
        assert_eq!(lot_number("  12B ").unwrap(), "12B");
        assert!(lot_number("   ").is_err());
        assert!(lot_number(&"9".repeat(21)).is_err());
    }

    #[test]
    fn empty_description_is_none() {
        assert_eq!(description("  ").unwrap(), None);
        assert!(description(&"a".repeat(201)).is_err());
    }

    #[test]
    fn tantiemes_accept_digits_only() {
        assert_eq!(tantiemes("420").unwrap().get(), 420);
        for invalid in ["", "0", "-5", "12,5", "1 000", "1e3", "99999999999"] {
            assert!(tantiemes(invalid).is_err(), "{invalid} accepted");
        }
    }

    #[test]
    fn names_are_required_and_bounded() {
        assert_eq!(person_name(" Alice ", "Prénom").unwrap(), "Alice");
        assert_eq!(person_name("", "Prénom").unwrap_err(), "Prénom manquant.");
        assert!(person_name(&"a".repeat(101), "Nom").is_err());
    }

    #[test]
    fn address_without_a_dot_in_the_domain_is_refused() {
        assert!(email("alice@localhost").is_err());
        assert!(email(" alice@example.test ").is_ok());
    }
}

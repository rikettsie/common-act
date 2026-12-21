//! Phone numbers, as people write them: digits, spaces, dots, dashes and
//! brackets, with an optional leading `+`. Used for the Syndic's contacts
//! and the co-owners (0041). They are kept as typed, once checked.

/// The most numbers one person carries.
pub(crate) const MAX_PHONE_NUMBERS: usize = 5;
const MAX_PHONE_CHARS: usize = 30;
/// ITU E.164 allows 15 digits; fewer than 4 is no phone number at all.
const PHONE_DIGITS: std::ops::RangeInclusive<usize> = 4..=15;
/// What separates numbers written on one line, as in a CSV cell (where
/// `;` already separates the columns).
const LIST_SEPARATORS: [char; 3] = [',', '/', '|'];

/// One number, trimmed and checked.
pub(crate) fn phone_number(text: &str) -> Result<String, String> {
    let text = text.trim();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let allowed = text
        .char_indices()
        .all(|(index, c)| c.is_ascii_digit() || " .-()".contains(c) || (c == '+' && index == 0));
    if !allowed || !PHONE_DIGITS.contains(&digits) || text.chars().count() > MAX_PHONE_CHARS {
        return Err(format!("Numéro de téléphone invalide « {text} »."));
    }
    Ok(text.to_owned())
}

/// Numbers typed one per line, as in a form; blank lines are skipped.
/// `None` when there is none.
pub(crate) fn phone_numbers(text: &str) -> Result<Option<Vec<String>>, Vec<String>> {
    checked(text.lines())
}

/// Numbers written on one line, separated by `,`, `/` or `|`, as in a CSV
/// cell. `None` when there is none.
pub(crate) fn phone_number_list(text: &str) -> Result<Option<Vec<String>>, Vec<String>> {
    checked(text.split(LIST_SEPARATORS))
}

fn checked<'a>(parts: impl Iterator<Item = &'a str>) -> Result<Option<Vec<String>>, Vec<String>> {
    let parts: Vec<&str> = parts
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() > MAX_PHONE_NUMBERS {
        return Err(vec![format!(
            "Téléphones : {MAX_PHONE_NUMBERS} numéros au plus."
        )]);
    }
    let (numbers, errors): (Vec<_>, Vec<_>) =
        parts.into_iter().map(phone_number).partition(Result::is_ok);
    if !errors.is_empty() {
        return Err(errors.into_iter().filter_map(Result::err).collect());
    }
    let numbers: Vec<String> = numbers.into_iter().filter_map(Result::ok).collect();
    Ok((!numbers.is_empty()).then_some(numbers))
}

/// The `tel:` address of a checked number: its digits and leading `+`.
pub(crate) fn tel_href(number: &str) -> String {
    let dialable: String = number
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .collect();
    format!("tel:{dialable}")
}

/// Each number with its `tel:` address, for templates.
pub(crate) fn phone_links(numbers: &[String]) -> Vec<(&str, String)> {
    numbers
        .iter()
        .map(|number| (number.as_str(), tel_href(number)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_numbers_are_read_one_per_line() {
        assert_eq!(
            phone_numbers(" 01 23 45 67 89 \r\n\n+33 (0)6.12.34.56.78"),
            Ok(Some(vec![
                "01 23 45 67 89".to_owned(),
                "+33 (0)6.12.34.56.78".to_owned()
            ]))
        );
        assert_eq!(phone_numbers(" \n "), Ok(None));
    }

    #[test]
    fn a_csv_cell_may_hold_several_numbers() {
        assert_eq!(
            phone_number_list("01 23 45 67 89 / 06 12 34 56 78|07 00 00 00 00"),
            Ok(Some(vec![
                "01 23 45 67 89".to_owned(),
                "06 12 34 56 78".to_owned(),
                "07 00 00 00 00".to_owned()
            ]))
        );
        assert_eq!(phone_number_list(""), Ok(None));
    }

    #[test]
    fn a_plus_inside_letters_or_too_few_digits_make_a_number_invalid() {
        for text in ["06 12 + 34", "appelez-moi", "12", "0612345678901234567"] {
            assert!(phone_number(text).is_err(), "{text}");
        }
    }

    #[test]
    fn more_than_five_numbers_are_refused() {
        let six = "0102030405\n".repeat(6);
        assert!(phone_numbers(&six).is_err());
    }

    #[test]
    fn tel_links_keep_digits_and_the_leading_plus() {
        assert_eq!(tel_href("+33 (0)6.12-34"), "tel:+33061234");
    }
}

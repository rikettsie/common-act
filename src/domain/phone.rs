//! Phone numbers, as people write them: digits, spaces, dots, dashes and
//! brackets, with an optional leading `+`. Used for the Syndic's contacts
//! and the co-owners (0041). Once checked, a number is put in a form that
//! can be dialled from anywhere: a French number written without its
//! country code (`06 12 34 56 78`) becomes `+33 6 12 34 56 78`, `00` before
//! a country code becomes `+`, and the `(0)` some write after it is dropped
//! (ITU E.123 advises against it: dialled abroad, the call fails). Other
//! numbers are kept as typed.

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
    Ok(international_form(text))
}

/// The form `text`, a checked number, is kept in.
fn international_form(text: &str) -> String {
    let international = match text.strip_prefix("00") {
        Some(rest) => Some(format!("+{}", rest.trim_start())),
        None => text.starts_with('+').then(|| text.to_owned()),
    };
    let digits = |number: &str| -> String { number.chars().filter(char::is_ascii_digit).collect() };
    match international {
        Some(number) => {
            let number = number.replace("(0)", "");
            match digits(&number).strip_prefix("33") {
                Some(national) if national.len() == 9 => french(national),
                _ => number.split_whitespace().collect::<Vec<_>>().join(" "),
            }
        }
        None => {
            let all = digits(text);
            match all.strip_prefix('0') {
                Some(national) if national.len() == 9 && !national.starts_with('0') => {
                    french(national)
                }
                _ => text.to_owned(),
            }
        }
    }
}

/// `+33 6 12 34 56 78` from the nine digits after the country code.
fn french(national: &str) -> String {
    let (first, rest) = national.split_at(1);
    let pairs: Vec<&str> = rest
        .as_bytes()
        .chunks(2)
        .filter_map(|pair| std::str::from_utf8(pair).ok())
        .collect();
    format!("+33 {first} {}", pairs.join(" "))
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
    let (numbers, errors): (Vec<_>, Vec<_>) = parts
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(phone_number)
        .partition(Result::is_ok);
    if !errors.is_empty() {
        return Err(errors.into_iter().filter_map(Result::err).collect());
    }
    let mut kept: Vec<String> = Vec::new();
    for number in numbers.into_iter().filter_map(Result::ok) {
        if !kept.iter().any(|known| same_number(known, &number)) {
            kept.push(number);
        }
    }
    if kept.len() > MAX_PHONE_NUMBERS {
        return Err(vec![format!(
            "Téléphones : {MAX_PHONE_NUMBERS} numéros au plus."
        )]);
    }
    Ok((!kept.is_empty()).then_some(kept))
}

/// Whether two checked numbers dial the same, however they are written.
pub(crate) fn same_number(a: &str, b: &str) -> bool {
    tel_href(a) == tel_href(b)
}

/// The `tel:` address of a checked number: its digits and leading `+`.
pub(crate) fn tel_href(number: &str) -> String {
    // A number stored before its `(0)` was dropped on entry.
    let number = if number.starts_with('+') {
        number.replace("(0)", "")
    } else {
        number.to_owned()
    };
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
            phone_numbers(" 01 23 45 67 89 \r\n\n+32 470 12 34 56"),
            Ok(Some(vec![
                "+33 1 23 45 67 89".to_owned(),
                "+32 470 12 34 56".to_owned()
            ]))
        );
        assert_eq!(phone_numbers(" \n "), Ok(None));
    }

    #[test]
    fn a_csv_cell_may_hold_several_numbers() {
        assert_eq!(
            phone_number_list("01 23 45 67 89 / 06 12 34 56 78|07 00 00 00 00"),
            Ok(Some(vec![
                "+33 1 23 45 67 89".to_owned(),
                "+33 6 12 34 56 78".to_owned(),
                "+33 7 00 00 00 00".to_owned()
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
        let six: String = (1..=6).map(|n| format!("010203040{n}\n")).collect();
        assert!(phone_numbers(&six).is_err());
    }

    #[test]
    fn tel_links_keep_digits_and_the_leading_plus() {
        assert_eq!(tel_href("+32 (2) 123-45"), "tel:+32212345");
    }

    #[test]
    fn a_french_number_without_its_code_gets_plus_33() {
        for typed in [
            "0663308408",
            "06 63 30 84 08",
            "06.63.30.84.08",
            "06-63-30-84-08",
        ] {
            assert_eq!(
                phone_number(typed),
                Ok("+33 6 63 30 84 08".to_owned()),
                "{typed}"
            );
        }
    }

    #[test]
    fn a_french_number_written_internationally_takes_the_same_form() {
        for typed in [
            "+33663308408",
            "+33 6 63 30 84 08",
            "+33 (0)6 63 30 84 08",
            "+33(0)663308408",
            "0033 6 63 30 84 08",
            "0033663308408",
        ] {
            assert_eq!(
                phone_number(typed),
                Ok("+33 6 63 30 84 08".to_owned()),
                "{typed}"
            );
        }
    }

    #[test]
    fn a_foreign_number_keeps_its_code_and_its_spacing() {
        assert_eq!(
            phone_number("+32 470 12 34 56"),
            Ok("+32 470 12 34 56".to_owned())
        );
        assert_eq!(
            phone_number("0039 333 123 4567"),
            Ok("+39 333 123 4567".to_owned())
        );
        assert_eq!(
            phone_number("+44 (0)20 7946 0018"),
            Ok("+44 20 7946 0018".to_owned())
        );
    }

    #[test]
    fn a_number_that_is_neither_french_nor_international_is_kept_as_typed() {
        assert_eq!(phone_number("3615"), Ok("3615".to_owned()));
    }

    #[test]
    fn tel_links_of_numbers_stored_before_drop_the_bracketed_zero() {
        assert_eq!(tel_href("+33 (0)6 63 30 84 08"), "tel:+33663308408");
    }

    #[test]
    fn the_same_number_written_twice_is_kept_once() {
        assert_eq!(
            phone_numbers("06 63 30 84 08\n+33 6 63 30 84 08\n0033663308408"),
            Ok(Some(vec!["+33 6 63 30 84 08".to_owned()]))
        );
        assert_eq!(
            phone_number_list("0663308408 / 06.63.30.84.08"),
            Ok(Some(vec!["+33 6 63 30 84 08".to_owned()]))
        );
    }

    #[test]
    fn duplicates_do_not_count_against_the_limit() {
        let six = "0102030405\n".repeat(6);
        assert_eq!(
            phone_numbers(&six),
            Ok(Some(vec!["+33 1 02 03 04 05".to_owned()]))
        );
    }
}

//! Reading the lots file: our CSV template, filled in by the CS from the
//! Syndic's list. Every problem is reported with its line number; nothing
//! is guessed or silently dropped.

use std::collections::HashMap;

use lettre::Address;
use unicode_normalization::UnicodeNormalization;

use crate::admin::PersonName;
use crate::domain::tantiemes::{Tantiemes, TantiemesTotal};

/// Largest file accepted, in bytes.
pub(crate) const MAX_FILE_BYTES: usize = 200 * 1024;
/// Most lots accepted in one file.
pub(crate) const MAX_LOTS: usize = 2000;
/// The template's columns, in order.
pub(crate) const COLUMNS: [&str; 6] = ["lot", "description", "tantiemes", "nom", "prenom", "email"];

const MAX_NUMBER_CHARS: usize = 20;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_NAME_CHARS: usize = 100;

/// The template offered for download: the header line, with a byte order
/// mark so spreadsheet programs open it as UTF-8.
pub(crate) fn template() -> String {
    format!("\u{feff}{}\r\n", COLUMNS.join(";"))
}

/// A valid file, ready to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedFile {
    /// The lots, in file order.
    pub(crate) lots: Vec<ParsedLot>,
    /// The distinct owners, in order of first appearance.
    pub(crate) owners: Vec<ParsedOwner>,
    /// The sum of the lots' tantièmes.
    pub(crate) total: TantiemesTotal,
}

/// One lot of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedLot {
    pub(crate) number: String,
    pub(crate) description: Option<String>,
    pub(crate) tantiemes: Tantiemes,
    /// Index of its owner in [`ParsedFile::owners`]; `None` for a lot
    /// listed without an email address.
    pub(crate) owner: Option<usize>,
}

/// One owner of the file, who may own several lots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedOwner {
    pub(crate) email: Address,
    pub(crate) name: PersonName,
    /// The numbers of their lots.
    pub(crate) lots: Vec<String>,
}

/// A problem in the file. `line` is `None` when it concerns the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileError {
    pub(crate) line: Option<u64>,
    pub(crate) message: String,
}

impl FileError {
    fn file(message: impl Into<String>) -> Self {
        Self {
            line: None,
            message: message.into(),
        }
    }

    fn line(line: u64, message: impl Into<String>) -> Self {
        Self {
            line: Some(line),
            message: message.into(),
        }
    }
}

/// Reads and validates a lots file.
///
/// # Errors
///
/// Returns every problem found, by line, when the file cannot be stored as is.
pub(crate) fn parse(bytes: &[u8]) -> Result<ParsedFile, Vec<FileError>> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(vec![FileError::file(format!(
            "Le fichier dépasse {} Ko.",
            MAX_FILE_BYTES / 1024
        ))]);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| {
        vec![FileError::file(
            "Le fichier n'est pas encodé en UTF-8. Dans votre tableur, enregistrez-le au format « CSV UTF-8 ».",
        )]
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter(text))
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let columns = column_positions(&mut reader)?;

    let mut builder = FileBuilder::default();
    for record in reader.records() {
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                let line = error.position().map_or(0, csv::Position::line);
                builder
                    .errors
                    .push(FileError::line(line, "Nombre de colonnes incorrect."));
                continue;
            }
        };
        if record.iter().all(str::is_empty) {
            continue;
        }
        if builder.lots.len() == MAX_LOTS {
            return Err(vec![FileError::file(format!(
                "Le fichier contient plus de {MAX_LOTS} lots."
            ))]);
        }
        let line = record.position().map_or(0, csv::Position::line);
        let field = |column: usize| record.get(columns[column]).unwrap_or("");
        builder.add_row(
            line,
            Row {
                number: field(0),
                description: field(1),
                tantiemes: field(2),
                last_name: field(3),
                first_name: field(4),
                email: field(5),
            },
        );
    }
    builder.finish()
}

/// `;` (French spreadsheets) unless the header line has none.
fn delimiter(text: &str) -> u8 {
    let header = text.lines().next().unwrap_or("");
    if header.contains(';') { b';' } else { b',' }
}

/// Where each template column sits in the file. Columns may come in any
/// order, with or without accents and capitals; others are ignored.
fn column_positions(reader: &mut csv::Reader<&[u8]>) -> Result<[usize; 6], Vec<FileError>> {
    let headers = reader
        .headers()
        .map_err(|_| vec![FileError::file("La ligne d'en-tête est illisible.")])?;
    let found: HashMap<String, usize> = headers
        .iter()
        .enumerate()
        .map(|(position, name)| (header_key(name), position))
        .collect();
    let mut positions = [0; 6];
    let mut missing = Vec::new();
    for (index, column) in COLUMNS.iter().enumerate() {
        match found.get(*column) {
            Some(position) => positions[index] = *position,
            None => missing.push(*column),
        }
    }
    if missing.is_empty() {
        Ok(positions)
    } else {
        Err(vec![FileError::file(format!(
            "Colonnes manquantes : {}. La première ligne doit être : {}",
            missing.join(", "),
            COLUMNS.join(";")
        ))])
    }
}

/// « Prénom » and « prenom » name the same column.
fn header_key(name: &str) -> String {
    name.trim()
        .nfd()
        .filter(char::is_ascii)
        .collect::<String>()
        .to_lowercase()
}

struct Row<'a> {
    number: &'a str,
    description: &'a str,
    tantiemes: &'a str,
    last_name: &'a str,
    first_name: &'a str,
    email: &'a str,
}

#[derive(Default)]
struct FileBuilder {
    lots: Vec<ParsedLot>,
    owners: Vec<ParsedOwner>,
    owner_by_email: HashMap<String, usize>,
    lot_lines: HashMap<String, u64>,
    errors: Vec<FileError>,
}

impl FileBuilder {
    fn add_row(&mut self, line: u64, row: Row<'_>) {
        let errors_before = self.errors.len();
        let number = self.check_number(line, row.number);
        let description = self.check_description(line, row.description);
        let tantiemes = self.check_tantiemes(line, row.tantiemes);
        let owner = self.check_owner(line, &row);
        if self.errors.len() > errors_before {
            return;
        }
        let (Some(number), Some(tantiemes)) = (number, tantiemes) else {
            return;
        };
        let owner = owner.map(|(email, name)| self.owner_index(line, email, name, &number));
        if self.errors.len() > errors_before {
            return;
        }
        self.lots.push(ParsedLot {
            number,
            description,
            tantiemes,
            owner,
        });
    }

    fn check_number(&mut self, line: u64, number: &str) -> Option<String> {
        if number.is_empty() {
            self.errors
                .push(FileError::line(line, "Numéro de lot manquant."));
            return None;
        }
        if number.chars().count() > MAX_NUMBER_CHARS {
            self.errors.push(FileError::line(
                line,
                format!("Numéro de lot trop long ({MAX_NUMBER_CHARS} caractères au plus)."),
            ));
            return None;
        }
        if let Some(first) = self.lot_lines.get(number) {
            self.errors.push(FileError::line(
                line,
                format!("Le lot {number} figure déjà ligne {first}."),
            ));
            return None;
        }
        self.lot_lines.insert(number.to_owned(), line);
        Some(number.to_owned())
    }

    fn check_description(&mut self, line: u64, description: &str) -> Option<String> {
        if description.chars().count() > MAX_DESCRIPTION_CHARS {
            self.errors.push(FileError::line(
                line,
                format!("Description trop longue ({MAX_DESCRIPTION_CHARS} caractères au plus)."),
            ));
        }
        (!description.is_empty()).then(|| description.to_owned())
    }

    fn check_tantiemes(&mut self, line: u64, tantiemes: &str) -> Option<Tantiemes> {
        let parsed = if tantiemes.bytes().all(|byte| byte.is_ascii_digit()) {
            tantiemes
                .parse::<i32>()
                .ok()
                .and_then(|amount| Tantiemes::new(amount).ok())
        } else {
            None
        };
        if parsed.is_none() {
            self.errors.push(FileError::line(
                line,
                format!(
                    "Tantièmes invalides « {tantiemes} » : un nombre entier positif est attendu, sans espace ni décimale."
                ),
            ));
        }
        parsed
    }

    fn check_owner(&mut self, line: u64, row: &Row<'_>) -> Option<(Address, PersonName)> {
        if row.email.is_empty() {
            if !row.last_name.is_empty() || !row.first_name.is_empty() {
                self.errors.push(FileError::line(
                    line,
                    "Nom sans e-mail : ajoutez l'e-mail, ou laissez nom et prénom vides pour un lot sans propriétaire.",
                ));
            }
            return None;
        }
        let email = parse_email(row.email);
        if email.is_none() {
            self.errors.push(FileError::line(
                line,
                format!("Adresse e-mail invalide « {} ».", row.email),
            ));
        }
        let last_name = self.check_name(line, row.last_name, "Nom");
        let first_name = self.check_name(line, row.first_name, "Prénom");
        Some((
            email?,
            PersonName {
                first_name: first_name?,
                last_name: last_name?,
            },
        ))
    }

    fn check_name(&mut self, line: u64, name: &str, label: &str) -> Option<String> {
        if name.is_empty() {
            self.errors
                .push(FileError::line(line, format!("{label} manquant.")));
            return None;
        }
        if name.chars().count() > MAX_NAME_CHARS {
            self.errors.push(FileError::line(
                line,
                format!("{label} trop long ({MAX_NAME_CHARS} caractères au plus)."),
            ));
            return None;
        }
        Some(name.to_owned())
    }

    fn owner_index(&mut self, line: u64, email: Address, name: PersonName, lot: &str) -> usize {
        let key = email.to_string().to_lowercase();
        if let Some(&index) = self.owner_by_email.get(&key) {
            let owner = &mut self.owners[index];
            if owner.name != name {
                self.errors.push(FileError::line(
                    line,
                    format!(
                        "L'adresse {email} figure avec un autre nom (« {} {} ») sur une ligne précédente.",
                        owner.name.first_name, owner.name.last_name
                    ),
                ));
            }
            owner.lots.push(lot.to_owned());
            return index;
        }
        self.owners.push(ParsedOwner {
            email,
            name,
            lots: vec![lot.to_owned()],
        });
        self.owner_by_email.insert(key, self.owners.len() - 1);
        self.owners.len() - 1
    }

    fn finish(mut self) -> Result<ParsedFile, Vec<FileError>> {
        if self.lots.is_empty() && self.errors.is_empty() {
            self.errors
                .push(FileError::file("Le fichier ne contient aucun lot."));
        }
        let total = TantiemesTotal::sum(self.lots.iter().map(|lot| lot.tantiemes));
        if total.is_err() {
            self.errors
                .push(FileError::file("Le total des tantièmes est trop grand."));
        }
        match total {
            Ok(total) if self.errors.is_empty() => Ok(ParsedFile {
                lots: self.lots,
                owners: self.owners,
                total,
            }),
            _ => {
                self.errors.sort_by_key(|error| error.line);
                Err(self.errors)
            }
        }
    }
}

/// An address the database also accepts: valid, with a dot in the domain.
pub(crate) fn parse_email(text: &str) -> Option<Address> {
    let address = text.parse::<Address>().ok()?;
    address.domain().contains('.').then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(text: &str) -> Result<ParsedFile, Vec<FileError>> {
        parse(text.as_bytes())
    }

    fn messages(text: &str) -> Vec<(Option<u64>, String)> {
        parse_text(text)
            .unwrap_err()
            .into_iter()
            .map(|error| (error.line, error.message))
            .collect()
    }

    const HEADER: &str = "lot;description;tantiemes;nom;prenom;email\n";

    #[test]
    fn valid_file_groups_lots_by_owner_and_adds_up_tantiemes() {
        let file = parse_text(&format!(
            "{HEADER}1;Appartement;420;Martin;Alice;alice@example.test\n\
             C1;Cave;15;Martin;Alice;ALICE@example.test\n\
             2;;300;Durand;Bob;bob@example.test\n\
             3;Local;100;;;\n"
        ))
        .unwrap();
        assert_eq!(file.lots.len(), 4);
        assert_eq!(file.owners.len(), 2);
        assert_eq!(file.owners[0].lots, ["1", "C1"]);
        assert_eq!(file.lots[3].owner, None);
        assert_eq!(file.lots[2].description, None);
        assert_eq!(file.total.get(), 835);
    }

    #[test]
    fn comma_separated_file_with_bom_and_accented_headers_is_read() {
        let file =
            parse_text("\u{feff}Lot,Description,Tantièmes,Nom,Prénom,E-mail\r\n1,,10,,,\r\n");
        // « E-mail » is not « email »: the column is reported missing.
        assert_eq!(
            file.unwrap_err()[0].message,
            "Colonnes manquantes : email. La première ligne doit être : lot;description;tantiemes;nom;prenom;email"
        );
        let file = parse_text("\u{feff}Lot,Description,Tantièmes,Nom,Prénom,Email\r\n1,,10,,,\r\n")
            .unwrap();
        assert_eq!(file.total.get(), 10);
    }

    #[test]
    fn columns_may_come_in_any_order_and_extra_ones_are_ignored() {
        let file = parse_text(
            "email;nom;prenom;lot;tantiemes;description;remarque\n\
             alice@example.test;Martin;Alice;1;420;;à vérifier\n",
        )
        .unwrap();
        assert_eq!(file.lots[0].number, "1");
        assert_eq!(file.owners[0].name.first_name, "Alice");
    }

    #[test]
    fn blank_rows_from_spreadsheets_are_skipped() {
        let file = parse_text(&format!("{HEADER}1;;10;;;\n;;;;;\n\n2;;20;;;\n")).unwrap();
        assert_eq!(file.lots.len(), 2);
    }

    #[test]
    fn every_invalid_line_is_reported_with_its_number() {
        let errors = messages(&format!(
            "{HEADER}1;;10;;;\n\
             1;;10;;;\n\
             2;;12,5;;;\n\
             3;;0;;;\n\
             4;;1 000;;;\n\
             5;;10;Martin;;\n\
             6;;10;Martin;Alice;pas-une-adresse\n\
             7;;10;;Alice;alice@example.test\n\
             ;;10;;;\n"
        ));
        let lines: Vec<_> = errors.iter().map(|(line, _)| line.unwrap()).collect();
        assert_eq!(lines, [3, 4, 5, 6, 7, 8, 9, 10]);
        assert!(errors[0].1.contains("figure déjà ligne 2"));
        assert!(errors[4].1.starts_with("Nom sans e-mail"));
        assert!(errors[6].1.starts_with("Nom manquant"));
    }

    #[test]
    fn same_address_with_two_names_is_an_error() {
        let errors = messages(&format!(
            "{HEADER}1;;10;Martin;Alice;alice@example.test\n\
             2;;10;Martin;Alicia;alice@example.test\n"
        ));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, Some(3));
    }

    #[test]
    fn address_without_a_dot_in_the_domain_is_refused() {
        assert!(parse_email("alice@localhost").is_none());
        assert!(parse_email("alice@example.test").is_some());
    }

    #[test]
    fn non_utf8_file_explains_how_to_export() {
        let latin1 =
            b"lot;description;tantiemes;nom;prenom;email\n1;;10;Ren\xe9;Lise;l@example.test\n";
        assert!(parse(latin1).unwrap_err()[0].message.contains("CSV UTF-8"));
    }

    #[test]
    fn oversized_file_is_refused_before_reading() {
        let big = vec![b'a'; MAX_FILE_BYTES + 1];
        assert!(parse(&big).unwrap_err()[0].message.contains("dépasse"));
    }

    #[test]
    fn too_many_lots_are_refused() {
        let rows: String = (1..=MAX_LOTS + 1).map(|n| format!("{n};;1;;;\n")).collect();
        let errors = messages(&format!("{HEADER}{rows}"));
        assert_eq!(
            errors[0].1,
            format!("Le fichier contient plus de {MAX_LOTS} lots.")
        );
    }

    #[test]
    fn empty_file_says_there_is_no_lot() {
        assert_eq!(messages(HEADER)[0].1, "Le fichier ne contient aucun lot.");
    }

    #[test]
    fn row_with_a_wrong_number_of_columns_is_reported() {
        let errors = messages(&format!("{HEADER}1;;10\n"));
        assert_eq!(
            errors,
            [(Some(2), "Nombre de colonnes incorrect.".to_owned())]
        );
    }

    #[test]
    fn template_has_the_expected_header() {
        assert_eq!(
            template(),
            "\u{feff}lot;description;tantiemes;nom;prenom;email\r\n"
        );
        let file = parse_text(&format!("{}1;;5;;;\r\n", template())).unwrap();
        assert_eq!(file.total.get(), 5);
    }
}

//! The platform's publisher (0046): who edits the site, as the legal notice
//! must say (LCEN), and how to reach them. Set in production by a platform
//! administrator; real values never go in the repository.

use lettre::Address;
use serde_json::json;
use sqlx::PgPool;

use crate::admin::{AdminError, platform_admin};
use crate::domain::ids::UserId;

/// The publisher of the platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publisher {
    /// A person's name, or an association's.
    pub name: String,
    /// Its address, or its registered office for an association.
    pub address: Option<String>,
    /// An association's number in the French register (W + 9 digits).
    pub rna: Option<String>,
    /// The director of publication: a person.
    pub director: String,
    /// Where to write.
    pub email: Address,
    /// The host: name, address and phone, as the legal notice must give.
    pub host: String,
    /// The instance's technical providers, one line each, as the privacy
    /// notices name them (« Scaleway, en France : l'envoi des e-mails »).
    pub processors: Vec<String>,
}

/// Most providers named.
const MAX_PROCESSORS: usize = 10;

fn check_length(value: &str, field: &str, max: usize) -> Result<(), AdminError> {
    let length = value.trim().chars().count();
    if (1..=max).contains(&length) {
        Ok(())
    } else {
        Err(AdminError::InvalidInput(format!(
            "{field} must have between 1 and {max} characters"
        )))
    }
}

impl Publisher {
    fn validate(&self) -> Result<(), AdminError> {
        check_length(&self.name, "the name", 200)?;
        if let Some(address) = &self.address {
            check_length(address, "the address", 300)?;
        }
        if let Some(rna) = &self.rna {
            let valid = rna.len() == 10
                && rna.starts_with('W')
                && rna[1..].chars().all(|c| c.is_ascii_digit());
            if !valid {
                return Err(AdminError::InvalidInput(format!(
                    "{rna:?} is not an RNA number (W followed by 9 digits)"
                )));
            }
        }
        check_length(&self.director, "the director of publication", 120)?;
        check_length(&self.host, "the host", 400)?;
        if self.processors.len() > MAX_PROCESSORS {
            return Err(AdminError::InvalidInput(format!(
                "at most {MAX_PROCESSORS} providers"
            )));
        }
        for processor in &self.processors {
            check_length(processor, "each provider", 300)?;
        }
        if !self.email.domain().contains('.') {
            return Err(AdminError::InvalidInput(format!(
                "{} has no dot in its domain",
                self.email
            )));
        }
        Ok(())
    }

    /// The fields that differ from `other`, by name.
    fn changes_from(&self, other: Option<&Self>) -> Vec<&'static str> {
        let Some(other) = other else {
            return vec![
                "name",
                "address",
                "rna",
                "director",
                "email",
                "host",
                "processors",
            ];
        };
        [
            ("name", self.name != other.name),
            ("address", self.address != other.address),
            ("rna", self.rna != other.rna),
            ("director", self.director != other.director),
            ("email", self.email != other.email),
            ("host", self.host != other.host),
            ("processors", self.processors != other.processors),
        ]
        .into_iter()
        .filter_map(|(field, changed)| changed.then_some(field))
        .collect()
    }
}

impl std::fmt::Display for Publisher {
    /// One field per line, as `admin set-publisher` shows its preview.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let none = "(none)";
        writeln!(f, "  name:      {}", self.name)?;
        writeln!(
            f,
            "  address:   {}",
            self.address.as_deref().unwrap_or(none)
        )?;
        writeln!(f, "  RNA:       {}", self.rna.as_deref().unwrap_or(none))?;
        writeln!(f, "  director:  {}", self.director)?;
        writeln!(f, "  email:     {}", self.email)?;
        writeln!(f, "  host:      {}", self.host)?;
        match self.processors.split_first() {
            None => write!(f, "  providers: {none}"),
            Some((first, rest)) => {
                write!(f, "  providers: {first}")?;
                rest.iter()
                    .try_for_each(|processor| write!(f, "\n             {processor}"))
            }
        }
    }
}

/// The publisher, if one was set.
///
/// # Errors
///
/// Returns the database error.
pub async fn current_publisher<'c>(
    executor: impl sqlx::PgExecutor<'c>,
) -> Result<Option<Publisher>, sqlx::Error> {
    let row = sqlx::query!(
        r#"select name, address, rna, director, contact_email::text as "email!", host, processors
           from platform_publisher"#
    )
    .fetch_optional(executor)
    .await?;
    Ok(row.and_then(|row| {
        Some(Publisher {
            name: row.name,
            address: row.address,
            rna: row.rna,
            director: row.director,
            email: row.email.parse().ok()?,
            host: row.host,
            processors: row.processors,
        })
    }))
}

/// Sets the publisher, as the platform administrator `acting_admin`. The
/// history records which fields changed; the values are public anyway.
///
/// # Errors
///
/// Returns [`AdminError::InvalidInput`] for an invalid value,
/// [`AdminError::NotPlatformAdmin`] if `acting_admin` is not one, or the
/// database error.
pub async fn set_publisher(
    db: &PgPool,
    publisher: &Publisher,
    acting_admin: &Address,
) -> Result<(), AdminError> {
    publisher.validate()?;
    let mut tx = db.begin().await?;
    let admin = platform_admin(&mut tx, acting_admin).await?;
    let before = current_publisher(&mut *tx).await?;
    let fields = publisher.changes_from(before.as_ref());
    if fields.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "insert into platform_publisher
             (singleton, name, address, rna, director, contact_email, host, processors,
              updated_at, updated_by)
         values (true, $1, $2, $3, $4, $5::text::citext, $6, $8, now(), $7)
         on conflict (singleton) do update
         set name = excluded.name, address = excluded.address, rna = excluded.rna,
             director = excluded.director, contact_email = excluded.contact_email,
             host = excluded.host, processors = excluded.processors,
             updated_at = now(), updated_by = excluded.updated_by",
        publisher.name.trim(),
        publisher.address.as_deref().map(str::trim),
        publisher.rna.as_deref(),
        publisher.director.trim(),
        publisher.email.to_string(),
        publisher.host.trim(),
        admin as UserId,
        &publisher
            .processors
            .iter()
            .map(|processor| processor.trim().to_owned())
            .collect::<Vec<_>>()
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "insert into platform_events (actor_user_id, kind, data)
         values ($1, 'publisher_changed', $2)",
        admin as UserId,
        json!({ "fields": fields })
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_reads_one_field_per_line() {
        let publisher = Publisher {
            name: "Association Exemple".to_owned(),
            address: None,
            rna: None,
            director: "Ada Lovelace".to_owned(),
            email: "contact@example.org".parse().unwrap(),
            host: "Hébergeur Exemple SA, Genève".to_owned(),
            processors: vec![
                "Hébergeur Exemple : l'hébergement".to_owned(),
                "Envoi Exemple : les e-mails".to_owned(),
            ],
        };
        let shown = publisher.to_string();
        assert!(
            shown.contains("  email:     contact@example.org"),
            "{shown}"
        );
        assert!(!shown.contains("at_start"), "no internal detail: {shown}");
        assert!(shown.contains("  address:   (none)"));
        assert!(shown.contains("  providers: Hébergeur Exemple : l'hébergement\n             Envoi Exemple : les e-mails"));
    }
}

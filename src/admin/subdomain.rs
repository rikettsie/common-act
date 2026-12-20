//! Choosing a free subdomain for a new community (decisions.md): the name's
//! suggestion, else with the city, else with the city and postcode.

use sqlx::PgConnection;

use crate::admin::AdminError;
use crate::domain::subdomain::Subdomain;

/// Where a new community is: used to tell apart communities with the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// City, e.g. « Paris ».
    pub city: String,
    /// Postcode, e.g. « 75018 ».
    pub postcode: String,
}

async fn is_taken(conn: &mut PgConnection, subdomain: &Subdomain) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from communities where subdomain = $1) as "taken!""#,
        subdomain.as_str()
    )
    .fetch_one(conn)
    .await
}

/// The subdomain for a new community named `name`.
///
/// With `imposed`, that subdomain (normalized) is used if free. Otherwise
/// the name's suggestion is tried, then with the city, then with the city
/// and postcode; reserved names count as taken.
///
/// # Errors
///
/// Returns [`AdminError::InvalidInput`] if every candidate (or the imposed
/// subdomain) is taken, reserved or invalid.
pub async fn pick_subdomain(
    conn: &mut PgConnection,
    name: &str,
    location: &Location,
    imposed: Option<&str>,
) -> Result<Subdomain, AdminError> {
    if let Some(imposed) = imposed {
        let subdomain = Subdomain::parse(imposed).map_err(|error| {
            AdminError::InvalidInput(format!("--subdomain {imposed:?}: {error}"))
        })?;
        if is_taken(conn, &subdomain).await? {
            return Err(AdminError::InvalidInput(format!(
                "the subdomain {subdomain} is already taken"
            )));
        }
        return Ok(subdomain);
    }

    let candidates = [
        name.to_owned(),
        format!("{name} {}", location.city),
        format!("{name} {} {}", location.city, location.postcode),
    ];
    let mut tried = Vec::new();
    for candidate in &candidates {
        let Ok(subdomain) = Subdomain::suggest(candidate) else {
            continue;
        };
        if tried.contains(&subdomain) {
            continue;
        }
        if !is_taken(conn, &subdomain).await? {
            return Ok(subdomain);
        }
        tried.push(subdomain);
    }
    let tried: Vec<&str> = tried.iter().map(Subdomain::as_str).collect();
    Err(AdminError::InvalidInput(format!(
        "no free subdomain found (tried: {}); choose one with --subdomain",
        tried.join(", ")
    )))
}

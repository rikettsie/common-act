//! Naming a community's data controller (`gdpr.md` §1): the person who
//! answers for its members' personal data, shown in invitations and on the
//! privacy notice.

use lettre::Address;
use serde_json::json;
use sqlx::PgPool;

use crate::admin::{AdminError, platform_admin};
use crate::domain::ids::{CommunityId, UserId};

const MAX_NAME_LENGTH: usize = 120;

/// The data controller of a community.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataController {
    /// How they are named, e.g. « Paul Président, président du conseil syndical ».
    pub name: String,
    /// Where people send their requests.
    pub email: Address,
}

/// Sets the data controller of the community served at `subdomain`.
///
/// # Errors
///
/// Returns [`AdminError`] for an invalid name, an unknown community, a
/// non-admin `acting_admin`, or a database failure.
pub async fn set_data_controller(
    db: &PgPool,
    subdomain: &str,
    controller: &DataController,
    acting_admin: &Address,
) -> Result<(), AdminError> {
    let name = controller.name.trim();
    if !(1..=MAX_NAME_LENGTH).contains(&name.chars().count()) {
        return Err(AdminError::InvalidInput(format!(
            "the name must have between 1 and {MAX_NAME_LENGTH} characters"
        )));
    }
    if !controller.email.domain().contains('.') {
        return Err(AdminError::InvalidInput(format!(
            "{} has no dot in its domain",
            controller.email
        )));
    }
    let mut tx = db.begin().await?;
    let admin = platform_admin(&mut tx, acting_admin).await?;
    let community = sqlx::query_scalar!(
        r#"update communities
           set data_controller_name = $2, data_controller_email = $3::text::citext
           where subdomain = $1
           returning id as "id: CommunityId""#,
        subdomain,
        name,
        controller.email.to_string()
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AdminError::InvalidInput(format!("no community at {subdomain:?}")))?;
    // The values are public (privacy notice); the history only says what changed.
    sqlx::query!(
        "insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
         values ($1, 'platform_admin', $2, 'setting_changed', $3)",
        community as CommunityId,
        admin as UserId,
        json!({ "field": "data_controller" })
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

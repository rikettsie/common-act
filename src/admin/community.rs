//! Opening a community: the community, its `general` tantièmes key and its
//! first CS member, created together or not at all.

use lettre::Address;
use serde_json::json;
use sqlx::PgPool;
use time::Date;

use crate::admin::subdomain::{Location, pick_subdomain};
use crate::admin::{AdminError, PersonName, find_or_create_user, platform_admin};
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::domain::subdomain::Subdomain;

/// The first CS member of a new community.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstCsMember {
    /// Their email address.
    pub email: Address,
    /// Their name, used if they have no account yet.
    pub name: PersonName,
    /// Date of the general assembly that designated them for their current mandate.
    pub ag_date: Date,
}

/// What to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCommunity {
    /// Display name, e.g. « Résidence Les Tilleuls ».
    pub name: String,
    /// Street address.
    pub street: String,
    /// City and postcode.
    pub location: Location,
    /// A subdomain chosen by the admin instead of the suggestion.
    pub subdomain: Option<String>,
    /// The first CS member.
    pub first_cs_member: FirstCsMember,
    /// The platform admin doing it.
    pub acting_admin: Address,
}

/// What was (or would be) created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityPlan {
    /// The subdomain retained.
    pub subdomain: Subdomain,
    /// The full postal address stored.
    pub address: String,
}

/// The community and first CS member just created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedCommunity {
    /// What was created.
    pub plan: CommunityPlan,
    /// The new community.
    pub community: CommunityId,
    /// The first CS member's membership.
    pub cs_membership: MembershipId,
}

/// The result of [`create_community`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreationOutcome {
    /// Preview: everything was checked, nothing was written.
    Preview(CommunityPlan),
    /// The community exists.
    Created(CreatedCommunity),
}

const MAX_NAME_LENGTH: usize = 120;

fn validate(input: &NewCommunity, today: Date) -> Result<(), AdminError> {
    let name_length = input.name.trim().chars().count();
    if !(1..=MAX_NAME_LENGTH).contains(&name_length) {
        return Err(AdminError::InvalidInput(format!(
            "the name must have between 1 and {MAX_NAME_LENGTH} characters"
        )));
    }
    if input.first_cs_member.ag_date > today {
        return Err(AdminError::InvalidInput(
            "the general assembly date cannot be in the future".to_owned(),
        ));
    }
    Ok(())
}

/// Opens a community with its first CS member, in one transaction. Without
/// `apply`, everything is checked and computed, then rolled back.
///
/// `today` is the current date, passed in so the "general assembly date not
/// in the future" rule does not depend on the clock in tests.
///
/// # Errors
///
/// Returns [`AdminError`] for invalid input, a non-admin `acting_admin`, no
/// free subdomain, or a database failure; nothing is written then.
pub async fn create_community(
    db: &PgPool,
    input: &NewCommunity,
    today: Date,
    apply: bool,
) -> Result<CreationOutcome, AdminError> {
    validate(input, today)?;
    let mut tx = db.begin().await?;
    let admin = platform_admin(&mut tx, &input.acting_admin).await?;
    let subdomain = pick_subdomain(
        &mut tx,
        &input.name,
        &input.location,
        input.subdomain.as_deref(),
    )
    .await?;
    let plan = CommunityPlan {
        address: format!(
            "{}, {} {}",
            input.street.trim(),
            input.location.postcode.trim(),
            input.location.city.trim()
        ),
        subdomain,
    };
    if !apply {
        return Ok(CreationOutcome::Preview(plan));
    }

    let community = sqlx::query_scalar!(
        r#"insert into communities (name, subdomain, address, created_by) values ($1, $2, $3, $4)
           returning id as "id: CommunityId""#,
        input.name.trim(),
        plan.subdomain.as_str(),
        plan.address,
        admin as UserId
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "insert into tantieme_keys (community_id, code, label)
         values ($1, 'general', 'Tantièmes généraux')",
        community as CommunityId
    )
    .execute(&mut *tx)
    .await?;

    let member = &input.first_cs_member;
    let user = find_or_create_user(&mut tx, &member.email, Some(&member.name)).await?;
    let cs_membership = sqlx::query_scalar!(
        r#"insert into memberships (community_id, user_id, role, status, invited_by, joined_at)
           values ($1, $2, 'owner', 'active', $3, now())
           returning id as "id: MembershipId""#,
        community as CommunityId,
        user as UserId,
        admin as UserId
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "insert into cs_mandates (community_id, membership_id, ag_date, created_by)
         values ($1, $2, $3, $4)",
        community as CommunityId,
        cs_membership as MembershipId,
        member.ag_date,
        admin as UserId
    )
    .execute(&mut *tx)
    .await?;

    let events = [
        ("created", json!({ "subdomain": plan.subdomain.as_str() })),
        (
            "member_joined",
            json!({ "membership_id": cs_membership.to_string() }),
        ),
        (
            "cs_mandate_started",
            json!({ "membership_id": cs_membership.to_string(), "ag_date": member.ag_date.to_string() }),
        ),
    ];
    for (kind, data) in events {
        sqlx::query!(
            "insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
             values ($1, 'platform_admin', $2, $3, $4)",
            community as CommunityId,
            admin as UserId,
            kind,
            data
        )
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(CreationOutcome::Created(CreatedCommunity {
        plan,
        community,
        cs_membership,
    }))
}

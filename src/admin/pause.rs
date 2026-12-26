//! Pausing a community (0051): it sends no email but login links, the
//! sweeper skips it, and its pages can be read but not changed. Resuming
//! gives its open polls and pending CS motions back the days of the pause.

use lettre::Address;
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

use crate::admin::{AdminError, platform_admin};
use crate::domain::ids::{CommunityId, PollId, SubjectId, UserId};

/// A community and whether it is paused, for the commands' preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PauseState {
    /// Its display name.
    pub name: String,
    /// Since when it is paused; `None` if it is active.
    pub paused_since: Option<OffsetDateTime>,
}

/// What resuming did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumeOutcome {
    /// The days added to each open poll and pending CS motion: the pause's
    /// length in whole hours, rounded up to whole days, at least one.
    pub days_given_back: i32,
    /// How many open polls got a later deadline.
    pub polls_extended: u64,
}

/// Whether the community served at `subdomain` is paused.
///
/// # Errors
///
/// Returns [`AdminError::InvalidInput`] for an unknown community, or the
/// database error.
pub async fn pause_state(db: &PgPool, subdomain: &str) -> Result<PauseState, AdminError> {
    let row = sqlx::query!(
        "select name, suspended_at from communities where subdomain = $1",
        subdomain
    )
    .fetch_optional(db)
    .await?
    .ok_or_else(|| unknown(subdomain))?;
    Ok(PauseState {
        name: row.name,
        paused_since: row.suspended_at,
    })
}

/// Pauses the community served at `subdomain`.
///
/// # Errors
///
/// Returns [`AdminError`] for an unknown or already paused community, a
/// non-admin `acting_admin`, or a database failure.
pub async fn suspend_community(
    db: &PgPool,
    subdomain: &str,
    acting_admin: &Address,
) -> Result<(), AdminError> {
    let mut tx = db.begin().await?;
    let admin = platform_admin(&mut tx, acting_admin).await?;
    let (community, paused_since) = lock(&mut tx, subdomain).await?;
    if paused_since.is_some() {
        return Err(AdminError::InvalidInput(format!(
            "{subdomain} is already paused"
        )));
    }
    sqlx::query!(
        "update communities set suspended_at = now() where id = $1",
        community as CommunityId
    )
    .execute(&mut *tx)
    .await?;
    record(&mut tx, community, admin, "suspended", json!({})).await?;
    tx.commit().await?;
    Ok(())
}

/// Resumes the community served at `subdomain`, giving its open polls and
/// pending CS motions back the days of the pause. Each poll's new deadline
/// is written in its subject's history.
///
/// # Errors
///
/// Returns [`AdminError`] for an unknown or active community, a non-admin
/// `acting_admin`, or a database failure.
pub async fn resume_community(
    db: &PgPool,
    subdomain: &str,
    acting_admin: &Address,
) -> Result<ResumeOutcome, AdminError> {
    let mut tx = db.begin().await?;
    let admin = platform_admin(&mut tx, acting_admin).await?;
    let (community, paused_since) = lock(&mut tx, subdomain).await?;
    let paused_since = paused_since
        .ok_or_else(|| AdminError::InvalidInput(format!("{subdomain} is not paused")))?;
    let days = sqlx::query_scalar!(
        r#"select greatest(ceil(floor(extract(epoch from now() - $1::timestamptz) / 3600) / 24), 1)::int as "days!""#,
        paused_since
    )
    .fetch_one(&mut *tx)
    .await?;
    let polls = extend_open_polls(&mut tx, community, days).await?;
    sqlx::query!(
        "update cs_motions set deadline = deadline + make_interval(days => $2)
         where community_id = $1 and status = 'pending'",
        community as CommunityId,
        days
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "update communities set suspended_at = null where id = $1",
        community as CommunityId
    )
    .execute(&mut *tx)
    .await?;
    record(
        &mut tx,
        community,
        admin,
        "resumed",
        json!({ "days": days }),
    )
    .await?;
    tx.commit().await?;
    Ok(ResumeOutcome {
        days_given_back: days,
        polls_extended: polls,
    })
}

/// Moves the deadline of every open poll `days` later, at the same time of
/// day in Paris, and records each change in the subject's history.
async fn extend_open_polls(
    conn: &mut PgConnection,
    community: CommunityId,
    days: i32,
) -> Result<u64, sqlx::Error> {
    let extended = sqlx::query!(
        r#"with old as (
               select id, deadline from polls
               where community_id = $1 and status = 'open' for update
           )
           update polls p
           set deadline = ((old.deadline at time zone 'Europe/Paris')
                           + make_interval(days => $2)) at time zone 'Europe/Paris'
           from old where p.id = old.id
           returning p.id as "poll: PollId", p.subject_id as "subject: SubjectId",
                     ((old.deadline at time zone 'Europe/Paris')::date - 1)::text as "old!",
                     ((p.deadline at time zone 'Europe/Paris')::date - 1)::text as "new!""#,
        community as CommunityId,
        days
    )
    .fetch_all(&mut *conn)
    .await?;
    for poll in &extended {
        sqlx::query!(
            "insert into subject_events (community_id, subject_id, actor_kind, kind, data)
             values ($1, $2, 'system', 'poll_deadline_changed', $3)",
            community as CommunityId,
            poll.subject as SubjectId,
            json!({ "poll_id": poll.poll, "old": poll.old, "new": poll.new })
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(extended.len() as u64)
}

async fn lock(
    conn: &mut PgConnection,
    subdomain: &str,
) -> Result<(CommunityId, Option<OffsetDateTime>), AdminError> {
    let row = sqlx::query!(
        r#"select id as "id: CommunityId", suspended_at from communities
           where subdomain = $1 for update"#,
        subdomain
    )
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| unknown(subdomain))?;
    Ok((row.id, row.suspended_at))
}

async fn record(
    conn: &mut PgConnection,
    community: CommunityId,
    admin: UserId,
    kind: &str,
    data: serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
         values ($1, 'platform_admin', $2, $3, $4)",
        community as CommunityId,
        admin as UserId,
        kind,
        data
    )
    .execute(conn)
    .await?;
    Ok(())
}

fn unknown(subdomain: &str) -> AdminError {
    AdminError::InvalidInput(format!("no community at {subdomain:?}"))
}

/// Whether `community` is paused.
///
/// # Errors
///
/// Returns the database error.
pub async fn is_paused<'c>(
    executor: impl sqlx::PgExecutor<'c>,
    community: CommunityId,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select suspended_at is not null as "paused!" from communities where id = $1"#,
        community as CommunityId
    )
    .fetch_optional(executor)
    .await
    .map(|paused| paused.unwrap_or(false))
}

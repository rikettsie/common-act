//! The data protection rights of `gdpr.md` (0038): a person downloads
//! their data ([`export`]) and erases their account ([`pages`], or the
//! platform admin on request); the sweeper applies the retention periods
//! ([`retention`]).
//!
//! Erasing never deletes what the register needs: the person's account is
//! anonymized (no email, name or phone numbers left), their memberships
//! are retired, and their votes and comments stay, attached to a household
//! or an author that no longer says who they were (`gdpr.md` §7 and §8).

pub(crate) mod export;
pub(crate) mod pages;
pub(crate) mod retention;

use axum::Router;
use axum::routing::get;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::ids::{CommunityId, MembershipId, UserId};

/// The export and the account erasure pages.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/household/export", get(export::export_my_data))
        .route(
            "/account/delete",
            get(pages::delete_account_page).post(pages::delete_account),
        )
}

/// Why an account is erased, as the community's history records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Erasure {
    /// The person asked, from their household page.
    Request,
    /// The platform admin, on a request received by email.
    PlatformAdmin(UserId),
    /// Three months after the owner's last lot was sold.
    NoLotLeft,
}

impl Erasure {
    fn reason(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::PlatformAdmin(_) => "platform_admin",
            Self::NoLotLeft => "no_lot_left",
        }
    }
}

/// Erases `user`'s whole account: every membership they hold, in every
/// community, then the person. Returns how many memberships were retired,
/// co-members included.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn erase_account(
    conn: &mut PgConnection,
    user: UserId,
    erasure: Erasure,
) -> Result<u64, sqlx::Error> {
    let memberships = sqlx::query!(
        r#"select id as "id: MembershipId", community_id as "community: CommunityId"
           from memberships where user_id = $1 and status <> 'removed'"#,
        user as UserId
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut retired = 0;
    for membership in memberships {
        retired += retire(
            &mut *conn,
            membership.id,
            membership.community,
            user,
            erasure,
        )
        .await?;
    }
    anonymize_if_unused(conn, user).await?;
    Ok(retired)
}

/// Retires one membership, for retention: its person is anonymized too,
/// unless they still belong to another community.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn erase_membership(
    conn: &mut PgConnection,
    membership: MembershipId,
    erasure: Erasure,
) -> Result<(), sqlx::Error> {
    let row = sqlx::query!(
        r#"select community_id as "community: CommunityId", user_id as "user: UserId"
           from memberships where id = $1"#,
        membership as MembershipId
    )
    .fetch_one(&mut *conn)
    .await?;
    retire(&mut *conn, membership, row.community, row.user, erasure).await?;
    anonymize_if_unused(conn, row.user).await
}

/// Retires `membership` and, for an owner, their co-member (`gdpr.md` §7):
/// removed, phone numbers cleared, CS mandate ended, pending links and
/// sessions in that community revoked, and the community's history told.
/// Returns how many memberships were retired.
async fn retire(
    conn: &mut PgConnection,
    membership: MembershipId,
    community: CommunityId,
    requester: UserId,
    erasure: Erasure,
) -> Result<u64, sqlx::Error> {
    let still_there = sqlx::query_scalar!(
        r#"select status <> 'removed' as "still_there!" from memberships where id = $1
           for update"#,
        membership as MembershipId
    )
    .fetch_one(&mut *conn)
    .await?;
    if !still_there {
        return Ok(0);
    }
    // Before the membership is retired: a mandate may only change while
    // its holder is an active member.
    sqlx::query!(
        "update cs_mandates set ended_on = greatest(current_date, ag_date)
         where membership_id = $1 and ended_on is null",
        membership as MembershipId
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update memberships
         set status = 'removed', removed_at = now(), contact_phone_numbers = null,
             do_not_contact = false
         where id = $1",
        membership as MembershipId
    )
    .execute(&mut *conn)
    .await?;
    crate::feedback::unlink_author(&mut *conn, membership).await?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where membership_id = $1 and used_at is null and revoked_at is null",
        membership as MembershipId
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update sessions set revoked_at = now()
         where user_id = (select user_id from memberships where id = $1)
           and community_id = $2 and revoked_at is null",
        membership as MembershipId,
        community as CommunityId
    )
    .execute(&mut *conn)
    .await?;
    let (actor_kind, actor) = match erasure {
        Erasure::Request => ("member", Some(requester)),
        Erasure::PlatformAdmin(admin) => ("platform_admin", Some(admin)),
        Erasure::NoLotLeft => ("system", None),
    };
    sqlx::query!(
        "insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
         values ($1, $2::text::actor_kind, $3, 'account_erased', $4)",
        community as CommunityId,
        actor_kind,
        actor as Option<UserId>,
        json!({ "membership_id": membership, "reason": erasure.reason() })
    )
    .execute(&mut *conn)
    .await?;
    let co_members = sqlx::query!(
        r#"select id as "id: MembershipId", user_id as "user: UserId" from memberships
           where owner_membership_id = $1 and status <> 'removed'"#,
        membership as MembershipId
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut count = 1;
    for co_member in co_members {
        count += Box::pin(retire(
            &mut *conn,
            co_member.id,
            community,
            requester,
            erasure,
        ))
        .await?;
        anonymize_if_unused(&mut *conn, co_member.user).await?;
    }
    Ok(count)
}

/// Anonymizes `user` once no membership holds them any more: no email,
/// name or pending link left, every session closed.
async fn anonymize_if_unused(conn: &mut PgConnection, user: UserId) -> Result<(), sqlx::Error> {
    let still_member = sqlx::query_scalar!(
        r#"select exists (select 1 from memberships
                          where user_id = $1 and status <> 'removed') as "exists!""#,
        user as UserId
    )
    .fetch_one(&mut *conn)
    .await?;
    if still_member {
        return Ok(());
    }
    sqlx::query!(
        "update users set email = null, first_name = null, last_name = null, anonymized_at = now()
         where id = $1 and anonymized_at is null",
        user as UserId
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update sessions set revoked_at = now() where user_id = $1 and revoked_at is null",
        user as UserId
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where user_id = $1 and used_at is null and revoked_at is null",
        user as UserId
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

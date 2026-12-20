//! An owner's voting weight: the general tantièmes of the lots they own at
//! a given instant.

use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::domain::ids::{CommunityId, MembershipId};
use crate::domain::tantiemes::TantiemesTotal;

/// The general tantièmes of the lots `owner` owns in `community` at `at`.
/// Zero if they own nothing then.
///
/// # Errors
///
/// Returns the database error.
pub async fn owner_weight_at<'c>(
    executor: impl PgExecutor<'c>,
    community: CommunityId,
    owner: MembershipId,
    at: OffsetDateTime,
) -> Result<TantiemesTotal, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select coalesce(sum(lt.amount), 0)::bigint as "weight!: TantiemesTotal"
           from lot_ownerships o
           join lot_tantiemes lt on lt.lot_id = o.lot_id
           join tantieme_keys k on k.id = lt.key_id and k.code = 'general'
           where o.community_id = $1 and o.owner_membership_id = $2
             and o.valid_during @> $3::timestamptz"#,
        community as CommunityId,
        owner as MembershipId,
        at
    )
    .fetch_one(executor)
    .await
}

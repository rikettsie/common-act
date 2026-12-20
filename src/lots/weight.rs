//! An owner's voting weight: the general tantièmes of the lots they own at
//! a given instant.

use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::domain::ids::{CommunityId, MembershipId};
use crate::domain::tantiemes::{Tantiemes, TantiemesTotal};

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

/// A lot an owner owns today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedLot {
    /// The lot's number.
    pub number: String,
    /// Its general tantièmes.
    pub tantiemes: Tantiemes,
}

/// The lots `owner` owns now, with their general tantièmes, in a natural
/// order (2 before 10).
///
/// # Errors
///
/// Returns the database error.
pub async fn current_lots_of<'c>(
    executor: impl PgExecutor<'c>,
    owner: MembershipId,
) -> Result<Vec<OwnedLot>, sqlx::Error> {
    sqlx::query_as!(
        OwnedLot,
        r#"select l.number, lt.amount as "tantiemes: Tantiemes"
           from lot_ownerships o
           join lots l on l.id = o.lot_id
           join lot_tantiemes lt on lt.lot_id = l.id
           join tantieme_keys k on k.id = lt.key_id and k.code = 'general'
           where o.owner_membership_id = $1 and o.valid_during @> now()
           order by substring(l.number from '^[0-9]+')::bigint nulls last, l.number"#,
        owner as MembershipId
    )
    .fetch_all(executor)
    .await
}

//! What the CS decides by majority (decisions.md): certifying a poll
//! result (0030) and abandoning a subject (0031). Each CS member in office
//! approves or refuses once, for good; the majority is frozen when the
//! motion opens.

use sqlx::PgConnection;

use crate::domain::ids::{CommunityId, CsMotionId, MembershipId};
use crate::error::AppError;

/// Days a motion stays open, after the day it opens (decisions.md).
pub(crate) const MOTION_DAYS: i32 = 7;

/// How a motion stands after a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resolution {
    Approved,
    Rejected,
    Pending,
}

/// Approved at the majority; rejected once refusals leave too few CS
/// members to reach it, so an even CS cannot stall.
pub(crate) fn resolution(cs_size: i16, majority: i16, approvals: i64, refusals: i64) -> Resolution {
    let majority = i64::from(majority);
    if approvals >= majority {
        Resolution::Approved
    } else if refusals > i64::from(cs_size) - majority {
        Resolution::Rejected
    } else {
        Resolution::Pending
    }
}

/// Whether `member` already decided on `motion`.
pub(crate) async fn already_decided(
    conn: &mut PgConnection,
    motion: CsMotionId,
    member: MembershipId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from cs_motion_votes
                          where motion_id = $1 and membership_id = $2) as "exists!""#,
        motion as CsMotionId,
        member as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// Records `member`'s decision on `motion`; a refusal carries its reason.
pub(crate) async fn record_decision(
    conn: &mut PgConnection,
    community: CommunityId,
    motion: CsMotionId,
    member: MembershipId,
    approve: bool,
    reason: Option<&str>,
) -> Result<(), AppError> {
    sqlx::query!(
        "insert into cs_motion_votes (motion_id, membership_id, community_id, approve, reason)
         values ($1, $2, $3, $4, $5)",
        motion as CsMotionId,
        member as MembershipId,
        community as CommunityId,
        approve,
        reason
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Approvals and refusals on `motion` so far.
pub(crate) async fn tally(
    conn: &mut PgConnection,
    motion: CsMotionId,
) -> Result<(i64, i64), AppError> {
    let row = sqlx::query!(
        r#"select count(*) filter (where approve) as "approvals!",
                  count(*) filter (where not approve) as "refusals!"
           from cs_motion_votes where motion_id = $1"#,
        motion as CsMotionId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok((row.approvals, row.refusals))
}

/// Settles `motion` as approved or rejected.
pub(crate) async fn settle(
    conn: &mut PgConnection,
    motion: CsMotionId,
    approved: bool,
) -> Result<(), AppError> {
    sqlx::query!(
        "update cs_motions
         set status = case when $2 then 'approved'::cs_motion_status
                           else 'rejected'::cs_motion_status end,
             resolved_at = now()
         where id = $1",
        motion as CsMotionId,
        approved
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(cs_size: i16, approvals: i64, refusals: i64) -> Resolution {
        resolution(cs_size, cs_size / 2 + 1, approvals, refusals)
    }

    #[test]
    fn a_motion_passes_at_the_majority_and_fails_once_it_is_out_of_reach() {
        assert_eq!(decide(5, 3, 0), Resolution::Approved);
        assert_eq!(decide(5, 2, 2), Resolution::Pending);
        assert_eq!(decide(5, 0, 3), Resolution::Rejected);
        assert_eq!(decide(4, 1, 1), Resolution::Pending);
        assert_eq!(decide(4, 0, 2), Resolution::Rejected);
        assert_eq!(decide(1, 1, 0), Resolution::Approved);
        assert_eq!(decide(1, 0, 1), Resolution::Rejected);
    }
}

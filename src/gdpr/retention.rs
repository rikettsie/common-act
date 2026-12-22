//! The retention periods of `gdpr.md` §7, applied by the sweeper (0038):
//! a former owner is erased three months after their last lot was sold; a
//! subject abandoned two years ago is purged, files included.
//!
//! An unanswered invitation needs no rule here: its link expires after 14
//! days and it is reminded once, so nobody is contacted again anyway.

use sqlx::{PgConnection, PgPool};

use crate::domain::ids::{MembershipId, SubjectId};
use crate::gdpr::{Erasure, erase_membership};
use crate::storage::{Storage, StorageKey};

/// Months an owner without any lot keeps their account.
const MONTHS_AFTER_LAST_LOT: i32 = 3;
/// Years an abandoned subject is kept.
const YEARS_AFTER_ABANDONMENT: i32 = 2;

/// Erases every owner whose last lot was sold three
/// months before `now`, and returns how many. Owners who never held a lot
/// (a CS member before the lots are imported, say) are left alone.
///
/// # Errors
///
/// Returns the database error.
pub async fn erase_former_owners(
    conn: &mut PgConnection,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let former = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from memberships m
           where m.role = 'owner' and m.status <> 'removed'
             and not exists (select 1 from lot_ownerships o
                             where o.owner_membership_id = m.id and o.valid_during @> $1::timestamptz)
             and (select max(upper(o.valid_during)) from lot_ownerships o
                  where o.owner_membership_id = m.id)
                 <= $1::timestamptz - make_interval(months => $2)"#,
        now,
        MONTHS_AFTER_LAST_LOT
    )
    .fetch_all(&mut *conn)
    .await?;
    for membership in &former {
        erase_membership(&mut *conn, *membership, Erasure::NoLotLeft).await?;
    }
    Ok(former.len() as u64)
}

/// Purges every subject abandoned two years before
/// `now`, each in a transaction of its own through the SQL function
/// `purge_abandoned_subject`, then removes its files from `storage`.
/// Returns how many subjects were purged.
///
/// # Errors
///
/// Returns the database error.
pub async fn purge_abandoned_subjects(
    db: &PgPool,
    storage: &impl Storage,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let due = sqlx::query_scalar!(
        r#"select id as "id: SubjectId" from subjects
           where status = 'abandoned' and closed_at <= $1::timestamptz - make_interval(years => $2)"#,
        now,
        YEARS_AFTER_ABANDONMENT
    )
    .fetch_all(db)
    .await?;
    for subject in &due {
        let mut tx = db.begin().await?;
        let keys = sqlx::query_scalar!(
            r#"select purge_abandoned_subject as "key!" from purge_abandoned_subject($1)"#,
            *subject as SubjectId
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        for key in keys.iter().filter_map(|key| StorageKey::parse(key)) {
            if let Err(error) = storage.delete(&key).await {
                tracing::error!(%error, "purged subject's file not removed from storage");
            }
        }
    }
    Ok(due.len() as u64)
}

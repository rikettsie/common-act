//! A pending subject's two ways out in this version: a CS member validates
//! it (`open`, email 05 to every member, or for a private subject to its
//! author, participants and the CS), or its author withdraws it.
//! Refusing a subject is an abandonment by a CS majority (0031).

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::SubjectStatus;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::jobs::job::{Job, SubjectEmail, enqueue_job};
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{Viewer, cs_size};

/// A pending subject, locked for the change.
struct Pending {
    author: MembershipId,
}

/// Locks `subject` if it is still pending in `community`; `None` once it
/// has moved on (validated or withdrawn meanwhile), so a second press
/// changes nothing.
async fn lock_pending(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<Option<Pending>, AppError> {
    let row = sqlx::query!(
        r#"select status as "status: SubjectStatus",
                  author_membership_id as "author: MembershipId"
           from subjects
           where id = $1 and community_id = $2
           for update"#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    Ok((row.status == SubjectStatus::Pending).then_some(Pending { author: row.author }))
}

fn back_to(subject: SubjectId) -> Response {
    Redirect::to(&format!("/subjects/{subject}")).into_response()
}

/// `POST /subjects/{subject_id}/validate`: a CS member opens the subject.
pub(crate) async fn validate_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    let Some(pending) = lock_pending(&mut tx, community.id, subject).await? else {
        return Ok(back_to(subject));
    };
    if pending.author == viewer.membership_id && cs_size(&mut tx, community.id).await? > 1 {
        return Err(AppError::Forbidden);
    }
    sqlx::query!(
        "update subjects set status = 'open', opened_at = now(), opened_by_membership_id = $2,
             updated_at = now()
         where id = $1",
        subject as SubjectId,
        viewer.membership_id as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::Validated,
        json!({}),
    )
    .await
    .map_err(AppError::internal)?;
    tell_who_sees_it(&mut tx, community.id, subject).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("subject validated");
    Ok(back_to(subject))
}

/// Queues email 05 for every active owner and co-member who may see the
/// now open subject: all of them for a public subject; its author, its
/// participants and the CS for a private one. Its author gets the short
/// variant, chosen at send time.
async fn tell_who_sees_it(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<(), AppError> {
    let members = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from memberships m join subjects s on s.id = $2
           where m.community_id = $1 and m.status = 'active'
             and m.role in ('owner', 'co_member')
             and (s.visibility = 'public'
                  or m.id = s.author_membership_id
                  or exists (select 1 from subject_participants p
                             where p.subject_id = s.id and p.membership_id = m.id)
                  or exists (select 1 from cs_mandates c
                             where c.membership_id = m.id and c.ended_on is null))"#,
        community as CommunityId,
        subject as SubjectId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    for recipient in members {
        let job = Job::SubjectOpenedEmail(SubjectEmail {
            community_id: community,
            subject_id: subject,
            recipient,
        });
        let dedup = format!("subject_opened:{subject}:{recipient}");
        enqueue_job(&mut *conn, &job, Some(&dedup))
            .await
            .map_err(AppError::internal)?;
    }
    Ok(())
}

/// `POST /subjects/{subject_id}/withdraw`: the author withdraws their
/// pending subject.
pub(crate) async fn withdraw_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let Some(pending) = lock_pending(&mut tx, community.id, subject).await? else {
        return Ok(back_to(subject));
    };
    if pending.author != viewer.membership_id {
        // A pending subject is hidden from members outside the CS: do not
        // even confirm it exists.
        return Err(if viewer.is_cs {
            AppError::Forbidden
        } else {
            AppError::NotFound
        });
    }
    sqlx::query!(
        "update subjects set status = 'withdrawn', closed_at = now(), updated_at = now()
         where id = $1",
        subject as SubjectId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::Withdrawn,
        json!({}),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("subject withdrawn");
    Ok(back_to(subject))
}

//! Certifying a closed poll's result (0030). Each CS member in office
//! certifies, or refuses with a reason; their decision is final. The
//! motion is approved once certifications reach the majority frozen at the
//! closing, and fails once that is out of reach. Either way every member
//! is told (email 10 or 11). CS members who have not decided are reminded
//! on days 3 and 6 (email 09).

use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{DecisionOutcome, PollOutcome};
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::error::AppError;
use crate::jobs::job::{Job, PollEmail, enqueue_job};
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{PageExtras, Viewer, render_subject_page, visible_subject};

/// The longest reason for refusing, as the database allows.
const MAX_REASON_CHARS: usize = 2000;

/// Days after the closing day when undecided CS members are reminded.
const REMINDER_DAYS: [i32; 2] = [3, 6];

/// The CS member's decision, as the form sends it.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct CertificationForm {
    decision: String,
    #[serde(default)]
    pub(crate) reason: String,
}

/// The certification motion waiting on a subject.
struct PendingMotion {
    id: uuid::Uuid,
    poll: PollId,
    cs_size: i16,
    majority: i16,
}

/// How the motion stands after a decision.
enum Resolution {
    Certified,
    NotCertified,
    Pending,
}

/// Certified at the majority; not certified once refusals leave too few
/// CS members to reach it.
fn resolution(cs_size: i16, majority: i16, approvals: i64, refusals: i64) -> Resolution {
    let majority = i64::from(majority);
    if approvals >= majority {
        Resolution::Certified
    } else if refusals > i64::from(cs_size) - majority {
        Resolution::NotCertified
    } else {
        Resolution::Pending
    }
}

/// `POST /subjects/{subject_id}/poll/certification`.
pub(crate) async fn decide_certification(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<CertificationForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    let approve = match form.decision.as_str() {
        "certify" => true,
        "refuse" => false,
        _ => {
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, "Décision inconnue.").into_response());
        }
    };
    let reason = form.reason.trim();
    let refusal_error = if approve {
        None
    } else if reason.is_empty() {
        Some(
            "Indiquez pourquoi vous refusez de certifier : le motif sera montré à tous les membres.",
        )
    } else if reason.chars().count() > MAX_REASON_CHARS {
        Some("Le motif dépasse 2 000 caractères.")
    } else {
        None
    };
    if let Some(error) = refusal_error {
        drop(tx);
        let extras = PageExtras {
            certification_error: Some(error.to_owned()),
            certification_draft: form.reason,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    let Some(motion) = pending_motion(&mut tx, community.id, subject).await? else {
        return Ok((
            StatusCode::CONFLICT,
            "Ce résultat n'attend plus de certification.",
        )
            .into_response());
    };
    if already_decided(&mut tx, motion.id, viewer.membership_id).await? {
        return Ok((
            StatusCode::CONFLICT,
            "Vous vous êtes déjà prononcé sur ce résultat.",
        )
            .into_response());
    }
    let reason = (!approve).then_some(reason);
    record_decision(
        &mut tx,
        community.id,
        &motion,
        viewer.membership_id,
        approve,
        reason,
    )
    .await?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::CsMotionVote,
        json!({ "motion_id": motion.id, "approve": approve, "reason": reason }),
    )
    .await
    .map_err(AppError::internal)?;
    let (approvals, refusals) = tally(&mut tx, motion.id).await?;
    match resolution(motion.cs_size, motion.majority, approvals, refusals) {
        Resolution::Certified => certify(&mut tx, community.id, subject, &motion).await?,
        Resolution::NotCertified => refuse(&mut tx, community.id, subject, &motion).await?,
        Resolution::Pending => {}
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#poll")).into_response())
}

async fn pending_motion(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<Option<PendingMotion>, AppError> {
    let row = sqlx::query!(
        r#"select id, poll_id as "poll!: PollId", cs_size, majority_required
           from cs_motions
           where subject_id = $1 and community_id = $2 and kind = 'poll_certification'
             and status = 'pending'
           for update"#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| PendingMotion {
        id: row.id,
        poll: row.poll,
        cs_size: row.cs_size,
        majority: row.majority_required,
    }))
}

async fn already_decided(
    conn: &mut PgConnection,
    motion: uuid::Uuid,
    member: MembershipId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from cs_motion_votes
                          where motion_id = $1 and membership_id = $2) as "exists!""#,
        motion,
        member as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

async fn record_decision(
    conn: &mut PgConnection,
    community: CommunityId,
    motion: &PendingMotion,
    member: MembershipId,
    approve: bool,
    reason: Option<&str>,
) -> Result<(), AppError> {
    sqlx::query!(
        "insert into cs_motion_votes (motion_id, membership_id, community_id, approve, reason)
         values ($1, $2, $3, $4, $5)",
        motion.id,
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

async fn tally(conn: &mut PgConnection, motion: uuid::Uuid) -> Result<(i64, i64), AppError> {
    let row = sqlx::query!(
        r#"select count(*) filter (where approve) as "approvals!",
                  count(*) filter (where not approve) as "refusals!"
           from cs_motion_votes where motion_id = $1"#,
        motion
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok((row.approvals, row.refusals))
}

/// The motion passed: the poll is certified and the subject decided.
async fn certify(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    motion: &PendingMotion,
) -> Result<(), AppError> {
    settle_motion(&mut *conn, motion, "approved").await?;
    let outcome = sqlx::query_scalar!(
        r#"update polls set status = 'certified', certified_at = now() where id = $1
           returning outcome as "outcome!: PollOutcome""#,
        motion.poll as PollId
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let decision = match outcome {
        PollOutcome::Adopted => DecisionOutcome::Adopted,
        PollOutcome::Rejected | PollOutcome::RejectedNoVotes => DecisionOutcome::Rejected,
    };
    sqlx::query!(
        "update subjects set status = 'decided', decision_outcome = $2, closed_at = now()
         where id = $1",
        subject as SubjectId,
        decision as DecisionOutcome
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    system_event(&mut *conn, community, subject, "certified", motion.poll).await?;
    tell_members(
        conn,
        community,
        motion.poll,
        Job::PollCertifiedEmail,
        "poll_certified",
    )
    .await
}

/// The motion failed: the poll is not certified; the subject stays open.
async fn refuse(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    motion: &PendingMotion,
) -> Result<(), AppError> {
    settle_motion(&mut *conn, motion, "rejected").await?;
    sqlx::query!(
        "update polls set status = 'not_certified' where id = $1",
        motion.poll as PollId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    system_event(&mut *conn, community, subject, "not_certified", motion.poll).await?;
    tell_members(
        conn,
        community,
        motion.poll,
        Job::PollNotCertifiedEmail,
        "poll_not_certified",
    )
    .await
}

async fn settle_motion(
    conn: &mut PgConnection,
    motion: &PendingMotion,
    status: &str,
) -> Result<(), AppError> {
    sqlx::query!(
        "update cs_motions set status = $2::text::cs_motion_status, resolved_at = now()
         where id = $1",
        motion.id,
        status
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

async fn system_event(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    kind: &str,
    poll: PollId,
) -> Result<(), AppError> {
    sqlx::query!(
        "insert into subject_events (community_id, subject_id, actor_kind, kind, data)
         values ($1, $2, 'system', $3, $4)",
        community as CommunityId,
        subject as SubjectId,
        kind,
        json!({ "poll_id": poll })
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Queues `email` for every active owner and co-member.
async fn tell_members(
    conn: &mut PgConnection,
    community: CommunityId,
    poll: PollId,
    email: fn(PollEmail) -> Job,
    dedup_prefix: &str,
) -> Result<(), AppError> {
    let members = sqlx::query_scalar!(
        r#"select id as "id: MembershipId" from memberships
           where community_id = $1 and status = 'active' and role in ('owner', 'co_member')"#,
        community as CommunityId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    for member in members {
        let job = email(PollEmail {
            community_id: community,
            poll_id: poll,
            recipient: member,
        });
        enqueue_job(
            &mut *conn,
            &job,
            Some(&format!("{dedup_prefix}:{poll}:{member}")),
        )
        .await
        .map_err(AppError::internal)?;
    }
    Ok(())
}

/// Queues email 09 for every CS member in office who has not decided on a
/// pending certification, from 9:00 in Paris on the 3rd and the 6th day
/// after the closing day; only the latest of the two is sent if both are
/// due, and once per person and reminder day.
///
/// # Errors
///
/// Returns the database error.
pub async fn queue_certification_reminders(
    conn: &mut PgConnection,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let due = sqlx::query!(
        r#"select m.id as "motion!", m.poll_id as "poll!: PollId",
                  m.community_id as "community!: CommunityId",
                  c.membership_id as "recipient!: MembershipId", r.day as "day!"
           from cs_motions m
           join polls p on p.id = m.poll_id
           cross join lateral (
               select max(d) as day from unnest($2::int[]) d
               where $1 >= ((((p.closed_at at time zone 'Europe/Paris')::date + d)::timestamp
                             + time '09:00') at time zone 'Europe/Paris')
           ) r
           join cs_mandates c on c.community_id = m.community_id and c.ended_on is null
           join memberships cm on cm.id = c.membership_id and cm.status = 'active'
           where m.kind = 'poll_certification' and m.status = 'pending'
             and m.deadline > $1 and r.day is not null
             and not exists (select 1 from cs_motion_votes v
                             where v.motion_id = m.id and v.membership_id = c.membership_id)"#,
        now,
        &REMINDER_DAYS[..]
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut queued = 0;
    for reminder in &due {
        let job = Job::CertificationReminderEmail(PollEmail {
            community_id: reminder.community,
            poll_id: reminder.poll,
            recipient: reminder.recipient,
        });
        let dedup = format!(
            "certification_reminder:{}:{}:{}",
            reminder.motion, reminder.day, reminder.recipient
        );
        if enqueue_job(&mut *conn, &job, Some(&dedup)).await?.is_some() {
            queued += 1;
        }
    }
    Ok(queued)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(cs_size: i16, approvals: i64, refusals: i64) -> Resolution {
        resolution(cs_size, cs_size / 2 + 1, approvals, refusals)
    }

    #[test]
    fn a_motion_passes_at_the_majority_and_fails_once_it_is_out_of_reach() {
        assert!(matches!(decide(5, 3, 0), Resolution::Certified));
        assert!(matches!(decide(5, 2, 2), Resolution::Pending));
        assert!(matches!(decide(5, 0, 3), Resolution::NotCertified));
        assert!(matches!(decide(4, 1, 1), Resolution::Pending));
        assert!(matches!(decide(4, 0, 2), Resolution::NotCertified));
        assert!(matches!(decide(1, 1, 0), Resolution::Certified));
        assert!(matches!(decide(1, 0, 1), Resolution::NotCertified));
    }
}

//! Ending a subject without a decision (0031). Closing is light and
//! neutral: the author or one CS member closes an open subject, with an
//! optional note, and either of them can reopen it. Abandoning is heavier:
//! a CS member proposes it with a reason, a CS majority settles it, and the
//! author is told.

use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::cs::motions::{
    MOTION_DAYS, Resolution, already_decided, record_decision, resolution, settle, tally,
};
use crate::domain::enums::SubjectStatus;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::jobs::job::{Job, SubjectEmail, enqueue_job};
use crate::lots::list::display_name;
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{
    PageExtras, ShownSubject, Viewer, render_subject_page, visible_subject,
};

/// The longest closing note.
const MAX_NOTE_CHARS: usize = 500;
/// The longest reason to abandon, or to oppose abandoning.
const MAX_REASON_CHARS: usize = 2000;

/// Whether `viewer` may close `subject` now, a running poll or motion
/// aside: its author or a CS member, on an open subject.
pub(crate) fn may_close(viewer: Viewer, subject: &ShownSubject) -> bool {
    (subject.author_id == viewer.membership_id || viewer.is_cs)
        && subject.status == SubjectStatus::Open
}

/// Whether `viewer` may reopen `subject`: the same people, on a closed one.
pub(crate) fn may_reopen(viewer: Viewer, subject: &ShownSubject) -> bool {
    (subject.author_id == viewer.membership_id || viewer.is_cs)
        && subject.status == SubjectStatus::Closed
}

/// Whether `viewer` may propose abandoning `subject`, a running poll or
/// motion aside: a CS member, on a pending or open subject.
pub(crate) fn may_propose_abandonment(viewer: Viewer, subject: &ShownSubject) -> bool {
    viewer.is_cs && matches!(subject.status, SubjectStatus::Pending | SubjectStatus::Open)
}

/// Whether a poll runs on `subject` (open, or waiting for the CS), or a
/// CS motion is pending on it: then it can be neither closed nor abandoned.
pub(crate) async fn is_busy(conn: &mut PgConnection, subject: SubjectId) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from polls
                          where subject_id = $1 and status in ('open', 'closed'))
                  or exists (select 1 from cs_motions
                             where subject_id = $1 and status = 'pending') as "busy!""#,
        subject as SubjectId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

fn busy() -> Response {
    (
        StatusCode::CONFLICT,
        "Un scrutin ou une décision du conseil syndical est en cours sur ce sujet.",
    )
        .into_response()
}

fn back_to(subject: SubjectId) -> Response {
    Redirect::to(&format!("/subjects/{subject}")).into_response()
}

/// The closing form.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct CloseForm {
    #[serde(default)]
    note: String,
}

/// `POST /subjects/{subject_id}/close`.
pub(crate) async fn close_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<CloseForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !may_close(viewer, &shown) {
        return Err(AppError::Forbidden);
    }
    let note = form.note.trim();
    if note.chars().count() > MAX_NOTE_CHARS {
        drop(tx);
        let extras = PageExtras {
            closing_error: Some("Le mot de clôture dépasse 500 caractères.".to_owned()),
            closing_draft: form.note,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    if is_busy(&mut tx, subject).await? {
        return Ok(busy());
    }
    let note = (!note.is_empty()).then_some(note);
    sqlx::query!(
        "update subjects set status = 'closed', closed_at = now(), closing_note = $2,
                             updated_at = now()
         where id = $1",
        subject as SubjectId,
        note
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::Closed,
        json!({ "note": note }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(back_to(subject))
}

/// `POST /subjects/{subject_id}/reopen`.
pub(crate) async fn reopen_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !may_reopen(viewer, &shown) {
        return Err(AppError::Forbidden);
    }
    sqlx::query!(
        "update subjects set status = 'open', closed_at = null, closing_note = null,
                             updated_at = now()
         where id = $1 and status = 'closed'",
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
        SubjectEvent::Reopened,
        json!({}),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(back_to(subject))
}

/// The reason given for a motion, or for opposing it.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct ReasonForm {
    #[serde(default)]
    decision: String,
    #[serde(default)]
    reason: String,
}

/// Why `reason` is refused, if it is.
fn reason_error(reason: &str, missing: &str) -> Option<String> {
    if reason.is_empty() {
        Some(missing.to_owned())
    } else if reason.chars().count() > MAX_REASON_CHARS {
        Some("Le motif dépasse 2 000 caractères.".to_owned())
    } else {
        None
    }
}

/// `POST /subjects/{subject_id}/abandon`: a CS member proposes abandoning
/// the subject; the proposal counts as their approval.
pub(crate) async fn propose_abandonment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<ReasonForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !may_propose_abandonment(viewer, &shown) {
        return Err(AppError::Forbidden);
    }
    let reason = form.reason.trim();
    if let Some(error) = reason_error(
        reason,
        "Indiquez pourquoi abandonner ce sujet : le motif sera montré aux membres.",
    ) {
        drop(tx);
        let extras = PageExtras {
            abandon_error: Some(error),
            abandon_draft: form.reason,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    if is_busy(&mut tx, subject).await? {
        return Ok(busy());
    }
    let motion = sqlx::query_scalar!(
        "insert into cs_motions (community_id, subject_id, kind, cs_size, majority_required,
                                 proposal_reason, created_by, deadline)
         select $1, $2, 'subject_abandonment', count(*)::smallint, (count(*) / 2 + 1)::smallint,
                $3, $4,
                (((now() at time zone 'Europe/Paris')::date + $5::int + 1)::timestamp
                 at time zone 'Europe/Paris')
         from cs_mandates c join memberships m on m.id = c.membership_id
         where c.community_id = $1 and c.ended_on is null and m.status = 'active'
         returning id",
        community.id as CommunityId,
        subject as SubjectId,
        reason,
        viewer.membership_id as MembershipId,
        MOTION_DAYS
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::CsMotionOpened,
        json!({ "motion_id": motion, "kind": "subject_abandonment", "reason": reason }),
    )
    .await
    .map_err(AppError::internal)?;
    decide(
        &mut tx,
        community.id,
        subject,
        motion,
        viewer.membership_id,
        true,
        None,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(back_to(subject))
}

/// `POST /subjects/{subject_id}/abandon/vote`: another CS member approves
/// or opposes, with a reason to oppose.
pub(crate) async fn decide_abandonment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<ReasonForm>,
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
        "approve" => true,
        "oppose" => false,
        _ => {
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, "Décision inconnue.").into_response());
        }
    };
    let reason = form.reason.trim();
    if !approve
        && let Some(error) = reason_error(
            reason,
            "Indiquez pourquoi vous vous opposez à l'abandon : le motif sera montré aux membres.",
        )
    {
        drop(tx);
        let extras = PageExtras {
            abandon_vote_error: Some(error),
            abandon_vote_draft: form.reason,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    let Some(motion) = sqlx::query_scalar!(
        "select id from cs_motions
         where subject_id = $1 and community_id = $2 and kind = 'subject_abandonment'
           and status = 'pending'
         for update",
        subject as SubjectId,
        community.id as CommunityId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    else {
        return Ok((
            StatusCode::CONFLICT,
            "Aucun abandon n'est proposé sur ce sujet.",
        )
            .into_response());
    };
    if already_decided(&mut tx, motion, viewer.membership_id).await? {
        return Ok((
            StatusCode::CONFLICT,
            "Vous vous êtes déjà prononcé sur cet abandon.",
        )
            .into_response());
    }
    let reason = (!approve).then_some(reason);
    decide(
        &mut tx,
        community.id,
        subject,
        motion,
        viewer.membership_id,
        approve,
        reason,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(back_to(subject))
}

/// Records a CS member's decision on the abandonment `motion`, then
/// settles it if the majority is reached or out of reach.
async fn decide(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    motion: Uuid,
    member: MembershipId,
    approve: bool,
    reason: Option<&str>,
) -> Result<(), AppError> {
    record_decision(&mut *conn, community, motion, member, approve, reason).await?;
    record_subject_event(
        &mut *conn,
        community,
        subject,
        member,
        SubjectEvent::CsMotionVote,
        json!({ "motion_id": motion, "kind": "subject_abandonment", "approve": approve,
                "reason": reason }),
    )
    .await
    .map_err(AppError::internal)?;
    let size = sqlx::query!(
        "select cs_size, majority_required from cs_motions where id = $1",
        motion
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let (approvals, refusals) = tally(&mut *conn, motion).await?;
    match resolution(size.cs_size, size.majority_required, approvals, refusals) {
        Resolution::Approved => abandon(conn, community, subject, motion).await,
        Resolution::Rejected => settle(conn, motion, false).await,
        Resolution::Pending => Ok(()),
    }
}

/// The motion passed: the subject is abandoned with the proposal's reason,
/// and its author is told.
async fn abandon(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    motion: Uuid,
) -> Result<(), AppError> {
    settle(&mut *conn, motion, true).await?;
    let author = sqlx::query_scalar!(
        r#"update subjects
           set status = 'abandoned', closed_at = now(), updated_at = now(),
               abandon_reason = (select proposal_reason from cs_motions where id = $2)
           where id = $1
           returning author_membership_id as "author: MembershipId""#,
        subject as SubjectId,
        motion
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "insert into subject_events (community_id, subject_id, actor_kind, kind, data)
         values ($1, $2, 'system', 'abandoned', $3)",
        community as CommunityId,
        subject as SubjectId,
        json!({ "motion_id": motion })
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let job = Job::SubjectAbandonedEmail(SubjectEmail {
        community_id: community,
        subject_id: subject,
        recipient: author,
    });
    enqueue_job(
        conn,
        &job,
        Some(&format!("subject_abandoned:{subject}:{author}")),
    )
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// A proposed abandonment, as the subject page shows it.
#[derive(Debug, Clone)]
pub(crate) struct Abandonment {
    pub(crate) proposer: String,
    pub(crate) proposed_on: String,
    pub(crate) reason: String,
    /// The last day to decide, as « 12/01/2027 ».
    pub(crate) last_day: String,
    pub(crate) approvals: i64,
    pub(crate) majority: i16,
    /// Reasons given against it so far.
    pub(crate) oppositions: Vec<String>,
    /// The viewer's own decision, if they made one.
    pub(crate) own_decision: Option<&'static str>,
    /// Whether the viewer, on the CS, may still decide.
    pub(crate) viewer_may_decide: bool,
}

impl Abandonment {
    /// « 1 approbation sur les 2 nécessaires ».
    pub(crate) fn progress(&self) -> String {
        let noun = if self.approvals == 1 {
            "approbation"
        } else {
            "approbations"
        };
        format!(
            "{} {noun} sur les {} nécessaires",
            self.approvals, self.majority
        )
    }
}

/// The abandonment pending on `subject`, if any, as `cs_member` (the
/// viewer, if on the CS) sees it.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn pending_abandonment(
    conn: &mut PgConnection,
    subject: SubjectId,
    cs_member: Option<MembershipId>,
) -> Result<Option<Abandonment>, AppError> {
    let Some(row) = sqlx::query!(
        r#"select u.first_name, u.last_name, m.proposal_reason as "reason!",
                  m.majority_required,
                  to_char(m.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "proposed_on!",
                  to_char((m.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  (select count(*) from cs_motion_votes v
                   where v.motion_id = m.id and v.approve) as "approvals!",
                  array(select v.reason from cs_motion_votes v
                        where v.motion_id = m.id and not v.approve and v.reason is not null
                        order by v.cast_at) as "oppositions!",
                  own.approve as "own_approve?"
           from cs_motions m
           join memberships pm on pm.id = m.created_by
           join users u on u.id = pm.user_id
           left join cs_motion_votes own on own.motion_id = m.id and own.membership_id = $2
           where m.subject_id = $1 and m.kind = 'subject_abandonment' and m.status = 'pending'"#,
        subject as SubjectId,
        cs_member as Option<MembershipId>
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    else {
        return Ok(None);
    };
    let own_decision = row.own_approve.map(|approve| {
        if approve {
            "Vous avez approuvé cet abandon."
        } else {
            "Vous vous êtes opposé à cet abandon."
        }
    });
    Ok(Some(Abandonment {
        proposer: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
        proposed_on: row.proposed_on,
        reason: row.reason,
        last_day: row.last_day,
        approvals: row.approvals,
        majority: row.majority_required,
        oppositions: row.oppositions,
        viewer_may_decide: cs_member.is_some() && own_decision.is_none(),
        own_decision,
    }))
}

/// The ending section of a subject page: closing, reopening and
/// abandoning, and an abandonment under way.
pub(crate) struct EndingSection {
    pub(crate) can_close: bool,
    pub(crate) can_reopen: bool,
    pub(crate) can_propose_abandonment: bool,
    pub(crate) abandonment: Option<Abandonment>,
}

/// The ending section of `subject`, as `viewer` sees it (`cs_member`: their
/// membership if they are on the CS).
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn ending_section(
    conn: &mut PgConnection,
    viewer: Viewer,
    subject: &ShownSubject,
    cs_member: Option<MembershipId>,
) -> Result<EndingSection, AppError> {
    let busy = is_busy(&mut *conn, subject.id).await?;
    Ok(EndingSection {
        can_close: !busy && may_close(viewer, subject),
        can_reopen: may_reopen(viewer, subject),
        can_propose_abandonment: !busy && may_propose_abandonment(viewer, subject),
        abandonment: pending_abandonment(&mut *conn, subject.id, cs_member).await?,
    })
}

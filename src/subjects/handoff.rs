//! Handing an adopted decision to the Syndic (0032). A CS member writes the
//! precise request and hands the decision over; every Syndic contact gets
//! email 12 with personal links. The Syndic then acknowledges it and
//! reports it done, from those links; the CS may record either step for
//! them, when the Syndic answers by email or phone. Each step is told
//! (email 13): to the author and the CS, and to every member once done.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;
use time::Date;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{DecisionOutcome, SubjectStatus};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId, SyndicHandoffId};
use crate::error::{AppError, DomainError};
use crate::jobs::job::{Job, SubjectEmail, enqueue_job};
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::outside::{iso_date, today_in_paris};
use crate::subjects::view::{
    PageExtras, ShownSubject, Viewer, render_subject_page, visible_subject,
};

/// The longest request to the Syndic, as the database allows.
const MAX_REQUEST_CHARS: usize = 5000;
/// The longest comment the Syndic leaves with a step.
pub(crate) const MAX_COMMENT_CHARS: usize = 10000;

/// What the Syndic reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyndicStep {
    Acknowledged,
    Done,
}

impl SyndicStep {
    /// The step a form names.
    pub(crate) fn from_form(action: &str) -> Option<Self> {
        match action {
            "acknowledge" => Some(Self::Acknowledged),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

/// Who records a step: the Syndic from their link, or a CS member for them.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Recorder {
    Syndic(MembershipId),
    Cs(MembershipId),
}

/// Whether `viewer` may hand `subject` over: a CS member, on an adopted
/// decision.
pub(crate) fn may_hand_over(viewer: Viewer, subject: &ShownSubject) -> bool {
    viewer.is_cs
        && subject.status == SubjectStatus::Decided
        && subject.outcome == Some(DecisionOutcome::Adopted)
        && !subject.done_outside
}

/// A handoff, as the subject page shows it.
#[derive(Debug, Clone)]
pub(crate) struct Handoff {
    pub(crate) request: String,
    pub(crate) handed_by: String,
    pub(crate) handed_on: String,
    pub(crate) acknowledged_on: Option<String>,
    pub(crate) done_on: Option<String>,
}

/// The handoff of `subject`, if it was handed over.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn handoff_of(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<Option<Handoff>, AppError> {
    let row = sqlx::query!(
        r#"select h.request_text, u.first_name, u.last_name,
                  to_char(h.handed_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "handed_on!",
                  to_char(h.acknowledged_at at time zone 'Europe/Paris', 'DD/MM/YYYY')
                      as acknowledged_on,
                  to_char(h.done_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as done_on
           from syndic_handoffs h
           join memberships m on m.id = h.handed_by_membership_id
           join users u on u.id = m.user_id
           where h.subject_id = $1"#,
        subject as SubjectId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| Handoff {
        request: row.request_text,
        handed_by: crate::lots::list::display_name(
            row.first_name.as_deref(),
            row.last_name.as_deref(),
        ),
        handed_on: row.handed_on,
        acknowledged_on: row.acknowledged_on,
        done_on: row.done_on,
    }))
}

/// The active Syndic contacts of `community`.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn syndic_contacts(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Vec<MembershipId>, AppError> {
    sqlx::query_scalar!(
        r#"select id as "id: MembershipId" from memberships
           where community_id = $1 and role = 'syndic' and status = 'active'"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)
}

/// The request to the Syndic.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct HandoffForm {
    #[serde(default)]
    pub(crate) request: String,
}

/// `POST /subjects/{subject_id}/handoff`.
pub(crate) async fn hand_over(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<HandoffForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    if !may_hand_over(viewer, &shown) {
        return Err(DomainError::NotAnAdoptedDecision.into());
    }
    let request = form.request.trim();
    let error = if request.is_empty() {
        Some("Indiquez ce que vous demandez au Syndic : c'est ce qu'il devra exécuter.")
    } else if request.chars().count() > MAX_REQUEST_CHARS {
        Some("La demande dépasse 5 000 caractères.")
    } else {
        None
    };
    if let Some(error) = error {
        drop(tx);
        let extras = PageExtras {
            handoff_error: Some(error.to_owned()),
            handoff_draft: form.request,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    let contacts = syndic_contacts(&mut tx, community.id).await?;
    if contacts.is_empty() {
        return Err(DomainError::NoSyndicContact.into());
    }
    sqlx::query!(
        "insert into syndic_handoffs (community_id, subject_id, request_text,
                                      handed_by_membership_id)
         values ($1, $2, $3, $4)",
        community.id as CommunityId,
        subject as SubjectId,
        request,
        viewer.membership_id as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update subjects
         set status = 'handed_to_syndic', syndic_visible_at = coalesce(syndic_visible_at, now()),
             updated_at = now()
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
        SubjectEvent::HandedToSyndic,
        json!({ "request": request }),
    )
    .await
    .map_err(AppError::internal)?;
    for contact in contacts {
        let job = Job::HandoffEmail(SubjectEmail {
            community_id: community.id,
            subject_id: subject,
            recipient: contact,
        });
        enqueue_job(
            &mut *tx,
            &job,
            Some(&format!("handoff:{subject}:{contact}")),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

/// The step a CS member records for the Syndic.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct StepForm {
    action: String,
}

/// `POST /subjects/{subject_id}/syndic-status`: a CS member records the
/// Syndic's acknowledgement or completion, received outside the app.
pub(crate) async fn record_for_syndic(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<StepForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    let Some(step) = SyndicStep::from_form(&form.action) else {
        return Err(DomainError::UnknownFormValue.into());
    };
    let Some(handoff) = lock_handoff(&mut tx, subject).await? else {
        return Err(DomainError::NotHandedToSyndic.into());
    };
    advance(
        &mut tx,
        community.id,
        subject,
        &handoff,
        step,
        Recorder::Cs(viewer.membership_id),
        None,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

/// A handoff, locked while a step is recorded.
pub(crate) struct LockedHandoff {
    pub(crate) id: SyndicHandoffId,
    pub(crate) acknowledged: bool,
    pub(crate) done: bool,
}

/// Locks the handoff of `subject`, if it was handed over.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn lock_handoff(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<Option<LockedHandoff>, AppError> {
    let row = sqlx::query!(
        r#"select id as "id: SyndicHandoffId", acknowledged_at is not null as "acknowledged!", done_at is not null as "done!"
           from syndic_handoffs where subject_id = $1
           for update"#,
        subject as SubjectId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| LockedHandoff {
        id: row.id,
        acknowledged: row.acknowledged,
        done: row.done,
    }))
}

/// Records `step` on `handoff`, unless it was already recorded: the
/// subject moves on, the history says who, a comment from the Syndic is
/// published on the subject, and the members concerned are told. Returns
/// whether anything changed.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn advance(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    handoff: &LockedHandoff,
    step: SyndicStep,
    recorder: Recorder,
    comment: Option<&str>,
) -> Result<bool, AppError> {
    let already = match step {
        SyndicStep::Acknowledged => handoff.acknowledged || handoff.done,
        SyndicStep::Done => handoff.done,
    };
    if already {
        return Ok(false);
    }
    let (kind, status) = match step {
        SyndicStep::Acknowledged => ("syndic_acknowledged", SubjectStatus::Acknowledged),
        SyndicStep::Done => ("syndic_done", SubjectStatus::Done),
    };
    sqlx::query!(
        "update syndic_handoffs
         set acknowledged_at = coalesce(acknowledged_at, now()),
             done_at = case when $2 then now() else done_at end
         where id = $1",
        handoff.id as SyndicHandoffId,
        step == SyndicStep::Done
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update subjects set status = $2, updated_at = now() where id = $1",
        subject as SubjectId,
        status as SubjectStatus
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let (actor_kind, actor) = match recorder {
        Recorder::Syndic(member) => ("syndic_link", member),
        Recorder::Cs(member) => ("member", member),
    };
    sqlx::query!(
        "insert into subject_events (community_id, subject_id, actor_kind, actor_membership_id,
                                     kind, data)
         values ($1, $2, $3::text::actor_kind, $4, $5, $6)",
        community as CommunityId,
        subject as SubjectId,
        actor_kind,
        actor as MembershipId,
        kind,
        json!({ "recorded_by_cs": matches!(recorder, Recorder::Cs(_)),
                "comment": comment.is_some() })
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    if let (Some(comment), Recorder::Syndic(member)) = (comment, recorder) {
        sqlx::query!(
            "insert into comments (community_id, subject_id, author_membership_id, thread, body)
             values ($1, $2, $3, 'syndic', $4)",
            community as CommunityId,
            subject as SubjectId,
            member as MembershipId,
            comment
        )
        .execute(&mut *conn)
        .await
        .map_err(AppError::internal)?;
    }
    if step == SyndicStep::Done {
        sqlx::query!(
            "update tokens set revoked_at = now()
             where handoff_id = $1 and used_at is null and revoked_at is null",
            handoff.id as SyndicHandoffId
        )
        .execute(&mut *conn)
        .await
        .map_err(AppError::internal)?;
    }
    tell_about(conn, community, subject, step).await?;
    Ok(true)
}

/// Queues email 13: an acknowledgement to the author and the CS; a
/// completion to every member.
async fn tell_about(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    step: SyndicStep,
) -> Result<(), AppError> {
    let recipients = sqlx::query_scalar!(
        r#"select m.id as "id!: MembershipId" from memberships m
           where m.community_id = $1 and m.status = 'active'
             and m.role in ('owner', 'co_member')
             and ($3
                  or m.id = (select author_membership_id from subjects where id = $2)
                  or exists (select 1 from cs_mandates c
                             where c.membership_id = m.id and c.ended_on is null))"#,
        community as CommunityId,
        subject as SubjectId,
        step == SyndicStep::Done
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    for recipient in recipients {
        let payload = SubjectEmail {
            community_id: community,
            subject_id: subject,
            recipient,
        };
        let (job, prefix) = match step {
            SyndicStep::Acknowledged => {
                (Job::SyndicAcknowledgedEmail(payload), "syndic_acknowledged")
            }
            SyndicStep::Done => (Job::SyndicDoneEmail(payload), "syndic_done"),
        };
        enqueue_job(
            &mut *conn,
            &job,
            Some(&format!("{prefix}:{subject}:{recipient}")),
        )
        .await
        .map_err(AppError::internal)?;
    }
    Ok(())
}

/// The form recording a handoff made outside the application, as typed.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub(crate) struct PastHandoffForm {
    #[serde(default)]
    handed_on: String,
    #[serde(default)]
    request: String,
    #[serde(default)]
    acknowledged_on: String,
    #[serde(default)]
    done_on: String,
}

#[derive(Template)]
#[template(path = "subjects/past_handoff.html")]
struct PastHandoffPage {
    layout: Layout,
    subject: SubjectId,
    title: String,
    form: PastHandoffForm,
    errors: Vec<String>,
}

/// The past handoff, checked: its dates in order, from the decision's day
/// to today.
struct CheckedPastHandoff {
    request: String,
    handed_on: Date,
    acknowledged_on: Option<Date>,
    done_on: Option<Date>,
}

fn checked_past_handoff(
    form: &PastHandoffForm,
    decided_on: Date,
    today: Date,
) -> Result<CheckedPastHandoff, Vec<String>> {
    let mut errors = Vec::new();
    let request = form.request.trim().to_owned();
    if request.is_empty() {
        errors.push("Indiquez ce qui a été demandé au Syndic.".to_owned());
    } else if request.chars().count() > MAX_REQUEST_CHARS {
        errors.push("La demande dépasse 5 000 caractères.".to_owned());
    }
    let mut date = |text: &str, after: Option<Date>, message: &str| -> Option<Date> {
        if text.trim().is_empty() {
            return None;
        }
        let date = iso_date(text)
            .filter(|date| *date <= today && after.is_none_or(|after| *date >= after));
        if date.is_none() {
            errors.push(message.to_owned());
        }
        date
    };
    let handed_on = date(
        &form.handed_on,
        Some(decided_on),
        "Indiquez la date de la transmission : entre la date de la décision et aujourd'hui.",
    );
    let acknowledged_on = date(
        &form.acknowledged_on,
        handed_on,
        "La prise en compte ne peut pas précéder la transmission, ni être dans le futur.",
    );
    let done_on = date(
        &form.done_on,
        acknowledged_on.or(handed_on),
        "La réalisation ne peut pas précéder la prise en compte, ni être dans le futur.",
    );
    match handed_on {
        Some(handed_on) if errors.is_empty() => Ok(CheckedPastHandoff {
            request,
            handed_on,
            // Work done was necessarily taken into account.
            acknowledged_on: acknowledged_on.or(done_on),
            done_on,
        }),
        None if errors.is_empty() => Err(vec![
            "Indiquez la date de la transmission : entre la date de la décision et aujourd'hui."
                .to_owned(),
        ]),
        _ => Err(errors),
    }
}

/// The subject's title and decision date, if the viewer may record a past
/// handoff on it: the same rule as a handoff by email.
async fn past_handoff_target(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
    subject: SubjectId,
) -> Result<(String, Date), AppError> {
    let shown = visible_subject(&mut *conn, community, viewer, subject).await?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    if !may_hand_over(viewer, &shown) {
        return Err(DomainError::NotAnAdoptedDecision.into());
    }
    let decided_on = sqlx::query_scalar!(
        r#"select (closed_at at time zone 'Europe/Paris')::date as "decided_on!"
           from subjects where id = $1 for update"#,
        subject as SubjectId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok((shown.title, decided_on))
}

fn past_handoff_page(
    community: &CurrentCommunity,
    user: &CurrentUser,
    subject: SubjectId,
    title: String,
    form: PastHandoffForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = PastHandoffPage {
        layout: Layout::member(community, user, true, Section::Subjects),
        subject,
        title,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /subjects/{subject_id}/handoff/past`.
pub(crate) async fn past_handoff_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let (title, _) = past_handoff_target(&mut tx, community.id, viewer, subject).await?;
    drop(tx);
    past_handoff_page(
        &community,
        &user,
        subject,
        title,
        PastHandoffForm::default(),
        Vec::new(),
    )
}

/// `POST /subjects/{subject_id}/handoff/past`: a CS member records a
/// handoff made outside the application, with its dates. The Syndic is not
/// emailed: they already have the request.
pub(crate) async fn record_past_handoff(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<PastHandoffForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let (title, decided_on) = past_handoff_target(&mut tx, community.id, viewer, subject).await?;
    let today = today_in_paris(&mut tx).await?;
    let handoff = match checked_past_handoff(&form, decided_on, today) {
        Ok(handoff) => handoff,
        Err(errors) => {
            drop(tx);
            return past_handoff_page(&community, &user, subject, title, form, errors);
        }
    };
    sqlx::query!(
        "insert into syndic_handoffs (community_id, subject_id, request_text,
                                      handed_by_membership_id, handed_at, acknowledged_at, done_at)
         values ($1, $2, $3, $4,
                 ($5::date)::timestamp at time zone 'Europe/Paris',
                 ($6::date)::timestamp at time zone 'Europe/Paris',
                 ($7::date)::timestamp at time zone 'Europe/Paris')",
        community.id as CommunityId,
        subject as SubjectId,
        handoff.request,
        viewer.membership_id as MembershipId,
        handoff.handed_on,
        handoff.acknowledged_on,
        handoff.done_on
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    // The status moves one step at a time, as the database requires.
    let step = |on: Date| json!({ "recorded_by_cs": true, "outside": true, "on": on.to_string() });
    let mut steps = vec![(
        "handed_to_syndic",
        SubjectEvent::HandedToSyndic,
        json!({ "request": handoff.request, "outside": true, "on": handoff.handed_on.to_string() }),
    )];
    if let Some(on) = handoff.acknowledged_on {
        steps.push(("acknowledged", SubjectEvent::SyndicAcknowledged, step(on)));
    }
    if let Some(on) = handoff.done_on {
        steps.push(("done", SubjectEvent::SyndicDone, step(on)));
    }
    for (status, event, data) in steps {
        sqlx::query!(
            "update subjects
             set status = $2::text::subject_status,
                 syndic_visible_at = coalesce(syndic_visible_at, now()), updated_at = now()
             where id = $1",
            subject as SubjectId,
            status
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?;
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            event,
            data,
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("handoff made outside the application recorded");
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

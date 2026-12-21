//! Opening a poll and changing its configuration (0025). The subject's
//! author or a CS member opens it on an open public subject; it then holds a
//! snapshot of the households called to vote: those whose owner joined the
//! application and holds tantièmes at that instant, with that weight.
//!
//! The last day to vote is a date (« jusqu'au 12/01 inclus »): the deadline
//! is midnight in Paris after it. The text and anonymity freeze once
//! someone voted; the deadline may change until the poll closes, each change
//! recorded with both dates.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use time::Date;
use time::macros::format_description;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{PollStatus, SubjectStatus};
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::polls::notify::tell_electors;
use crate::polls::view::running_poll;
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{ShownSubject, Viewer, visible_subject};

const MAX_QUESTION_CHARS: usize = 5000;
/// How far the last day to vote may be, in days from today in Paris, when
/// opening: at least 3, to leave room for the reminder 48 hours before.
const OPENING_DAYS: std::ops::RangeInclusive<i32> = 3..=60;
/// When changing it later: any day from today, up to 60 days ahead.
const CHANGE_DAYS: std::ops::RangeInclusive<i32> = 0..=60;
const DEFAULT_DAYS: i32 = 14;

/// The poll form, as typed.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct PollForm {
    #[serde(default)]
    question: String,
    /// The last day to vote, `YYYY-MM-DD`.
    #[serde(default)]
    last_day: String,
    /// Present when « noms masqués » is ticked.
    #[serde(default)]
    anonymous: Option<String>,
}

impl PollForm {
    fn is_anonymous(&self) -> bool {
        self.anonymous.is_some()
    }
}

#[derive(Template)]
#[template(path = "polls/form.html")]
struct PollFormPage {
    layout: Layout,
    subject: SubjectId,
    subject_title: String,
    /// `None` when opening.
    editing: Option<EditLimits>,
    form: PollForm,
    errors: Vec<String>,
}

impl PollFormPage {
    /// Whether the text and anonymity can no longer change.
    fn is_frozen(&self) -> bool {
        self.editing.is_some_and(|limits| limits.frozen)
    }
}

/// What can no longer change on a running poll.
#[derive(Debug, Clone, Copy)]
struct EditLimits {
    frozen: bool,
}

/// Whether `viewer` may open or configure a poll on `subject`: its author
/// or the CS, on an open public subject.
fn may_configure(viewer: Viewer, subject: &ShownSubject) -> bool {
    (subject.author_id == viewer.membership_id || viewer.is_cs)
        && subject.status == SubjectStatus::Open
        && !subject.is_private()
}

/// Whether `viewer` may open a poll on `subject` now.
pub(crate) fn may_open(viewer: Viewer, subject: &ShownSubject, has_running_poll: bool) -> bool {
    may_configure(viewer, subject) && !has_running_poll
}

/// Whether `viewer` may change the poll running on `subject`.
pub(crate) fn may_edit(viewer: Viewer, subject: &ShownSubject, status: PollStatus) -> bool {
    may_configure(viewer, subject) && status == PollStatus::Open
}

/// The subject `subject`, if `user` may configure polls on it.
async fn configurable_subject(
    conn: &mut PgConnection,
    community: CommunityId,
    user: &CurrentUser,
    subject: SubjectId,
) -> Result<(Viewer, ShownSubject), AppError> {
    let viewer = Viewer::of(&mut *conn, community, user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut *conn, community, viewer, subject).await?;
    if !may_configure(viewer, &shown) {
        return Err(AppError::Forbidden);
    }
    Ok((viewer, shown))
}

fn render(page: &PollFormPage) -> Result<Response, AppError> {
    let status = if page.errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// Days from today in Paris to `date`.
async fn days_from_today(conn: &mut PgConnection, date: Date) -> Result<i32, AppError> {
    sqlx::query_scalar!(
        r#"select ($1::date - (now() at time zone 'Europe/Paris')::date) as "days!""#,
        date
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// The form checked: its question and last day, or every problem.
async fn check(
    conn: &mut PgConnection,
    form: &PollForm,
    allowed: &std::ops::RangeInclusive<i32>,
) -> Result<Result<(String, Date), Vec<String>>, AppError> {
    let mut errors = Vec::new();
    let question = form.question.replace("\r\n", "\n").trim().to_owned();
    if question.is_empty() {
        errors.push("Écrivez la proposition soumise au vote.".to_owned());
    } else if question.chars().count() > MAX_QUESTION_CHARS {
        errors.push(format!(
            "Proposition : {MAX_QUESTION_CHARS} caractères au plus."
        ));
    }
    let last_day = Date::parse(
        form.last_day.trim(),
        format_description!("[year]-[month]-[day]"),
    )
    .ok();
    match last_day {
        None => errors.push("Indiquez le dernier jour pour voter.".to_owned()),
        Some(date) => {
            if !allowed.contains(&days_from_today(conn, date).await?) {
                errors.push(if *allowed.start() == 0 {
                    format!(
                        "Le dernier jour pour voter ne peut pas être passé, ni dans plus de {} jours.",
                        allowed.end()
                    )
                } else {
                    format!(
                        "Le dernier jour pour voter doit être entre {} et {} jours à partir d'aujourd'hui.",
                        allowed.start(),
                        allowed.end()
                    )
                });
            }
        }
    }
    Ok(match (last_day, errors.is_empty()) {
        (Some(date), true) => Ok((question, date)),
        _ => Err(errors),
    })
}

/// `GET /subjects/{subject_id}/poll/new`.
pub(crate) async fn new_poll_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let (viewer, shown) = configurable_subject(&mut conn, community.id, &user, subject).await?;
    if running_poll(&mut conn, community.id, subject, None)
        .await?
        .is_some()
    {
        return Err(AppError::Forbidden);
    }
    let default_day = sqlx::query_scalar!(
        r#"select ((now() at time zone 'Europe/Paris')::date + $1::int)::text as "day!""#,
        DEFAULT_DAYS
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    render(&PollFormPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        subject,
        subject_title: shown.title,
        editing: None,
        form: PollForm {
            last_day: default_day,
            ..PollForm::default()
        },
        errors: Vec::new(),
    })
}

/// `POST /subjects/{subject_id}/poll`.
pub(crate) async fn open_poll(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<PollForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    // Two people opening at once: the second waits, then sees the first.
    sqlx::query!(
        "select id from subjects where id = $1 for update",
        subject as SubjectId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let (viewer, shown) = configurable_subject(&mut tx, community.id, &user, subject).await?;
    if running_poll(&mut tx, community.id, subject, None)
        .await?
        .is_some()
    {
        return Err(AppError::Forbidden);
    }
    let (question, last_day) = match check(&mut tx, &form, &OPENING_DAYS).await? {
        Ok(checked) => checked,
        Err(errors) => {
            drop(tx);
            return render(&PollFormPage {
                layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
                subject,
                subject_title: shown.title,
                editing: None,
                form,
                errors,
            });
        }
    };
    let poll = sqlx::query_scalar!(
        r#"insert into polls (community_id, subject_id, question, is_anonymous, deadline, created_by)
           values ($1, $2, $3, $4, (($5::date + 1)::timestamp at time zone 'Europe/Paris'), $6)
           returning id as "id: PollId""#,
        community.id as CommunityId,
        subject as SubjectId,
        question,
        form.is_anonymous(),
        last_day,
        viewer.membership_id as MembershipId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    snapshot_electors(&mut tx, community.id, poll).await?;
    tell_electors(&mut tx, community.id, poll)
        .await
        .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::PollOpened,
        json!({ "poll_id": poll, "last_day": last_day.to_string() }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("poll opened");
    Ok(Redirect::to(&format!("/subjects/{subject}#poll")).into_response())
}

/// The households called to vote on `poll`: owners who joined and hold
/// general tantièmes now, with that weight.
async fn snapshot_electors(
    conn: &mut PgConnection,
    community: CommunityId,
    poll: PollId,
) -> Result<(), AppError> {
    sqlx::query!(
        "insert into poll_electors (poll_id, owner_membership_id, community_id, weight)
         select $1, o.owner_membership_id, $2, sum(lt.amount)::integer
         from lot_ownerships o
         join lot_tantiemes lt on lt.lot_id = o.lot_id
         join tantieme_keys k on k.id = lt.key_id and k.code = 'general'
         join memberships m on m.id = o.owner_membership_id
         where o.community_id = $2 and o.valid_during @> now() and m.status = 'active'
         group by o.owner_membership_id
         having sum(lt.amount) > 0",
        poll as PollId,
        community as CommunityId
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// The running poll's configuration, as stored.
struct StoredPoll {
    id: PollId,
    question: String,
    anonymous: bool,
    last_day: Date,
    status: PollStatus,
    has_votes: bool,
}

async fn stored_poll(conn: &mut PgConnection, subject: SubjectId) -> Result<StoredPoll, AppError> {
    let row = sqlx::query!(
        r#"select p.id as "id: PollId", p.question, p.is_anonymous,
                  ((p.deadline at time zone 'Europe/Paris') - interval '1 day')::date as "last_day!",
                  p.status as "status: PollStatus",
                  exists (select 1 from poll_votes v where v.poll_id = p.id) as "has_votes!"
           from polls p
           where p.subject_id = $1 and p.status in ('open', 'closed')
           for update of p"#,
        subject as SubjectId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    Ok(StoredPoll {
        id: row.id,
        question: row.question,
        anonymous: row.is_anonymous,
        last_day: row.last_day,
        status: row.status,
        has_votes: row.has_votes,
    })
}

/// `GET /subjects/{subject_id}/poll/edit`.
pub(crate) async fn edit_poll_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (viewer, shown) = configurable_subject(&mut tx, community.id, &user, subject).await?;
    let poll = stored_poll(&mut tx, subject).await?;
    if poll.status != PollStatus::Open {
        return Err(AppError::Forbidden);
    }
    render(&PollFormPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        subject,
        subject_title: shown.title,
        editing: Some(EditLimits {
            frozen: poll.has_votes,
        }),
        form: PollForm {
            question: poll.question,
            last_day: poll.last_day.to_string(),
            anonymous: poll.anonymous.then(|| "yes".to_owned()),
        },
        errors: Vec::new(),
    })
}

/// `POST /subjects/{subject_id}/poll/edit`.
pub(crate) async fn edit_poll(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<PollForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (viewer, shown) = configurable_subject(&mut tx, community.id, &user, subject).await?;
    let poll = stored_poll(&mut tx, subject).await?;
    if poll.status != PollStatus::Open {
        return Err(AppError::Forbidden);
    }
    let refused = |errors: Vec<String>, form: PollForm| PollFormPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        subject,
        subject_title: shown.title.clone(),
        editing: Some(EditLimits {
            frozen: poll.has_votes,
        }),
        form,
        errors,
    };
    let (question, last_day) = match check(&mut tx, &form, &CHANGE_DAYS).await? {
        Ok(checked) => checked,
        Err(errors) => return render(&refused(errors, form)),
    };
    let mut changed_fields = Vec::new();
    if question != poll.question {
        changed_fields.push("question");
    }
    if form.is_anonymous() != poll.anonymous {
        changed_fields.push("anonymous");
    }
    if poll.has_votes && !changed_fields.is_empty() {
        let error = "Quelqu'un a déjà voté : la proposition et les noms masqués ne peuvent plus changer. Seul le dernier jour pour voter peut encore être modifié.".to_owned();
        return render(&refused(vec![error], form));
    }
    let deadline_changed = last_day != poll.last_day;
    if changed_fields.is_empty() && !deadline_changed {
        return Ok(Redirect::to(&format!("/subjects/{subject}#poll")).into_response());
    }
    sqlx::query!(
        "update polls
         set question = $2, is_anonymous = $3,
             deadline = (($4::date + 1)::timestamp at time zone 'Europe/Paris')
         where id = $1",
        poll.id as PollId,
        question,
        form.is_anonymous(),
        last_day
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if !changed_fields.is_empty() {
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            SubjectEvent::PollQuestionEdited,
            json!({ "poll_id": poll.id, "fields": changed_fields }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    if deadline_changed {
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            SubjectEvent::PollDeadlineChanged,
            json!({
                "poll_id": poll.id,
                "old": poll.last_day.to_string(),
                "new": last_day.to_string(),
            }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("poll configuration changed");
    Ok(Redirect::to(&format!("/subjects/{subject}#poll")).into_response())
}

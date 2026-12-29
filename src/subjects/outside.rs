//! Decisions taken outside the application (0053): a general assembly, an
//! agreement signed between private parties, a contract. A CS member
//! records one on an open public subject, or as a new subject already
//! decided. The subject is decided without a poll; the register shows it
//! with the label « Hors application » and its source. Its documents go
//! with a comment of the CS member, like any attachment. Nobody is emailed.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;
use time::Date;
use time::macros::format_description;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::enums::{DecisionOutcome, SubjectVisibility};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::{AppError, DomainError};
use crate::layout::{Layout, Section};
use crate::subjects::attachments::{CommentSubmission, Upload, store_uploads};
use crate::subjects::comments::insert_comment;
use crate::subjects::create::{SubjectForm, checked};
use crate::subjects::history::{SubjectEvent, record_subject_event};

/// The longest source accepted.
const MAX_SOURCE_CHARS: usize = 200;
/// The comment that carries the decision's documents.
const DOCUMENTS_COMMENT: &str = "Documents de la décision prise hors application.";

/// A decision taken outside the application, as a subject page shows it.
#[derive(Debug, Clone)]
pub(crate) struct OutsideDecisionView {
    pub(crate) source: String,
    /// As « 03/10/2024 ».
    pub(crate) decided_on: String,
    /// When it was carried out without the Syndic, as « 18/12/2025 ».
    pub(crate) done_on: Option<String>,
}

/// The decision taken outside the application on `subject`, if any.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn outside_decision_of(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<Option<OutsideDecisionView>, AppError> {
    sqlx::query!(
        r#"select o.source, to_char(o.decided_on, 'DD/MM/YYYY') as "decided_on!",
                  to_char(c.done_on, 'DD/MM/YYYY') as done_on
           from outside_decisions o
           left join outside_decision_completions c on c.subject_id = o.subject_id
           where o.subject_id = $1"#,
        subject as SubjectId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)
    .map(|row| {
        row.map(|row| OutsideDecisionView {
            source: row.source,
            decided_on: row.decided_on,
            done_on: row.done_on,
        })
    })
}

/// Whether `subject` may receive a decision taken outside the application:
/// public and open, with no poll under way and no CS motion pending.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn may_decide_outside(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (
               select 1 from subjects s
               where s.id = $1 and s.community_id = $2
                 and s.status = 'open' and s.visibility = 'public'
                 and not exists (select 1 from polls p
                                 where p.subject_id = s.id and p.status in ('open', 'closed'))
                 and not exists (select 1 from cs_motions m
                                 where m.subject_id = s.id and m.status = 'pending')
           ) as "may!""#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// The form, as typed.
#[derive(Debug, Clone, Default)]
pub(crate) struct OutsideForm {
    title: String,
    description: String,
    decided_on: String,
    source: String,
    outcome: String,
    done_on: String,
}

impl OutsideForm {
    fn of(submission: &CommentSubmission) -> Self {
        let field = |name: &str| submission.fields.get(name).cloned().unwrap_or_default();
        Self {
            title: field("title"),
            description: field("description"),
            decided_on: field("decided_on"),
            source: field("source"),
            outcome: field("outcome"),
            done_on: field("done_on"),
        }
    }

    fn is_adopted(&self) -> bool {
        self.outcome != "rejected"
    }
}

/// The decision, checked.
struct CheckedDecision {
    decided_on: Date,
    source: String,
    outcome: DecisionOutcome,
    /// When it was carried out, if it already was.
    done_on: Option<Date>,
}

/// A date typed as « 2025-12-18 », as date fields send it.
pub(crate) fn iso_date(text: &str) -> Option<Date> {
    Date::parse(text.trim(), format_description!("[year]-[month]-[day]")).ok()
}

/// A completion date: from the decision's day to today; or why not.
fn checked_done_on(text: &str, decided_on: Date, today: Date) -> Result<Date, String> {
    iso_date(text)
        .filter(|date| (decided_on..=today).contains(date))
        .ok_or_else(|| {
            "Indiquez la date de réalisation : entre la date de la décision et aujourd'hui."
                .to_owned()
        })
}

/// The decision's fields checked against `today`, or what is wrong.
fn checked_decision(
    form: &OutsideForm,
    today: Date,
) -> Result<Result<CheckedDecision, Vec<String>>, AppError> {
    let outcome = match form.outcome.as_str() {
        "adopted" => DecisionOutcome::Adopted,
        "rejected" => DecisionOutcome::Rejected,
        _ => return Err(DomainError::UnknownFormValue.into()),
    };
    let mut errors = Vec::new();
    let earliest =
        Date::from_calendar_date(1900, time::Month::January, 1).map_err(AppError::internal)?;
    let decided_on = iso_date(&form.decided_on).filter(|date| (earliest..=today).contains(date));
    if decided_on.is_none() {
        errors.push("Indiquez la date de la décision : aujourd'hui ou avant.".to_owned());
    }
    let source = form.source.trim().to_owned();
    if source.is_empty() {
        errors.push(
            "Indiquez d'où vient la décision : une assemblée générale, une convention, un contrat…"
                .to_owned(),
        );
    } else if source.chars().count() > MAX_SOURCE_CHARS {
        errors.push(format!("Source : {MAX_SOURCE_CHARS} caractères au plus."));
    }
    let done_on = if form.done_on.trim().is_empty() {
        None
    } else if outcome == DecisionOutcome::Rejected {
        errors.push("Seule une décision adoptée peut avoir été réalisée.".to_owned());
        None
    } else {
        decided_on.and_then(|decided_on| {
            checked_done_on(&form.done_on, decided_on, today)
                .map_err(|error| errors.push(error))
                .ok()
        })
    };
    Ok(match decided_on {
        Some(decided_on) if errors.is_empty() => Ok(CheckedDecision {
            decided_on,
            source,
            outcome,
            done_on,
        }),
        _ => Err(errors),
    })
}

/// Today's date in Paris, from the database's clock and time zones.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn today_in_paris(conn: &mut PgConnection) -> Result<Date, AppError> {
    sqlx::query_scalar!(r#"select (now() at time zone 'Europe/Paris')::date as "today!""#)
        .fetch_one(conn)
        .await
        .map_err(AppError::internal)
}

#[derive(Template)]
#[template(path = "subjects/outside_decision.html")]
struct OutsidePage {
    layout: Layout,
    /// The subject it is recorded on; `None` for a new subject.
    subject: Option<(SubjectId, String)>,
    form: OutsideForm,
    errors: Vec<String>,
}

fn outside_page(
    cs: &CsMember,
    subject: Option<(SubjectId, String)>,
    form: OutsideForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let section = if subject.is_some() {
        Section::Subjects
    } else {
        Section::Decisions
    };
    let page = OutsidePage {
        layout: Layout::cs(cs, section),
        subject,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// The title of `subject` when it may receive a decision taken outside the
/// application; not found when hidden, a conflict when it may not.
async fn eligible_title(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<String, AppError> {
    let title = sqlx::query_scalar!(
        "select title from subjects where id = $1 and community_id = $2 for update",
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    if !may_decide_outside(conn, community, subject).await? {
        return Err(DomainError::CannotDecideOutside.into());
    }
    Ok(title)
}

/// `GET /subjects/{subject_id}/outside-decision`.
pub(crate) async fn record_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let title = eligible_title(&mut tx, cs.community.id, subject).await?;
    drop(tx);
    let form = OutsideForm {
        outcome: "adopted".to_owned(),
        ..OutsideForm::default()
    };
    outside_page(&cs, Some((subject, title)), form, Vec::new())
}

/// `POST /subjects/{subject_id}/outside-decision`: records the decision on
/// an open subject.
pub(crate) async fn record(
    State(state): State<AppState>,
    cs: CsMember,
    Path(subject): Path<SubjectId>,
    submission: CommentSubmission,
) -> Result<Response, AppError> {
    let form = OutsideForm::of(&submission);
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let title = eligible_title(&mut tx, cs.community.id, subject).await?;
    let today = today_in_paris(&mut tx).await?;
    let decision = match checked_decision(&form, today)? {
        Ok(decision) if submission.refusal.is_none() => decision,
        Ok(_) => {
            let errors = submission.refusal.into_iter().collect();
            return outside_page(&cs, Some((subject, title)), form, errors);
        }
        Err(errors) => return outside_page(&cs, Some((subject, title)), form, errors),
    };
    sqlx::query!(
        "update subjects
         set status = 'decided', decision_outcome = $2,
             closed_at = ($3::date)::timestamp at time zone 'Europe/Paris'
         where id = $1",
        subject as SubjectId,
        decision.outcome as DecisionOutcome,
        decision.decided_on
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    finish(&state, &mut tx, &cs, subject, &decision, submission.uploads).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("decision taken outside the application recorded");
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

/// `GET /decisions/new`.
pub(crate) async fn new_form(cs: CsMember) -> Result<Response, AppError> {
    let form = OutsideForm {
        outcome: "adopted".to_owned(),
        ..OutsideForm::default()
    };
    outside_page(&cs, None, form, Vec::new())
}

/// `POST /decisions/new`: records the decision as a new public subject,
/// dated from the decision.
pub(crate) async fn create(
    State(state): State<AppState>,
    cs: CsMember,
    submission: CommentSubmission,
) -> Result<Response, AppError> {
    let form = OutsideForm::of(&submission);
    let (subject_form, mut errors) = checked(SubjectForm {
        title: form.title.clone(),
        description: form.description.clone(),
    });
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let today = today_in_paris(&mut tx).await?;
    let decision = match checked_decision(&form, today)? {
        Ok(decision) => Some(decision),
        Err(more) => {
            errors.extend(more);
            None
        }
    };
    errors.extend(submission.refusal.clone());
    let Some(decision) = decision.filter(|_| errors.is_empty()) else {
        return outside_page(&cs, None, form, errors);
    };
    let author = cs.user.membership_id;
    let subject = sqlx::query_scalar!(
        r#"insert into subjects (community_id, author_membership_id, title, description,
                                 visibility, status, decision_outcome,
                                 created_at, opened_at, opened_by_membership_id, closed_at)
           select $1, $2, $3, $4, $5, 'decided', $6, at, at, $2, at
           from (select ($7::date)::timestamp at time zone 'Europe/Paris' as at) decided
           returning id as "id: SubjectId""#,
        cs.community.id as CommunityId,
        author as MembershipId,
        subject_form.title,
        subject_form.description,
        SubjectVisibility::Public as SubjectVisibility,
        decision.outcome as DecisionOutcome,
        decision.decided_on
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        cs.community.id,
        subject,
        author,
        SubjectEvent::Created,
        json!({}),
    )
    .await
    .map_err(AppError::internal)?;
    finish(&state, &mut tx, &cs, subject, &decision, submission.uploads).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("decision taken outside the application recorded as a new subject");
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

/// What both ways share: the decision's row, its history entry, and its
/// documents on a comment of the CS member.
async fn finish(
    state: &AppState,
    conn: &mut PgConnection,
    cs: &CsMember,
    subject: SubjectId,
    decision: &CheckedDecision,
    uploads: Vec<Upload>,
) -> Result<(), AppError> {
    let community = cs.community.id;
    let member = cs.user.membership_id;
    sqlx::query!(
        "insert into outside_decisions (subject_id, community_id, decided_on, source,
                                        recorded_by_membership_id)
         values ($1, $2, $3, $4, $5)",
        subject as SubjectId,
        community as CommunityId,
        decision.decided_on,
        decision.source,
        member as MembershipId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let outcome = match decision.outcome {
        DecisionOutcome::Adopted => "adopted",
        DecisionOutcome::Rejected => "rejected",
    };
    record_subject_event(
        conn,
        community,
        subject,
        member,
        SubjectEvent::DecidedOutside,
        json!({
            "source": decision.source,
            "decided_on": decision.decided_on.to_string(),
            "outcome": outcome,
        }),
    )
    .await
    .map_err(AppError::internal)?;
    if let Some(done_on) = decision.done_on {
        record_completion(conn, community, subject, member, done_on).await?;
    }
    if !uploads.is_empty() {
        let comment = insert_comment(conn, community, subject, member, DOCUMENTS_COMMENT).await?;
        store_uploads(state, conn, community, subject, comment, member, uploads).await?;
    }
    Ok(())
}

/// Records that the decision on `subject` was carried out on `done_on`.
async fn record_completion(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    member: MembershipId,
    done_on: Date,
) -> Result<(), AppError> {
    sqlx::query!(
        "insert into outside_decision_completions (subject_id, community_id, done_on,
                                                   recorded_by_membership_id)
         values ($1, $2, $3, $4)",
        subject as SubjectId,
        community as CommunityId,
        done_on,
        member as MembershipId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        conn,
        community,
        subject,
        member,
        SubjectEvent::DoneOutside,
        json!({ "done_on": done_on.to_string() }),
    )
    .await
    .map_err(AppError::internal)
}

/// The decision on `subject`, if a CS member may say it was carried out:
/// taken outside the application, adopted, not handed to the Syndic and
/// not already completed. Its title and date.
async fn completable(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<Option<(String, Date)>, AppError> {
    sqlx::query!(
        r#"select s.title, o.decided_on
           from subjects s join outside_decisions o on o.subject_id = s.id
           where s.id = $1 and s.community_id = $2
             and s.status = 'decided' and s.decision_outcome = 'adopted'
             and not exists (select 1 from outside_decision_completions c
                             where c.subject_id = s.id)
           for update of s"#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)
    .map(|row| row.map(|row| (row.title, row.decided_on)))
}

/// Whether the CS may indicate the completion of `subject`'s decision.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn may_complete(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<bool, AppError> {
    Ok(completable(conn, community, subject).await?.is_some())
}

#[derive(Template)]
#[template(path = "subjects/outside_done.html")]
struct DonePage {
    layout: Layout,
    subject: SubjectId,
    title: String,
    done_on: String,
    error: Option<String>,
}

fn done_page(
    cs: &CsMember,
    subject: SubjectId,
    title: String,
    done_on: String,
    error: Option<String>,
) -> Result<Response, AppError> {
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let page = DonePage {
        layout: Layout::cs(cs, Section::Subjects),
        subject,
        title,
        done_on,
        error,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// The completion form, as sent.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct DoneForm {
    #[serde(default)]
    done_on: String,
}

/// `GET /subjects/{subject_id}/outside-decision/done`.
pub(crate) async fn done_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (title, _) = completable(&mut tx, cs.community.id, subject)
        .await?
        .ok_or(DomainError::CannotCompleteOutside)?;
    drop(tx);
    done_page(&cs, subject, title, String::new(), None)
}

/// `POST /subjects/{subject_id}/outside-decision/done`: a CS member says
/// when the decision was carried out.
pub(crate) async fn record_done(
    State(state): State<AppState>,
    cs: CsMember,
    Path(subject): Path<SubjectId>,
    Form(form): Form<DoneForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (title, decided_on) = completable(&mut tx, cs.community.id, subject)
        .await?
        .ok_or(DomainError::CannotCompleteOutside)?;
    let today = today_in_paris(&mut tx).await?;
    let done_on = match checked_done_on(&form.done_on, decided_on, today) {
        Ok(date) => date,
        Err(error) => return done_page(&cs, subject, title, form.done_on, Some(error)),
    };
    record_completion(
        &mut tx,
        cs.community.id,
        subject,
        cs.user.membership_id,
        done_on,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("completion of a decision taken outside the application recorded");
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

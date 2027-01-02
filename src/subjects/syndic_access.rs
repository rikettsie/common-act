//! The Syndic in the application (0033). A subject's author or a CS member
//! shows a public subject to the Syndic (email 15), or the CS hands it over
//! (0032). Signed in, a Syndic contact sees only those subjects, and of
//! each only what concerns them: the description, the proposal and its
//! aggregated results, the request or the message sent, the progress, and
//! the thread « Échanges avec le Syndic ». Never the members' discussion,
//! never who voted what (decisions.md).

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{
    CommentThread, DecisionOutcome, MembershipRole, PollStatus, SubjectStatus, SubjectVisibility,
};
use crate::domain::ids::{CommentId, CommunityId, MembershipId, SubjectId};
use crate::error::{AppError, DomainError};
use crate::jobs::job::{Job, ShownToSyndicEmail, enqueue_job};
use crate::layout::{Layout, Section};
use crate::polls::view::{PollView, latest_poll};
use crate::routing::CurrentCommunity;
use crate::subjects::attachments::{CommentSubmission, store_uploads};
use crate::subjects::comments::{CommentView, comments_of};
use crate::subjects::handoff::{
    Handoff, Recorder, SyndicStep, advance, handoff_of, lock_handoff, syndic_contacts,
};
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::outside::{OutsideDecisionView, outside_decision_of};
use crate::subjects::rich_text::{Block, blocks};
use crate::subjects::view::{
    Badge, PageExtras, ShownSubject, Viewer, render_subject_page, status_badge, visible_subject,
};

/// The longest message joined when showing a subject to the Syndic.
const MAX_MESSAGE_CHARS: usize = 2000;

/// Whether `viewer` may show `subject` to the Syndic: its author or a CS
/// member, on a public subject once open, not already visible to them.
pub(crate) fn may_show_to_syndic(viewer: Viewer, subject: &ShownSubject) -> bool {
    let opened = match subject.status {
        SubjectStatus::Pending | SubjectStatus::Withdrawn => false,
        SubjectStatus::Open
        | SubjectStatus::Closed
        | SubjectStatus::Decided
        | SubjectStatus::HandedToSyndic
        | SubjectStatus::Acknowledged
        | SubjectStatus::Done
        | SubjectStatus::Abandoned => true,
    };
    (subject.author_id == viewer.membership_id || viewer.is_cs)
        && subject.visibility == SubjectVisibility::Public
        && opened
        && !subject.syndic_visible
}

/// Whether `viewer`, a member, may write in the thread with the Syndic:
/// the CS or the subject's author, once the Syndic sees the subject.
pub(crate) fn may_write_to_syndic(viewer: Viewer, subject: &ShownSubject) -> bool {
    subject.syndic_visible && (subject.author_id == viewer.membership_id || viewer.is_cs)
}

/// What joins showing a subject to the Syndic.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct ShowForm {
    #[serde(default)]
    pub(crate) message: String,
    /// The Syndic contacts ticked, as memberships; `all` means all of them.
    #[serde(default)]
    pub(crate) recipients: Vec<String>,
    /// Sent by the form along with its boxes, so that no box ticked is told
    /// apart from a form without boxes (which means all contacts).
    #[serde(default)]
    pub(crate) chose_recipients: bool,
}

impl ShowForm {
    fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        pairs
            .into_iter()
            .fold(Self::default(), |mut form, (name, value)| {
                match name.as_str() {
                    "message" => form.message = value,
                    "recipient" => form.recipients.push(value),
                    "chose_recipients" => form.chose_recipients = true,
                    _ => {}
                }
                form
            })
    }
}

/// `POST /subjects/{subject_id}/show-to-syndic`.
pub(crate) async fn show_to_syndic(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    let form = ShowForm::from_pairs(pairs);
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !(shown.author_id == viewer.membership_id || viewer.is_cs) {
        return Err(AppError::Forbidden);
    }
    if !may_show_to_syndic(viewer, &shown) {
        return Err(DomainError::CannotShowToSyndic.into());
    }
    let message = form.message.trim();
    if message.chars().count() > MAX_MESSAGE_CHARS {
        drop(tx);
        let extras = PageExtras {
            show_error: Some("Le message dépasse 2 000 caractères.".to_owned()),
            show_draft: form.message,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    let contacts = syndic_contacts(&mut tx, community.id).await?;
    if contacts.is_empty() {
        return Err(DomainError::NoSyndicContact.into());
    }
    let contacts = if form.recipients.iter().any(|chosen| chosen == "all")
        || (form.recipients.is_empty() && !form.chose_recipients)
    {
        contacts
    } else {
        let mut chosen: Vec<MembershipId> = Vec::new();
        for value in &form.recipients {
            let id: MembershipId = value
                .parse()
                .map_err(|_| AppError::from(DomainError::UnknownFormValue))?;
            if !contacts.contains(&id) {
                return Err(DomainError::UnknownFormValue.into());
            }
            if !chosen.contains(&id) {
                chosen.push(id);
            }
        }
        chosen
    };
    if contacts.is_empty() {
        drop(tx);
        let extras = PageExtras {
            show_error: Some("Cochez au moins un destinataire.".to_owned()),
            show_draft: form.message,
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    let message = (!message.is_empty()).then_some(message);
    sqlx::query!(
        "update subjects set syndic_visible_at = now(), updated_at = now() where id = $1",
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
        SubjectEvent::MadeVisibleToSyndic,
        json!({ "message": message }),
    )
    .await
    .map_err(AppError::internal)?;
    for (index, contact) in contacts.into_iter().enumerate() {
        let job = Job::SubjectShownToSyndicEmail(ShownToSyndicEmail {
            community_id: community.id,
            subject_id: subject,
            recipient: contact,
            // The CS members get a single copy, with the first email.
            copy_cs: index == 0,
        });
        enqueue_job(
            &mut *tx,
            &job,
            Some(&format!("shown_to_syndic:{subject}:{contact}")),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#syndic-exchanges")).into_response())
}

/// A subject as the Syndic may see it.
pub(crate) struct SyndicSubject {
    pub(crate) id: SubjectId,
    pub(crate) title: String,
    pub(crate) description: Vec<Block>,
    pub(crate) badge: Badge,
    /// The messages joined when it was shown to the Syndic, with their date.
    pub(crate) messages: Vec<(String, Option<String>)>,
}

/// Whether the Syndic may see `subject`: public, and handed or shown to
/// them.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn syndic_may_see(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from subjects
                          where id = $1 and community_id = $2 and visibility = 'public'
                            and syndic_visible_at is not null) as "visible!""#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// `subject`, if the Syndic may see it: public, and handed or shown to
/// them. Anything else is not found, so its existence is not revealed.
async fn syndic_subject(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<SyndicSubject, AppError> {
    let row = sqlx::query!(
        r#"select s.title, s.description, s.status as "status: SubjectStatus",
                  s.decision_outcome as "outcome: DecisionOutcome",
                  array(select to_char(e.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY')
                        from subject_events e
                        where e.subject_id = s.id and e.kind = 'made_visible_to_syndic'
                        order by e.id) as "shown_on!: Vec<String>",
                  array(select coalesce(e.data ->> 'message', '')
                        from subject_events e
                        where e.subject_id = s.id and e.kind = 'made_visible_to_syndic'
                        order by e.id) as "messages!: Vec<String>"
           from subjects s
           where s.id = $1 and s.community_id = $2 and s.visibility = 'public'
             and s.syndic_visible_at is not null"#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    Ok(SyndicSubject {
        id: subject,
        title: row.title,
        description: blocks(&row.description),
        badge: status_badge(row.status, row.outcome),
        messages: row
            .shown_on
            .into_iter()
            .zip(row.messages)
            .map(|(on, message)| (on, (!message.is_empty()).then_some(message)))
            .collect(),
    })
}

/// A subject in the Syndic's list.
pub(crate) struct SyndicListItem {
    id: SubjectId,
    title: String,
    badge: Badge,
    since: String,
}

#[derive(Template)]
#[template(path = "subjects/syndic_list.html")]
struct SyndicListPage {
    layout: Layout,
    subjects: Vec<SyndicListItem>,
}

/// `GET /subjects` for a Syndic contact: the subjects handed or shown to
/// them, latest first.
///
/// # Errors
///
/// Returns the database or template error.
pub(crate) async fn syndic_subject_list(
    conn: &mut PgConnection,
    community: &CurrentCommunity,
    user: &CurrentUser,
) -> Result<Response, AppError> {
    let rows = sqlx::query!(
        r#"select id as "id: SubjectId", title, status as "status: SubjectStatus",
                  decision_outcome as "outcome: DecisionOutcome",
                  to_char(syndic_visible_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "since!"
           from subjects
           where community_id = $1 and visibility = 'public' and syndic_visible_at is not null
           order by syndic_visible_at desc, id desc"#,
        community.id as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    let page = SyndicListPage {
        layout: Layout::member(community, user, false, Section::Subjects),
        subjects: rows
            .into_iter()
            .map(|row| SyndicListItem {
                id: row.id,
                title: row.title,
                badge: status_badge(row.status, row.outcome),
                since: row.since,
            })
            .collect(),
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

#[derive(Template)]
#[template(path = "subjects/syndic_page.html")]
struct SyndicSubjectPage {
    layout: Layout,
    subject: SyndicSubject,
    poll: Option<PollView>,
    /// A decision taken outside the application (0053), instead of a poll.
    outside: Option<OutsideDecisionView>,
    handoff: Option<Handoff>,
    thread: Vec<CommentView>,
    draft: String,
    error: Option<String>,
    /// Who views it, to offer deleting their own attachments.
    viewer_id: MembershipId,
    viewer_is_cs: bool,
}

impl SyndicSubjectPage {
    fn poll_is_open(&self) -> bool {
        self.poll
            .as_ref()
            .is_some_and(|poll| poll.status == PollStatus::Open)
    }
}

/// The subject page for a Syndic contact.
///
/// # Errors
///
/// Returns [`AppError::NotFound`] for a subject not handed or shown to the
/// Syndic, or the database or template error.
pub(crate) async fn render_syndic_page(
    state: &AppState,
    community: &CurrentCommunity,
    user: &CurrentUser,
    id: SubjectId,
    draft: String,
    error: Option<String>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let subject = syndic_subject(&mut conn, community.id, id).await?;
    let page = SyndicSubjectPage {
        layout: Layout::member(community, user, false, Section::Subjects),
        poll: latest_poll(&mut conn, community.id, id, None, None).await?,
        outside: outside_decision_of(&mut conn, id).await?,
        handoff: handoff_of(&mut conn, id).await?,
        thread: comments_of(&mut conn, id, CommentThread::Syndic).await?,
        subject,
        draft,
        error,
        viewer_id: user.membership_id,
        viewer_is_cs: false,
    };
    let status = if page.error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `POST /subjects/{subject_id}/syndic-thread`: a Syndic contact, a CS
/// member or the subject's author writes in the thread with the Syndic.
pub(crate) async fn post_to_syndic_thread(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    submission: CommentSubmission,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let is_syndic = user.role == MembershipRole::Syndic;
    if is_syndic {
        syndic_subject(&mut tx, community.id, subject).await?;
    } else {
        let viewer = Viewer::of(&mut tx, community.id, &user)
            .await?
            .ok_or(AppError::NotFound)?;
        let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
        if !may_write_to_syndic(viewer, &shown) {
            return Err(AppError::Forbidden);
        }
    }
    let body = match submission.checked_body() {
        Ok(body) => body,
        Err(error) => {
            drop(tx);
            return if is_syndic {
                render_syndic_page(
                    &state,
                    &community,
                    &user,
                    subject,
                    submission.body,
                    Some(error),
                )
                .await
            } else {
                let extras = PageExtras {
                    thread_error: Some(error),
                    thread_draft: submission.body,
                    ..PageExtras::default()
                };
                render_subject_page(&state, community, user, subject, extras).await
            };
        }
    };
    let comment = sqlx::query_scalar!(
        r#"insert into comments (community_id, subject_id, author_membership_id, thread, body)
           values ($1, $2, $3, 'syndic', $4)
           returning id as "id: CommentId""#,
        community.id as CommunityId,
        subject as SubjectId,
        user.membership_id as MembershipId,
        body
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    store_uploads(
        &state,
        &mut tx,
        community.id,
        subject,
        comment,
        user.membership_id,
        submission.uploads,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#syndic-exchanges")).into_response())
}

/// The step a signed-in Syndic contact reports.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct StepForm {
    action: String,
}

/// `POST /subjects/{subject_id}/syndic-step`: a signed-in Syndic contact
/// acknowledges a handed decision, or reports it done.
pub(crate) async fn syndic_step(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<StepForm>,
) -> Result<Response, AppError> {
    if user.role != MembershipRole::Syndic {
        return Err(AppError::Forbidden);
    }
    let Some(step) = SyndicStep::from_form(&form.action) else {
        return Err(DomainError::UnknownFormValue.into());
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    syndic_subject(&mut tx, community.id, subject).await?;
    let Some(handoff) = lock_handoff(&mut tx, subject).await? else {
        return Err(DomainError::NotHandedToSyndic.into());
    };
    advance(
        &mut tx,
        community.id,
        subject,
        &handoff,
        step,
        Recorder::Syndic(user.membership_id),
        None,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

/// The Syndic part of a member's subject page: the handoff, handing over
/// or showing the subject, and the thread with the Syndic.
pub(crate) struct SyndicSection {
    pub(crate) handoff: Option<Handoff>,
    pub(crate) can_hand_over: bool,
    pub(crate) can_show: bool,
    /// Whether the Syndic has a contact to write to, when it matters.
    pub(crate) has_contact: bool,
    /// The Syndic's contacts, to pick the one a showing is sent to.
    pub(crate) recipients: Vec<(MembershipId, String)>,
    pub(crate) thread: Vec<CommentView>,
    pub(crate) can_write: bool,
}

/// The active Syndic contacts, as « name, job title », by name.
async fn show_recipients(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Vec<(MembershipId, String)>, AppError> {
    let rows = sqlx::query!(
        r#"select m.id as "id: MembershipId", u.first_name, u.last_name, m.contact_job_title
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and m.role = 'syndic' and m.status = 'active'
           order by u.last_name, u.first_name"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let name = crate::lots::list::display_name(
                row.first_name.as_deref(),
                row.last_name.as_deref(),
            );
            let label = match row.contact_job_title {
                Some(title) => format!("{name}, {title}"),
                None => name,
            };
            (row.id, label)
        })
        .collect())
}

/// The Syndic section of `subject`, as the member `viewer` sees it.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn syndic_section(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
    subject: &ShownSubject,
) -> Result<SyndicSection, AppError> {
    let can_hand_over = crate::subjects::handoff::may_hand_over(viewer, subject);
    let can_show = may_show_to_syndic(viewer, subject);
    let has_contact =
        (can_hand_over || can_show) && !syndic_contacts(&mut *conn, community).await?.is_empty();
    let recipients = if can_show && has_contact {
        show_recipients(&mut *conn, community).await?
    } else {
        Vec::new()
    };
    Ok(SyndicSection {
        recipients,
        handoff: handoff_of(&mut *conn, subject.id).await?,
        can_hand_over,
        can_show,
        has_contact,
        thread: comments_of(&mut *conn, subject.id, CommentThread::Syndic).await?,
        can_write: may_write_to_syndic(viewer, subject),
    })
}

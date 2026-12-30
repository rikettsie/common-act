//! The read-only permalink (0037). The author of a public subject, or a CS
//! member, shares it with anyone holding a link `/p/<uuid>`. Its audience
//! is wider than the Syndic, so the page never shows more than they see:
//! the subject, the proposal, only the turnout during the vote, the result
//! after it, and the request to the Syndic. Never the discussion, the
//! thread with the Syndic, attachments, the abandonment reason, or a name.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, REFERRER_POLICY};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{
    DecisionOutcome, MembershipRole, PollStatus, SubjectStatus, SubjectVisibility,
};
use crate::domain::ids::{CommunityId, SubjectId};
use crate::error::{AppError, DomainError};
use crate::layout::{Layout, Section};
use crate::links::Links;
use crate::polls::view::{PollView, latest_poll};
use crate::routing::CurrentCommunity;
use crate::subjects::handoff::{Handoff, handoff_of};
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::rich_text::{Block, blocks};
use crate::subjects::view::{Badge, ShownSubject, Viewer, decision_badge, visible_subject};

/// Whether `viewer` may enable or revoke the link of `subject`: its author
/// or a CS member, on a public subject once open.
pub(crate) fn may_manage_permalink(viewer: Viewer, subject: &ShownSubject) -> bool {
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
}

/// The « Partager en lecture seule » section of a subject page.
pub(crate) struct PermalinkSection {
    pub(crate) can_manage: bool,
    /// The link, while enabled, shown to those who manage it.
    pub(crate) link: Option<String>,
}

pub(crate) fn permalink_section(
    viewer: Viewer,
    subject: &ShownSubject,
    links: &Links,
    community: &CurrentCommunity,
) -> PermalinkSection {
    let can_manage = may_manage_permalink(viewer, subject);
    PermalinkSection {
        can_manage,
        link: subject
            .permalink
            .filter(|_| can_manage)
            .map(|token| links.community_url(&community.subdomain, &format!("/p/{token}"))),
    }
}

/// What the permalink form asks.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PermalinkAction {
    Enable,
    Revoke,
}

/// The permalink form.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct PermalinkForm {
    action: PermalinkAction,
}

/// `POST /subjects/{subject_id}/permalink`: enables the link with a new
/// UUID, or revokes it.
pub(crate) async fn manage_permalink(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<PermalinkForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !(shown.author_id == viewer.membership_id || viewer.is_cs) {
        return Err(AppError::Forbidden);
    }
    if !may_manage_permalink(viewer, &shown) {
        return Err(DomainError::CannotSharePermalink.into());
    }
    let (changed, event) = match form.action {
        PermalinkAction::Enable => (
            sqlx::query!(
                "update subjects set permalink_token = gen_random_uuid(), updated_at = now()
                 where id = $1 and permalink_token is null",
                subject as SubjectId
            ),
            SubjectEvent::PermalinkEnabled,
        ),
        PermalinkAction::Revoke => (
            sqlx::query!(
                "update subjects set permalink_token = null, updated_at = now()
                 where id = $1 and permalink_token is not null",
                subject as SubjectId
            ),
            SubjectEvent::PermalinkRevoked,
        ),
    };
    let changed = changed
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?
        .rows_affected();
    if changed > 0 {
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            event,
            json!({}),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#permalink")).into_response())
}

/// A subject as its permalink shows it.
struct SharedSubject {
    id: SubjectId,
    title: String,
    description: Vec<Block>,
    badge: Badge,
    created_on: String,
    closed_on: Option<String>,
}

#[derive(Template)]
#[template(path = "subjects/permalink_page.html")]
struct PermalinkPage {
    layout: Layout,
    subject: SharedSubject,
    poll: Option<PollView>,
    handoff: Option<Handoff>,
}

impl PermalinkPage {
    fn poll_is_open(&self) -> bool {
        self.poll
            .as_ref()
            .is_some_and(|poll| poll.status == PollStatus::Open)
    }
}

#[derive(Template)]
#[template(path = "subjects/permalink_inactive.html")]
struct InactivePage {
    layout: Layout,
}

/// The public subject of `community` shared under `token`, if any.
async fn shared_subject(
    conn: &mut PgConnection,
    community: CommunityId,
    token: Uuid,
) -> Result<Option<SharedSubject>, AppError> {
    let row = sqlx::query!(
        r#"select id as "id: SubjectId", title, description,
                  status as "status: SubjectStatus",
                  decision_outcome as "outcome: DecisionOutcome",
                  exists (select 1 from outside_decision_completions oc
                          where oc.subject_id = subjects.id) as "done_outside!",
                  to_char(created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "created_on!",
                  to_char(closed_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as closed_on
           from subjects
           where permalink_token = $1 and community_id = $2 and visibility = 'public'"#,
        token,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| SharedSubject {
        id: row.id,
        title: row.title,
        description: blocks(&row.description),
        badge: decision_badge(row.status, row.outcome, row.done_outside),
        created_on: row.created_on,
        closed_on: row.closed_on,
    }))
}

/// Headers keeping the page out of search engines, caches and referrers:
/// the link is the only key to it.
fn private_page(status: StatusCode, html: String) -> Response {
    let mut response = (status, Html(html)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex"),
    );
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /p/{token}`: the subject shared under `token`, for anyone; a
/// signed-in member goes to the full page instead.
pub(crate) async fn permalink_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: Option<CurrentUser>,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let layout = Layout::visitor(&community, Section::Other);
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let subject = match Uuid::parse_str(&token) {
        Ok(token) => shared_subject(&mut conn, community.id, token).await?,
        Err(_) => None,
    };
    let Some(subject) = subject else {
        let page = InactivePage { layout };
        return Ok(private_page(
            StatusCode::NOT_FOUND,
            page.render().map_err(AppError::internal)?,
        ));
    };
    if user.is_some_and(|user| user.role != MembershipRole::Syndic) {
        return Ok(Redirect::to(&format!("/subjects/{}", subject.id)).into_response());
    }
    let page = PermalinkPage {
        layout,
        poll: latest_poll(&mut conn, community.id, subject.id, None, None).await?,
        handoff: handoff_of(&mut conn, subject.id).await?,
        subject,
    };
    Ok(private_page(
        StatusCode::OK,
        page.render().map_err(AppError::internal)?,
    ))
}

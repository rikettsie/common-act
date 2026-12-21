//! Its author corrects a subject's title and description while it is
//! pending or open (from 0025, only until the first vote). The history
//! records which fields changed, not the former text.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::SubjectStatus;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::subjects::create::{SubjectForm, checked};
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{Viewer, visible_subject};

/// Whether a subject in `status` may still be corrected by its author.
pub(crate) fn editable(status: SubjectStatus) -> bool {
    match status {
        SubjectStatus::Pending | SubjectStatus::Open => true,
        SubjectStatus::Decided
        | SubjectStatus::HandedToSyndic
        | SubjectStatus::Acknowledged
        | SubjectStatus::Done
        | SubjectStatus::Closed
        | SubjectStatus::Abandoned
        | SubjectStatus::Withdrawn => false,
    }
}

#[derive(Template)]
#[template(path = "subjects/edit.html")]
struct EditSubjectPage {
    layout: Layout,
    subject: SubjectId,
    form: SubjectForm,
    errors: Vec<String>,
}

/// The subject's title and description, locked, if `viewer` may correct
/// them: 403 for someone else, 403 once it is past `open`.
async fn lock_editable(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    viewer: MembershipId,
) -> Result<SubjectForm, AppError> {
    let row = sqlx::query!(
        r#"select title, description, status as "status: SubjectStatus",
                  author_membership_id as "author: MembershipId"
           from subjects where id = $1 and community_id = $2
           for update"#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    if row.author != viewer || !editable(row.status) {
        return Err(AppError::Forbidden);
    }
    Ok(SubjectForm {
        title: row.title,
        description: row.description,
    })
}

fn render(
    layout: Layout,
    subject: SubjectId,
    form: SubjectForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = EditSubjectPage {
        layout,
        subject,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /subjects/{subject_id}/edit`.
pub(crate) async fn edit_subject_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    let form = lock_editable(&mut tx, community.id, subject, viewer.membership_id).await?;
    drop(tx);
    let layout = Layout::member(&community, &user, viewer.is_cs, Section::Subjects);
    render(layout, subject, form, Vec::new())
}

/// `POST /subjects/{subject_id}/edit`.
pub(crate) async fn edit_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<SubjectForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    let current = lock_editable(&mut tx, community.id, subject, viewer.membership_id).await?;
    let (new, errors) = checked(form);
    if !errors.is_empty() {
        drop(tx);
        let layout = Layout::member(&community, &user, viewer.is_cs, Section::Subjects);
        return render(layout, subject, new, errors);
    }
    let changed: Vec<&str> = [
        ("title", current.title != new.title),
        ("description", current.description != new.description),
    ]
    .into_iter()
    .filter_map(|(field, changed)| changed.then_some(field))
    .collect();
    if !changed.is_empty() {
        sqlx::query!(
            "update subjects set title = $2, description = $3, updated_at = now() where id = $1",
            subject as SubjectId,
            new.title,
            new.description
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?;
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            SubjectEvent::Edited,
            json!({ "fields": changed }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

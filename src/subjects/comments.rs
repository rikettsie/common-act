//! A subject's discussion. Comments are plain text, shown oldest first.
//! Anyone who sees a subject may comment on it, at every stage (decided
//! for the pilot: restrict later if needed). A comment deleted by its
//! author keeps its row, its text no longer shown.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::CommentThread;
use crate::domain::ids::{CommentId, CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::routing::CurrentCommunity;
use crate::settings::identity::paragraphs;
use crate::subjects::attachments::{
    AttachmentView, CommentSubmission, attachments_of, delete_comment_files, remove_files,
    store_uploads,
};
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{PageExtras, Viewer, render_subject_page, visible_subject};

const MAX_BODY_CHARS: usize = 10_000;

/// A comment as the subject page shows it.
pub(crate) struct CommentView {
    pub(crate) id: CommentId,
    pub(crate) author: String,
    pub(crate) author_id: MembershipId,
    pub(crate) written: String,
    pub(crate) paragraphs: Vec<String>,
    pub(crate) edited_on: Option<String>,
    pub(crate) deleted: bool,
    /// Why the CS hid it, if it did.
    pub(crate) hidden_reason: Option<String>,
    /// For a Syndic response recorded by a CS member: when the Syndic
    /// answered, as « 12/06/2026 ».
    pub(crate) syndic_response_on: Option<String>,
    /// Written by a Syndic contact.
    pub(crate) by_syndic: bool,
    /// Its files, unless it was deleted or hidden.
    pub(crate) attachments: Vec<AttachmentView>,
}

/// The comments of `subject` in `thread`, oldest first.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn comments_of(
    conn: &mut PgConnection,
    subject: SubjectId,
    thread: CommentThread,
) -> Result<Vec<CommentView>, AppError> {
    let rows = sqlx::query!(
        r#"select c.id as "id: CommentId", c.body, c.deleted_at is not null as "deleted!",
                  c.hidden_reason,
                  (select to_char((e.data->>'received_on')::date, 'DD/MM/YYYY')
                   from subject_events e
                   where e.subject_id = c.subject_id and e.kind = 'syndic_response_recorded'
                     and e.data->>'comment_id' = c.id::text) as syndic_response_on,
                  c.author_membership_id as "author_id: MembershipId",
                  m.role = 'syndic' as "by_syndic!",
                  u.first_name, u.last_name,
                  to_char(c.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as "written!",
                  to_char(c.edited_at at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as edited_on
           from comments c
           join memberships m on m.id = c.author_membership_id
           join users u on u.id = m.user_id
           where c.subject_id = $1 and c.thread = $2
           order by c.created_at, c.id"#,
        subject as SubjectId,
        thread as CommentThread
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let shown: Vec<CommentId> = rows
        .iter()
        .filter(|row| !row.deleted && row.hidden_reason.is_none())
        .map(|row| row.id)
        .collect();
    let mut files = attachments_of(conn, &shown).await?;
    Ok(rows
        .into_iter()
        .map(|row| CommentView {
            attachments: files
                .extract_if(.., |(comment, _)| *comment == row.id)
                .map(|(_, file)| file)
                .collect(),
            id: row.id,
            author: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            author_id: row.author_id,
            written: row.written,
            paragraphs: if row.deleted || row.hidden_reason.is_some() {
                Vec::new()
            } else {
                paragraphs(&row.body)
            },
            edited_on: row.edited_on,
            deleted: row.deleted,
            hidden_reason: row.hidden_reason,
            syndic_response_on: row.syndic_response_on,
            by_syndic: row.by_syndic,
        })
        .collect())
}

/// A comment's text, trimmed, with browsers' `\r\n` made `\n`.
///
/// # Errors
///
/// Returns the French message to show when it is empty or too long.
pub(crate) fn checked_body(body: &str) -> Result<String, String> {
    let body = body.replace("\r\n", "\n").trim().to_owned();
    if body.is_empty() {
        return Err("Le commentaire est vide.".to_owned());
    }
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(format!(
            "Le commentaire dépasse {MAX_BODY_CHARS} caractères."
        ));
    }
    Ok(body)
}

/// The comment form.
#[derive(Debug, Deserialize)]
pub(crate) struct CommentForm {
    body: String,
}

/// `POST /subjects/{subject_id}/comments`.
pub(crate) async fn add_comment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    submission: CommentSubmission,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    let body = match submission.checked_body() {
        Ok(body) => body,
        Err(error) => {
            drop(tx);
            let extras = PageExtras {
                comment_draft: submission.body,
                comment_error: Some(error),
                ..PageExtras::default()
            };
            return render_subject_page(&state, community, user, subject, extras).await;
        }
    };
    let comment =
        insert_comment(&mut tx, community.id, subject, viewer.membership_id, &body).await?;
    store_uploads(
        &state,
        &mut tx,
        community.id,
        subject,
        comment,
        viewer.membership_id,
        submission.uploads,
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("comment added");
    Ok(Redirect::to(&format!("/subjects/{subject}#comment-{comment}")).into_response())
}

/// Inserts a member comment, returning its identifier.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn insert_comment(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    author: MembershipId,
    body: &str,
) -> Result<CommentId, AppError> {
    sqlx::query_scalar!(
        r#"insert into comments (community_id, subject_id, author_membership_id, body)
           values ($1, $2, $3, $4)
           returning id as "id: CommentId""#,
        community as CommunityId,
        subject as SubjectId,
        author as MembershipId,
        body
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// A comment of `subject`, locked for a change by its author.
struct OwnComment {
    body: String,
}

/// Locks `comment` of `subject` for its author: 404 when it is not there,
/// 403 when it is someone else's, 404 once deleted or hidden by the CS.
async fn lock_own_comment(
    conn: &mut PgConnection,
    subject: SubjectId,
    comment: CommentId,
    viewer: MembershipId,
) -> Result<OwnComment, AppError> {
    let row = sqlx::query!(
        r#"select body, author_membership_id as "author: MembershipId",
                  (deleted_at is not null or hidden_at is not null) as "closed!"
           from comments where id = $1 and subject_id = $2
           for update"#,
        comment as CommentId,
        subject as SubjectId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    if row.closed {
        return Err(AppError::NotFound);
    }
    if row.author != viewer {
        return Err(AppError::Forbidden);
    }
    Ok(OwnComment { body: row.body })
}

#[derive(Template)]
#[template(path = "subjects/edit_comment.html")]
struct EditCommentPage {
    layout: Layout,
    subject: SubjectId,
    comment: CommentId,
    body: String,
    error: Option<String>,
}

/// `GET /subjects/{subject_id}/comments/{comment_id}/edit`: the form to
/// change one's comment.
pub(crate) async fn edit_comment_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path((subject, comment)): Path<(SubjectId, CommentId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    let own = lock_own_comment(&mut tx, subject, comment, viewer.membership_id).await?;
    drop(tx);
    let page = EditCommentPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        subject,
        comment,
        body: own.body,
        error: None,
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

/// `POST /subjects/{subject_id}/comments/{comment_id}/edit`.
pub(crate) async fn edit_comment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path((subject, comment)): Path<(SubjectId, CommentId)>,
    Form(form): Form<CommentForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    let own = lock_own_comment(&mut tx, subject, comment, viewer.membership_id).await?;
    let body = match checked_body(&form.body) {
        Ok(body) => body,
        Err(error) => {
            drop(tx);
            let page = EditCommentPage {
                layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
                subject,
                comment,
                body: form.body,
                error: Some(error),
            };
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Html(page.render().map_err(AppError::internal)?),
            )
                .into_response());
        }
    };
    if body != own.body {
        sqlx::query!(
            "update comments set body = $2, edited_at = now() where id = $1",
            comment as CommentId,
            body
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#comment-{comment}")).into_response())
}

/// `POST /subjects/{subject_id}/comments/{comment_id}/delete`: its author
/// deletes it; the row stays, its text is no longer shown.
pub(crate) async fn delete_comment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path((subject, comment)): Path<(SubjectId, CommentId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    lock_own_comment(&mut tx, subject, comment, viewer.membership_id).await?;
    sqlx::query!(
        "update comments set deleted_at = now() where id = $1",
        comment as CommentId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let files = delete_comment_files(&mut tx, comment, viewer.membership_id).await?;
    tx.commit().await.map_err(AppError::internal)?;
    remove_files(&state, &files).await;
    tracing::info!("comment deleted by its author");
    Ok(Redirect::to(&format!("/subjects/{subject}#comment-{comment}")).into_response())
}

const MAX_REASON_CHARS: usize = 500;

/// The hide form: why the CS hides the comment, shown in its place.
#[derive(Debug, Deserialize)]
pub(crate) struct HideForm {
    reason: String,
}

/// `POST /subjects/{subject_id}/comments/{comment_id}/hide`: a CS member
/// hides another member's comment, with a reason shown in its place.
pub(crate) async fn hide_comment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path((subject, comment)): Path<(SubjectId, CommentId)>,
    Form(form): Form<HideForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    let target = sqlx::query!(
        r#"select author_membership_id as "author: MembershipId",
                  (deleted_at is not null or hidden_at is not null) as "closed!"
           from comments where id = $1 and subject_id = $2
           for update"#,
        comment as CommentId,
        subject as SubjectId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    if target.closed {
        return Ok(Redirect::to(&format!("/subjects/{subject}#comment-{comment}")).into_response());
    }
    if target.author == viewer.membership_id {
        // One's own comment is deleted, not hidden.
        return Err(AppError::Forbidden);
    }
    let reason = form.reason.trim();
    let refusal = if reason.is_empty() {
        Some(
            "Indiquez pourquoi ce commentaire est masqué : le motif s'affiche à sa place."
                .to_owned(),
        )
    } else if reason.chars().count() > MAX_REASON_CHARS {
        Some(format!("Motif : {MAX_REASON_CHARS} caractères au plus."))
    } else {
        None
    };
    if let Some(refusal) = refusal {
        drop(tx);
        let extras = PageExtras {
            hide_error: Some((comment, refusal)),
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    sqlx::query!(
        "update comments set hidden_at = now(), hidden_by_membership_id = $2, hidden_reason = $3
         where id = $1",
        comment as CommentId,
        viewer.membership_id as MembershipId,
        reason
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::CommentHidden,
        json!({ "comment_id": comment, "reason": reason }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("comment hidden by the CS");
    Ok(Redirect::to(&format!("/subjects/{subject}#comment-{comment}")).into_response())
}

/// The Syndic response form, as typed by a CS member.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct SyndicResponseForm {
    pub(crate) received_on: String,
    pub(crate) body: String,
}

/// `POST /subjects/{subject_id}/syndic-response`: a CS member records what
/// the Syndic answered, until the Syndic can sign in (0033).
pub(crate) async fn record_syndic_response(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<SyndicResponseForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    // The Syndic never takes part in a private subject (decisions.md).
    if !viewer.is_cs || shown.is_private() {
        return Err(AppError::Forbidden);
    }
    let body = checked_body(&form.body);
    let received_on = time::Date::parse(
        form.received_on.trim(),
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| "Indiquez la date de la réponse du Syndic.".to_owned())
    .and_then(|date| {
        if date > time::OffsetDateTime::now_utc().date() {
            Err("La date de la réponse ne peut pas être dans le futur.".to_owned())
        } else {
            Ok(date)
        }
    });
    let (body, received_on) = match (body, received_on) {
        (Ok(body), Ok(date)) => (body, date),
        (body, date) => {
            drop(tx);
            let errors: Vec<String> = [body.err(), date.err()].into_iter().flatten().collect();
            let extras = PageExtras {
                syndic_error: Some(errors.join(" ")),
                syndic_draft: form,
                ..PageExtras::default()
            };
            return render_subject_page(&state, community, user, subject, extras).await;
        }
    };
    let comment = sqlx::query_scalar!(
        r#"insert into comments (community_id, subject_id, author_membership_id, kind, thread,
                                 body)
           values ($1, $2, $3, 'syndic_response', 'syndic', $4)
           returning id as "id: CommentId""#,
        community.id as CommunityId,
        subject as SubjectId,
        viewer.membership_id as MembershipId,
        body
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::SyndicResponseRecorded,
        json!({ "comment_id": comment, "received_on": received_on.to_string() }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("syndic response recorded");
    Ok(Redirect::to(&format!("/subjects/{subject}#comment-{comment}")).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_is_trimmed_and_bounded() {
        assert_eq!(
            checked_body(" Bonjour\r\n\r\nà tous ").unwrap(),
            "Bonjour\n\nà tous"
        );
        assert_eq!(checked_body("  ").unwrap_err(), "Le commentaire est vide.");
        assert!(checked_body(&"a".repeat(10_001)).is_err());
    }
}

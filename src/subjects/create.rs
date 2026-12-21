//! Proposing a subject: owners and co-members (CS included), not the
//! Syndic. The subject starts `pending`; the CS is told (email 04), except
//! its author.

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::jobs::job::{Job, SubjectEmail, enqueue_job};
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::Viewer;

const MAX_TITLE_CHARS: usize = 200;
const MAX_DESCRIPTION_CHARS: usize = 20_000;

/// The form, as typed.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct SubjectForm {
    pub(crate) title: String,
    pub(crate) description: String,
}

#[derive(Template)]
#[template(path = "subjects/new.html")]
struct NewSubjectPage {
    layout: Layout,
    form: SubjectForm,
    errors: Vec<String>,
}

/// The form trimmed, with browsers' `\r\n` made `\n`, and its problems.
pub(crate) fn checked(form: SubjectForm) -> (SubjectForm, Vec<String>) {
    let form = SubjectForm {
        title: form.title.trim().to_owned(),
        description: form.description.replace("\r\n", "\n").trim().to_owned(),
    };
    let mut errors = Vec::new();
    if form.title.is_empty() {
        errors.push("Donnez un titre au sujet.".to_owned());
    } else if form.title.chars().count() > MAX_TITLE_CHARS {
        errors.push(format!("Titre : {MAX_TITLE_CHARS} caractères au plus."));
    }
    if form.description.is_empty() {
        errors.push("Décrivez le sujet en quelques lignes.".to_owned());
    } else if form.description.chars().count() > MAX_DESCRIPTION_CHARS {
        errors.push(format!(
            "Description : {MAX_DESCRIPTION_CHARS} caractères au plus."
        ));
    }
    (form, errors)
}

async fn page(
    state: &AppState,
    community: &CurrentCommunity,
    user: &CurrentUser,
    form: SubjectForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let layout = Layout::for_viewer(state, community, Some(user), Section::Subjects).await?;
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = NewSubjectPage {
        layout,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /subjects/new`.
pub(crate) async fn new_subject_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    Viewer::of(&mut conn, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    drop(conn);
    page(
        &state,
        &community,
        &user,
        SubjectForm::default(),
        Vec::new(),
    )
    .await
}

/// `POST /subjects/new`.
pub(crate) async fn create_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Form(form): Form<SubjectForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let (form, errors) = checked(form);
    if !errors.is_empty() {
        drop(tx);
        return page(&state, &community, &user, form, errors).await;
    }
    let subject = sqlx::query_scalar!(
        r#"insert into subjects (community_id, author_membership_id, title, description, visibility)
           values ($1, $2, $3, $4, 'public')
           returning id as "id: SubjectId""#,
        community.id as CommunityId,
        viewer.membership_id as MembershipId,
        form.title,
        form.description
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_subject_event(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        SubjectEvent::Created,
        json!({}),
    )
    .await
    .map_err(AppError::internal)?;
    tell_the_cs(&mut tx, community.id, subject, viewer.membership_id).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("subject proposed");
    Ok(Redirect::to(&format!("/subjects/{subject}")).into_response())
}

/// Queues email 04 for every current CS member but the author.
async fn tell_the_cs(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    author: MembershipId,
) -> Result<(), AppError> {
    let members = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from cs_mandates c join memberships m on m.id = c.membership_id
           where c.community_id = $1 and c.ended_on is null and m.status = 'active'
             and m.id <> $2"#,
        community as CommunityId,
        author as MembershipId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    for recipient in members {
        let job = Job::SubjectPendingEmail(SubjectEmail {
            community_id: community,
            subject_id: subject,
            recipient,
        });
        let dedup = format!("subject_pending:{subject}:{recipient}");
        enqueue_job(&mut *conn, &job, Some(&dedup))
            .await
            .map_err(AppError::internal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_description_are_required_and_bounded() {
        let (_, errors) = checked(SubjectForm {
            title: "  ".to_owned(),
            description: String::new(),
        });
        assert_eq!(errors.len(), 2);
        let (form, errors) = checked(SubjectForm {
            title: " Interphone ".to_owned(),
            description: "Ligne 1\r\n\r\nLigne 2 ".to_owned(),
        });
        assert!(errors.is_empty());
        assert_eq!(form.title, "Interphone");
        assert_eq!(form.description, "Ligne 1\n\nLigne 2");
        let (_, errors) = checked(SubjectForm {
            title: "a".repeat(201),
            description: "ok".to_owned(),
        });
        assert_eq!(errors, ["Titre : 200 caractères au plus."]);
    }
}

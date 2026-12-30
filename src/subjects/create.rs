//! Proposing a subject: owners and co-members (CS included), not the
//! Syndic. The subject starts `pending`; the CS is told (email 04), except
//! its author. A private subject (0021) comes with the participants its
//! author chose; its visibility never changes afterwards.

use askama::Template;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::SubjectVisibility;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::jobs::job::{Job, SubjectEmail, enqueue_job};
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::subjects::attachments::{CommentSubmission, store_uploads};
use crate::subjects::comments::insert_comment;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::participants::{self, ParticipantChoice, choices, chosen};
use crate::subjects::tags::{self, tag_names};
use crate::subjects::view::Viewer;

const MAX_TITLE_CHARS: usize = 200;
const MAX_DESCRIPTION_CHARS: usize = 20_000;
/// The most documents sent with a new subject; more go in the discussion.
const MAX_CREATION_FILES: usize = 5;
/// The comment that carries a new subject's documents.
const DOCUMENTS_COMMENT: &str = "Documents joints à la création du sujet.";

/// The form, as typed.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct SubjectForm {
    pub(crate) title: String,
    pub(crate) description: String,
}

/// The new-subject form as typed: the subject, its visibility and, for a
/// private one, the ticked participants.
#[derive(Debug, Default)]
struct NewSubjectInput {
    form: SubjectForm,
    /// `None` when the visibility sent is neither public nor private.
    visibility: Option<SubjectVisibility>,
    ticked: Vec<String>,
    /// Comma-separated tag names.
    tags: String,
}

impl NewSubjectInput {
    fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        let mut input = Self {
            visibility: Some(SubjectVisibility::Public),
            ..Self::default()
        };
        for (name, value) in pairs {
            match name.as_str() {
                "title" => input.form.title = value,
                "description" => input.form.description = value,
                "visibility" => {
                    input.visibility = match value.as_str() {
                        "public" => Some(SubjectVisibility::Public),
                        "private" => Some(SubjectVisibility::Private),
                        _ => None,
                    }
                }
                "participant" => input.ticked.push(value),
                "tags" => input.tags = value,
                _ => {}
            }
        }
        input
    }

    fn is_private(&self) -> bool {
        self.visibility == Some(SubjectVisibility::Private)
    }

    fn is_ticked(&self, choice: &ParticipantChoice) -> bool {
        self.ticked.contains(&choice.membership_id.to_string())
    }
}

#[derive(Template)]
#[template(path = "subjects/new.html")]
struct NewSubjectPage {
    layout: Layout,
    input: NewSubjectInput,
    participant_choices: Vec<ParticipantChoice>,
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
    input: NewSubjectInput,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let layout = Layout::for_viewer(state, community, Some(user), Section::Subjects).await?;
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let author = std::iter::once(user.membership_id).collect();
    let participant_choices = choices(&mut conn, community.id, &author).await?;
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = NewSubjectPage {
        layout,
        input,
        participant_choices,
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
    let input = NewSubjectInput {
        visibility: Some(SubjectVisibility::Public),
        ..NewSubjectInput::default()
    };
    page(&state, &community, &user, input, Vec::new()).await
}

/// `POST /subjects/new`.
pub(crate) async fn create_subject(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    submission: CommentSubmission,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let input = NewSubjectInput::from_pairs(submission.pairs);
    let (form, mut errors) = checked(input.form);
    errors.extend(submission.refusal);
    if submission.uploads.len() > MAX_CREATION_FILES {
        errors.push(format!(
            "Documents : {MAX_CREATION_FILES} fichiers au plus à la création du sujet ; vous pourrez en joindre d'autres dans la discussion."
        ));
    }
    if !errors.is_empty() && !submission.uploads.is_empty() {
        errors.push("Choisissez de nouveau vos documents : ils ne sont pas conservés quand le formulaire est refusé.".to_owned());
    }
    let input = NewSubjectInput { form, ..input };
    let author = std::iter::once(viewer.membership_id).collect();
    let offered = choices(&mut tx, community.id, &author).await?;
    let people = match (input.visibility, chosen(&input.ticked, &offered)) {
        (None, _) => {
            errors.push("Choisissez si le sujet est public ou privé.".to_owned());
            Vec::new()
        }
        (Some(SubjectVisibility::Public), _) if !input.ticked.is_empty() => {
            errors.push("Les participants ne concernent qu'un sujet privé.".to_owned());
            Vec::new()
        }
        (Some(_), Ok(people)) => people,
        (Some(_), Err(error)) => {
            errors.push(error);
            Vec::new()
        }
    };
    let tag_names = tag_names(&input.tags).unwrap_or_else(|tag_errors| {
        errors.extend(tag_errors);
        Vec::new()
    });
    let Some(visibility) = input.visibility.filter(|_| errors.is_empty()) else {
        drop(tx);
        return page(&state, &community, &user, input, errors).await;
    };
    let subject = sqlx::query_scalar!(
        r#"insert into subjects (community_id, author_membership_id, title, description, visibility)
           values ($1, $2, $3, $4, $5)
           returning id as "id: SubjectId""#,
        community.id as CommunityId,
        viewer.membership_id as MembershipId,
        input.form.title,
        input.form.description,
        visibility as SubjectVisibility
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
    participants::add(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        &people,
    )
    .await?;
    // Already checked against the limit: a new subject has no tag yet.
    if let Err(error) = tags::attach(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        &tag_names,
    )
    .await?
    {
        return Err(AppError::internal(error));
    }
    if !submission.uploads.is_empty() {
        let comment = insert_comment(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            DOCUMENTS_COMMENT,
        )
        .await?;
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
    }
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

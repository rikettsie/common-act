//! Tags of a subject (0022). A subject's author and the CS tag it while it
//! is pending or open; once it is closed, the CS alone, to file past
//! decisions. Typing a new name creates the tag (`decisions.md`: any member
//! may create tags); names are case-insensitive (`citext`), so « travaux »
//! reuses « Travaux ».
//!
//! A tag is suggested to a member only if it is used on a subject they may
//! see, so a name chosen on a private subject does not leak.

use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::SubjectStatus;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId, TagId};
use crate::error::AppError;
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::list::{StatusView, tag_url};
use crate::subjects::view::{
    PageExtras, ShownSubject, Viewer, render_subject_page, visible_subject,
};

/// The most tags a subject carries.
pub(crate) const MAX_TAGS_PER_SUBJECT: usize = 5;
const MAX_TAG_CHARS: usize = 40;

/// A tag on a subject.
#[derive(Debug, Clone)]
pub(crate) struct TagView {
    pub(crate) id: TagId,
    pub(crate) name: String,
    /// Every subject with this tag, in the list.
    pub(crate) url: String,
}

/// A tag name as typed, trimmed and checked. Commas are refused: the
/// new-subject form separates tags with them.
pub(crate) fn tag_name(text: &str) -> Result<String, String> {
    let name = text.trim();
    if name.is_empty() {
        return Err("Donnez un nom à l'étiquette.".to_owned());
    }
    if name.contains(',') {
        return Err("Une étiquette ne contient pas de virgule.".to_owned());
    }
    if name.chars().count() > MAX_TAG_CHARS {
        return Err(format!("Étiquette : {MAX_TAG_CHARS} caractères au plus."));
    }
    Ok(name.to_owned())
}

/// Tags typed as a comma-separated list, each checked; blanks are skipped
/// and a name repeated in another case is kept once.
pub(crate) fn tag_names(text: &str) -> Result<Vec<String>, Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    for part in text.split(',').filter(|part| !part.trim().is_empty()) {
        match tag_name(part) {
            Ok(name) => {
                if !names
                    .iter()
                    .any(|known| known.to_lowercase() == name.to_lowercase())
                {
                    names.push(name);
                }
            }
            Err(error) => errors.push(error),
        }
    }
    if names.len() > MAX_TAGS_PER_SUBJECT {
        errors.push(too_many());
    }
    if errors.is_empty() {
        Ok(names)
    } else {
        Err(errors)
    }
}

fn too_many() -> String {
    format!("Un sujet porte {MAX_TAGS_PER_SUBJECT} étiquettes au plus.")
}

/// Whether a subject in this status is closed: decided, handed over,
/// done, abandoned or withdrawn.
fn is_closed(status: SubjectStatus) -> bool {
    match status {
        SubjectStatus::Pending | SubjectStatus::Open => false,
        SubjectStatus::Decided
        | SubjectStatus::HandedToSyndic
        | SubjectStatus::Acknowledged
        | SubjectStatus::Done
        | SubjectStatus::Closed
        | SubjectStatus::Abandoned
        | SubjectStatus::Withdrawn => true,
    }
}

/// Whether `viewer` may change the tags of `subject`.
pub(crate) fn may_tag(viewer: Viewer, subject: &ShownSubject) -> bool {
    viewer.is_cs || (subject.author_id == viewer.membership_id && !is_closed(subject.status))
}

/// The tags of `subject`, by name.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn tags_of(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<Vec<TagView>, AppError> {
    let rows = sqlx::query!(
        r#"select t.id as "id: TagId", t.name::text as "name!"
           from subject_tags st join tags t on t.id = st.tag_id
           where st.subject_id = $1
           order by t.name"#,
        subject as SubjectId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| TagView {
            id: row.id,
            url: tag_url(StatusView::All, &row.name),
            name: row.name,
        })
        .collect())
}

/// The tags used on subjects `viewer` may see, by name.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn suggestions(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
) -> Result<Vec<String>, AppError> {
    sqlx::query_scalar!(
        r#"select distinct t.name::text as "name!"
           from tags t
           join subject_tags st on st.tag_id = t.id
           join subjects s on s.id = st.subject_id
           where t.community_id = $1
             and can_see_subject(s.id, $2, $3)
           order by 1"#,
        community as CommunityId,
        viewer.membership_id as MembershipId,
        viewer.is_cs
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)
}

/// Puts `names` on `subject`, creating the tags not known yet, each new one
/// recorded in its history. Names already on it are skipped; past
/// [`MAX_TAGS_PER_SUBJECT`], nothing is added and the reason is returned.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn attach(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    actor: MembershipId,
    names: &[String],
) -> Result<Result<(), String>, AppError> {
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        let id = sqlx::query_scalar!(
            r#"insert into tags (community_id, name) values ($1, $2)
               on conflict (community_id, name) do update set name = tags.name
               returning id as "id: TagId""#,
            community as CommunityId,
            name
        )
        .fetch_one(&mut *conn)
        .await
        .map_err(AppError::internal)?;
        ids.push(id);
    }
    let current: Vec<TagId> = sqlx::query_scalar!(
        r#"select tag_id as "id: TagId" from subject_tags where subject_id = $1"#,
        subject as SubjectId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let new: Vec<TagId> = ids.into_iter().filter(|id| !current.contains(id)).collect();
    if current.len() + new.len() > MAX_TAGS_PER_SUBJECT {
        return Ok(Err(too_many()));
    }
    for tag in new {
        sqlx::query!(
            "insert into subject_tags (subject_id, tag_id, community_id) values ($1, $2, $3)",
            subject as SubjectId,
            tag as TagId,
            community as CommunityId
        )
        .execute(&mut *conn)
        .await
        .map_err(AppError::internal)?;
        record_subject_event(
            conn,
            community,
            subject,
            actor,
            SubjectEvent::TagAdded,
            json!({ "tag_id": tag }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    Ok(Ok(()))
}

/// The add-a-tag form.
#[derive(Debug, Deserialize)]
pub(crate) struct TagForm {
    name: String,
}

/// Opens `subject` for a tag change by `user`: the subject locked, if they
/// may see it and change its tags.
async fn lock_for_tagging(
    conn: &mut PgConnection,
    community: CommunityId,
    user: &CurrentUser,
    subject: SubjectId,
) -> Result<Viewer, AppError> {
    let viewer = Viewer::of(&mut *conn, community, user)
        .await?
        .ok_or(AppError::NotFound)?;
    sqlx::query!(
        "select id from subjects where id = $1 for update",
        subject as SubjectId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let shown = visible_subject(&mut *conn, community, viewer, subject).await?;
    if !may_tag(viewer, &shown) {
        return Err(AppError::Forbidden);
    }
    Ok(viewer)
}

/// `POST /subjects/{subject_id}/tags`.
pub(crate) async fn add_tag(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<TagForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = lock_for_tagging(&mut tx, community.id, &user, subject).await?;
    let refusal = match tag_name(&form.name) {
        Ok(name) => attach(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            &[name],
        )
        .await?
        .err(),
        Err(error) => Some(error),
    };
    if let Some(error) = refusal {
        drop(tx);
        let extras = PageExtras {
            tag_draft: form.name,
            tag_error: Some(error),
            ..PageExtras::default()
        };
        return render_subject_page(&state, community, user, subject, extras).await;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#tags")).into_response())
}

/// `POST /subjects/{subject_id}/tags/{tag_id}/remove`.
pub(crate) async fn remove_tag(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path((subject, tag)): Path<(SubjectId, TagId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = lock_for_tagging(&mut tx, community.id, &user, subject).await?;
    let removed = sqlx::query!(
        "delete from subject_tags where subject_id = $1 and tag_id = $2",
        subject as SubjectId,
        tag as TagId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .rows_affected();
    if removed > 0 {
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            viewer.membership_id,
            SubjectEvent::TagRemoved,
            json!({ "tag_id": tag }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#tags")).into_response())
}

/// The tags of a subject page: the subject's, and what the viewer may add.
pub(crate) struct TagSection {
    pub(crate) items: Vec<TagView>,
    pub(crate) can_tag: bool,
    /// Tags the viewer may pick, those already on the subject left out.
    pub(crate) suggestions: Vec<String>,
}

impl TagSection {
    pub(crate) fn may_add_a_tag(&self) -> bool {
        self.can_tag && self.items.len() < MAX_TAGS_PER_SUBJECT
    }
}

/// The tag section of `subject`, as `viewer` sees it.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn tag_section(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: crate::subjects::view::Viewer,
    subject: &crate::subjects::view::ShownSubject,
) -> Result<TagSection, AppError> {
    let items = tags_of(&mut *conn, subject.id).await?;
    let can_tag = may_tag(viewer, subject);
    let suggestions = if can_tag {
        suggestions(&mut *conn, community, viewer)
            .await?
            .into_iter()
            .filter(|name| !items.iter().any(|tag| &tag.name == name))
            .collect()
    } else {
        Vec::new()
    };
    Ok(TagSection {
        items,
        can_tag,
        suggestions,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comma_separated_list_is_trimmed_and_kept_once_per_name() {
        assert_eq!(
            tag_names(" Travaux , hall,, travaux ,Hall "),
            Ok(vec!["Travaux".to_owned(), "hall".to_owned()])
        );
        assert_eq!(tag_names("  "), Ok(Vec::new()));
    }

    #[test]
    fn more_than_five_tags_or_a_too_long_name_are_refused() {
        assert!(tag_names("a, b, c, d, e, f").is_err());
        assert!(tag_name(&"a".repeat(41)).is_err());
        assert!(tag_name(&"é".repeat(40)).is_ok());
    }
}

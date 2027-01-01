//! The contacts involved in a subject (« Intervenants »): the CS attaches
//! them from the book and detaches them; whoever sees the subject sees their
//! name and role, the CS with a link to their card.

use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::ids::{CommunityId, ContactId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{Viewer, visible_subject};

/// A contact involved in a subject.
#[derive(Debug, Clone)]
pub(crate) struct Involved {
    pub(crate) id: ContactId,
    pub(crate) name: String,
    pub(crate) role: String,
    /// Archived since: still named, as a former contact.
    pub(crate) archived: bool,
}

/// What the subject page shows of its contacts.
#[derive(Debug, Clone, Default)]
pub(crate) struct ContactsSection {
    pub(crate) involved: Vec<Involved>,
    /// For the CS: the book's contacts not yet involved, as « name — role ».
    pub(crate) choices: Vec<(ContactId, String)>,
    /// The CS manages them and follows the links to their cards.
    pub(crate) is_cs: bool,
}

/// The contacts section of `subject` for `viewer`.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn contacts_section(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
    subject: SubjectId,
) -> Result<ContactsSection, AppError> {
    let involved = sqlx::query_as!(
        Involved,
        r#"select c.id as "id: ContactId", c.name, c.role, c.archived_at is not null as "archived!"
           from subject_contacts sc join contacts c on c.id = sc.contact_id
           where sc.subject_id = $1 and sc.community_id = $2
           order by lower(c.name), c.id"#,
        subject as SubjectId,
        community as CommunityId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let choices = if viewer.is_cs {
        sqlx::query!(
            r#"select c.id as "id: ContactId", c.name, c.role from contacts c
               where c.community_id = $1 and c.archived_at is null
                 and not exists (select 1 from subject_contacts sc
                                 where sc.subject_id = $2 and sc.contact_id = c.id)
               order by lower(c.name), c.id"#,
            community as CommunityId,
            subject as SubjectId
        )
        .fetch_all(&mut *conn)
        .await
        .map_err(AppError::internal)?
        .into_iter()
        .map(|row| (row.id, format!("{} — {}", row.name, row.role)))
        .collect()
    } else {
        Vec::new()
    };
    Ok(ContactsSection {
        involved,
        choices,
        is_cs: viewer.is_cs,
    })
}

/// The attach form.
#[derive(Debug, Deserialize)]
pub(crate) struct AttachForm {
    contact_id: ContactId,
}

/// The CS member looking at `subject`, or why not.
async fn cs_viewer(
    conn: &mut PgConnection,
    community: CommunityId,
    user: &CurrentUser,
    subject: SubjectId,
) -> Result<MembershipId, AppError> {
    let viewer = Viewer::of(&mut *conn, community, user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(conn, community, viewer, subject).await?;
    if !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    Ok(viewer.membership_id)
}

/// `POST /subjects/{subject_id}/contacts`: names a contact as involved.
pub(crate) async fn attach(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<AttachForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let member = cs_viewer(&mut tx, community.id, &user, subject).await?;
    let name = sqlx::query_scalar!(
        "select name from contacts where id = $1 and community_id = $2 and archived_at is null",
        form.contact_id as ContactId,
        community.id as CommunityId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    let added = sqlx::query!(
        "insert into subject_contacts (subject_id, contact_id, community_id, added_by_membership_id)
         values ($1, $2, $3, $4)
         on conflict do nothing",
        subject as SubjectId,
        form.contact_id as ContactId,
        community.id as CommunityId,
        member as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .rows_affected();
    if added > 0 {
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            member,
            SubjectEvent::ContactAttached,
            json!({ "contact_id": form.contact_id, "name": name }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#contacts")).into_response())
}

/// `POST /subjects/{subject_id}/contacts/{contact_id}/detach`.
pub(crate) async fn detach(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path((subject, contact)): Path<(SubjectId, ContactId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let member = cs_viewer(&mut tx, community.id, &user, subject).await?;
    let removed = sqlx::query_scalar!(
        r#"with gone as (
               delete from subject_contacts
               where subject_id = $1 and contact_id = $2 and community_id = $3
               returning contact_id
           )
           select c.name from gone join contacts c on c.id = gone.contact_id"#,
        subject as SubjectId,
        contact as ContactId,
        community.id as CommunityId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if let Some(name) = removed {
        record_subject_event(
            &mut tx,
            community.id,
            subject,
            member,
            SubjectEvent::ContactDetached,
            json!({ "contact_id": contact, "name": name }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/subjects/{subject}#contacts")).into_response())
}

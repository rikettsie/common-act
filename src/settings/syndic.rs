//! The Syndic's contacts: `syndic` memberships, `listed` until the handoff
//! emails (0032) and the optional sign-in (0033). Adding one sends nothing.
//! The history records ids only, never an address or a name.

use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::admin::{PersonName, find_or_create_user};
use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::auth::session::revoke_member_access;
use crate::domain::enums::{MembershipRole, MembershipStatus};
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::lots::fields;
use crate::lots::list::display_name;
use crate::settings::identity::{SettingsState, render_settings};

/// A contact of the Syndic, as listed to the CS.
pub(crate) struct SyndicContact {
    pub(crate) id: MembershipId,
    pub(crate) name: String,
    pub(crate) email: String,
}

/// The add-a-contact form, as typed.
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub(crate) struct ContactForm {
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) email: String,
}

/// The current contacts of the Syndic in `community`.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn syndic_contacts(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Vec<SyndicContact>, AppError> {
    let rows = sqlx::query!(
        r#"select m.id as "id: MembershipId", u.first_name, u.last_name, u.email::text as email
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and m.role = 'syndic'
             and m.status in ('listed', 'invited', 'active')
           order by u.last_name, u.first_name"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| SyndicContact {
            id: row.id,
            name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            email: row.email.unwrap_or_default(),
        })
        .collect())
}

fn refused(form: ContactForm, errors: Vec<String>) -> SettingsState {
    SettingsState {
        contact_form: form,
        contact_errors: errors,
        ..SettingsState::default()
    }
}

/// `POST /settings/syndic-contacts`.
pub(crate) async fn add_contact(
    State(state): State<AppState>,
    cs: CsMember,
    Form(form): Form<ContactForm>,
) -> Result<Response, AppError> {
    let first_name = fields::person_name(&form.first_name, "Prénom");
    let last_name = fields::person_name(&form.last_name, "Nom");
    let email = fields::email(&form.email);
    let (name, email) = match (first_name, last_name, email) {
        (Ok(first_name), Ok(last_name), Ok(email)) => (
            PersonName {
                first_name,
                last_name,
            },
            email,
        ),
        (first_name, last_name, email) => {
            let errors = [first_name.err(), last_name.err(), email.err()]
                .into_iter()
                .flatten()
                .collect();
            return render_settings(&state, cs, refused(form, errors)).await;
        }
    };

    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    sqlx::query!(
        "select id from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let existing = sqlx::query!(
        r#"select m.role as "role: MembershipRole", m.status as "status: MembershipStatus"
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and u.email = $2::text::citext"#,
        cs.community.id as CommunityId,
        email.to_string()
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let reusable = matches!(
        &existing,
        Some(member) if member.role == MembershipRole::Syndic && member.status == MembershipStatus::Removed
    );
    if existing.is_some() && !reusable {
        drop(tx);
        let error = "Cette adresse est déjà celle d'un membre de la copropriété.".to_owned();
        return render_settings(&state, cs, refused(form, vec![error])).await;
    }
    let user = find_or_create_user(&mut tx, &email, Some(&name))
        .await
        .map_err(AppError::internal)?;
    let contact = listed_contact(&mut tx, cs.community.id, user).await?;
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::SyndicChanged,
        json!({ "action": "contact_added", "membership_id": contact }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("syndic contact added");
    Ok(Redirect::to("/settings").into_response())
}

/// A `listed` Syndic membership for `user`: a removed one is reused, as a
/// person has one membership per community.
async fn listed_contact(
    conn: &mut PgConnection,
    community: CommunityId,
    user: UserId,
) -> Result<MembershipId, AppError> {
    sqlx::query_scalar!(
        r#"insert into memberships (community_id, user_id, role, status, invited_at, digest_enabled)
           values ($1, $2, 'syndic', 'listed', null, false)
           on conflict (community_id, user_id) do update
               set status = 'listed', removed_at = null, invited_at = null, joined_at = null
               where memberships.role = 'syndic' and memberships.status = 'removed'
           returning id as "id: MembershipId""#,
        community as CommunityId,
        user as UserId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// `POST /settings/syndic-contacts/{membership_id}/remove`.
pub(crate) async fn remove_contact(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<MembershipId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let user = sqlx::query_scalar!(
        r#"update memberships set status = 'removed', removed_at = now()
           where id = $1 and community_id = $2 and role = 'syndic'
             and status in ('listed', 'invited', 'active')
           returning user_id as "user_id: UserId""#,
        contact as MembershipId,
        cs.community.id as CommunityId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    revoke_member_access(&mut tx, user, cs.community.id).await?;
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::SyndicChanged,
        json!({ "action": "contact_removed", "membership_id": contact }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("syndic contact removed");
    Ok(Redirect::to("/settings").into_response())
}

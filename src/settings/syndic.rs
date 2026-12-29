//! The Syndic's contacts: `syndic` memberships, active once added, so that
//! the CS can hand them decisions (0032) and they can sign in (0033).
//! Adding one sends nothing: they are emailed only when the CS hands or
//! shows them a subject.
//! The history records ids only, never an address or a name.

use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use lettre::Address;
use serde_json::json;
use sqlx::PgConnection;

use crate::admin::{PersonName, find_or_create_user};
use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::auth::session::revoke_member_access;
use crate::domain::enums::{MembershipRole, MembershipStatus};
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::domain::phone::{phone_links, phone_numbers};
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
    pub(crate) job_title: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) phone_numbers: Vec<String>,
}

impl SyndicContact {
    /// Each phone number with its `tel:` address.
    pub(crate) fn phone_links(&self) -> Vec<(&str, String)> {
        phone_links(&self.phone_numbers)
    }
}

/// The add-a-contact form, as typed.
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub(crate) struct ContactForm {
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) email: String,
    #[serde(default)]
    pub(crate) job_title: String,
    #[serde(default)]
    pub(crate) description: String,
    /// One number per line.
    #[serde(default)]
    pub(crate) phone_numbers: String,
}

const MAX_JOB_TITLE_CHARS: usize = 100;
const MAX_DESCRIPTION_CHARS: usize = 500;
/// A contact's details for this community, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContactDetails {
    pub(super) job_title: Option<String>,
    pub(super) description: Option<String>,
    pub(super) phone_numbers: Option<Vec<String>>,
}

/// An optional text: empty means none.
fn optional_text(text: &str, max: usize, label: &str) -> Result<Option<String>, String> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    if text.chars().count() > max {
        return Err(format!("{label} : {max} caractères au plus."));
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// The job title, description and phone numbers, checked.
pub(super) fn details(
    job_title: &str,
    description: &str,
    phones: &str,
) -> Result<ContactDetails, Vec<String>> {
    match (
        optional_text(job_title, MAX_JOB_TITLE_CHARS, "Fonction"),
        optional_text(description, MAX_DESCRIPTION_CHARS, "Description"),
        phone_numbers(phones),
    ) {
        (Ok(job_title), Ok(description), Ok(phone_numbers)) => Ok(ContactDetails {
            job_title,
            description,
            phone_numbers,
        }),
        (job_title, description, phone_numbers) => Err([job_title.err(), description.err()]
            .into_iter()
            .flatten()
            .chain(phone_numbers.err().into_iter().flatten())
            .collect()),
    }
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
        r#"select m.id as "id: MembershipId", u.first_name, u.last_name, u.email::text as email,
                  m.contact_job_title, m.contact_description, m.contact_phone_numbers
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
            job_title: row.contact_job_title,
            description: row.contact_description,
            phone_numbers: row.contact_phone_numbers.unwrap_or_default(),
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
    let contact_details = details(&form.job_title, &form.description, &form.phone_numbers);
    let (name, email, contact_details) = match (first_name, last_name, email, contact_details) {
        (Ok(first_name), Ok(last_name), Ok(email), Ok(contact_details)) => (
            PersonName {
                first_name,
                last_name,
            },
            email,
            contact_details,
        ),
        (first_name, last_name, email, contact_details) => {
            let errors = [first_name.err(), last_name.err(), email.err()]
                .into_iter()
                .flatten()
                .chain(contact_details.err().into_iter().flatten())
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
    let known_as = account_names(&mut tx, &email).await?;
    let user = find_or_create_user(&mut tx, &email, Some(&name))
        .await
        .map_err(AppError::internal)?;
    let contact = active_contact(&mut tx, cs.community.id, user, &contact_details).await?;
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
    Ok(Redirect::to(settings_after_saving(known_as.as_ref(), &name)).into_response())
}

/// Where to go once a contact is saved: the settings, saying so when the
/// address belonged to an account under another name, which is kept.
pub(super) fn settings_after_saving(
    known_as: Option<&PersonName>,
    typed: &PersonName,
) -> &'static str {
    match known_as {
        Some(account) if account != typed => "/settings?notice=known-person",
        Some(_) | None => "/settings",
    }
}

/// The names of the account `email` already belongs to, if any.
pub(super) async fn account_names(
    conn: &mut PgConnection,
    email: &Address,
) -> Result<Option<PersonName>, AppError> {
    let row = sqlx::query!(
        "select first_name, last_name from users where email = $1::text::citext",
        email.to_string()
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| PersonName {
        first_name: row.first_name.unwrap_or_default(),
        last_name: row.last_name.unwrap_or_default(),
    }))
}

/// An active Syndic membership for `user`: a removed one is reused, as a
/// person has one membership per community.
async fn active_contact(
    conn: &mut PgConnection,
    community: CommunityId,
    user: UserId,
    contact_details: &ContactDetails,
) -> Result<MembershipId, AppError> {
    sqlx::query_scalar!(
        r#"insert into memberships (community_id, user_id, role, status, invited_at, joined_at,
                                    digest_enabled, contact_job_title, contact_description,
                                    contact_phone_numbers)
           values ($1, $2, 'syndic', 'active', null, now(), false, $3, $4, $5)
           on conflict (community_id, user_id) do update
               set status = 'active', removed_at = null, invited_at = null, joined_at = now(),
                   contact_job_title = excluded.contact_job_title,
                   contact_description = excluded.contact_description,
                   contact_phone_numbers = excluded.contact_phone_numbers
               where memberships.role = 'syndic' and memberships.status = 'removed'
           returning id as "id: MembershipId""#,
        community as CommunityId,
        user as UserId,
        contact_details.job_title.as_deref(),
        contact_details.description.as_deref(),
        contact_details.phone_numbers.as_deref()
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

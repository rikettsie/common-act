//! Editing a Syndic contact: every field, the address included.
//!
//! Names and the address belong to the person's account, shared by every
//! community they are in; the job title, description and phone numbers to
//! the contact for this community. So:
//! - a new address moves the contact to the account of that address (made
//!   if needed), leaving the old account as it is everywhere else;
//! - names are corrected in place only when the account is this contact
//!   alone: another community's CS must not rename someone in ours.
//!
//! The history records ids only, never an address or a name.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use lettre::Address;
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
use crate::layout::{Layout, Section};
use crate::lots::fields;
use crate::settings::syndic::{ContactDetails, account_names, details, settings_after_saving};

/// The edit form, as stored or as typed.
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub(crate) struct EditContactForm {
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: String,
    #[serde(default)]
    email: String,
    /// One number per line.
    #[serde(default)]
    phone_numbers: String,
    #[serde(default)]
    job_title: String,
    #[serde(default)]
    description: String,
}

#[derive(Template)]
#[template(path = "settings/edit_contact.html")]
struct EditContactPage {
    layout: Layout,
    contact: MembershipId,
    form: EditContactForm,
    errors: Vec<String>,
}

/// The contact as it stands, its membership locked until the transaction ends.
struct StoredContact {
    user: UserId,
    email: String,
    name: PersonName,
    details: ContactDetails,
}

async fn stored_contact(
    conn: &mut PgConnection,
    community: CommunityId,
    contact: MembershipId,
) -> Result<StoredContact, AppError> {
    let row = sqlx::query!(
        r#"select m.user_id as "user_id: UserId", u.email::text as "email!",
                  u.first_name, u.last_name,
                  m.contact_job_title, m.contact_description, m.contact_phone_numbers
           from memberships m join users u on u.id = m.user_id
           where m.id = $1 and m.community_id = $2 and m.role = 'syndic'
             and m.status in ('listed', 'invited', 'active')
           for update of m"#,
        contact as MembershipId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    Ok(StoredContact {
        user: row.user_id,
        email: row.email,
        name: PersonName {
            first_name: row.first_name.unwrap_or_default(),
            last_name: row.last_name.unwrap_or_default(),
        },
        details: ContactDetails {
            job_title: row.contact_job_title,
            description: row.contact_description,
            phone_numbers: row.contact_phone_numbers,
        },
    })
}

fn render(
    cs: &CsMember,
    contact: MembershipId,
    form: EditContactForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = EditContactPage {
        layout: Layout::cs(cs, Section::Settings),
        contact,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /settings/syndic-contacts/{membership_id}/edit`.
pub(crate) async fn edit_contact_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<MembershipId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let stored = stored_contact(&mut conn, cs.community.id, contact).await?;
    let form = EditContactForm {
        first_name: stored.name.first_name,
        last_name: stored.name.last_name,
        email: stored.email,
        phone_numbers: stored.details.phone_numbers.unwrap_or_default().join("\n"),
        job_title: stored.details.job_title.unwrap_or_default(),
        description: stored.details.description.unwrap_or_default(),
    };
    render(&cs, contact, form, Vec::new())
}

/// The form, checked.
struct CheckedEdit {
    name: PersonName,
    email: Address,
    details: ContactDetails,
}

fn check(form: &EditContactForm) -> Result<CheckedEdit, Vec<String>> {
    match (
        fields::person_name(&form.first_name, "Prénom"),
        fields::person_name(&form.last_name, "Nom"),
        fields::email(&form.email),
        details(&form.job_title, &form.description, &form.phone_numbers),
    ) {
        (Ok(first_name), Ok(last_name), Ok(email), Ok(details)) => Ok(CheckedEdit {
            name: PersonName {
                first_name,
                last_name,
            },
            email,
            details,
        }),
        (first_name, last_name, email, details) => {
            Err([first_name.err(), last_name.err(), email.err()]
                .into_iter()
                .flatten()
                .chain(details.err().into_iter().flatten())
                .collect())
        }
    }
}

/// Why an edit cannot be saved, in the words shown to the CS.
enum Refusal {
    AddressOfAMember,
    AddressOfARemovedContact,
    NameSharedElsewhere,
}

impl Refusal {
    fn message(&self) -> String {
        match self {
            Self::AddressOfAMember => {
                "Cette adresse est déjà celle d'un membre de la copropriété."
            }
            Self::AddressOfARemovedContact => {
                "Cette adresse est celle d'un contact retiré : ajoutez-la de nouveau plutôt que de modifier ce contact."
            }
            Self::NameSharedElsewhere => {
                "Cette personne est aussi inscrite dans une autre copropriété : son nom ne peut pas être modifié ici."
            }
        }
        .to_owned()
    }
}

/// What saving changed.
struct Saved {
    changed: bool,
    /// The names of the account the new address belonged to, kept as they are.
    known_as: Option<PersonName>,
}

/// Moves the contact to the account of `email`.
async fn change_address(
    conn: &mut PgConnection,
    community: CommunityId,
    contact: MembershipId,
    old_user: UserId,
    edit: &CheckedEdit,
) -> Result<Result<Option<PersonName>, Refusal>, AppError> {
    let existing = sqlx::query!(
        r#"select m.role as "role: MembershipRole", m.status as "status: MembershipStatus"
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and u.email = $2::text::citext"#,
        community as CommunityId,
        edit.email.to_string()
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    if let Some(member) = existing {
        return Ok(Err(
            if member.role == MembershipRole::Syndic && member.status == MembershipStatus::Removed {
                Refusal::AddressOfARemovedContact
            } else {
                Refusal::AddressOfAMember
            },
        ));
    }
    let known_as = account_names(conn, &edit.email).await?;
    let user = find_or_create_user(conn, &edit.email, Some(&edit.name))
        .await
        .map_err(AppError::internal)?;
    sqlx::query!(
        "update memberships set user_id = $2 where id = $1",
        contact as MembershipId,
        user as UserId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    revoke_member_access(conn, old_user, community).await?;
    Ok(Ok(known_as))
}

/// Renames the account, when it is this contact alone.
async fn rename(
    conn: &mut PgConnection,
    contact: MembershipId,
    user: UserId,
    name: &PersonName,
) -> Result<Result<(), Refusal>, AppError> {
    let shared = sqlx::query_scalar!(
        r#"select exists (select 1 from memberships where user_id = $1 and id <> $2)
               or exists (select 1 from platform_admins where user_id = $1) as "shared!""#,
        user as UserId,
        contact as MembershipId
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    if shared {
        return Ok(Err(Refusal::NameSharedElsewhere));
    }
    sqlx::query!(
        "update users set first_name = $2, last_name = $3 where id = $1",
        user as UserId,
        name.first_name,
        name.last_name
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    Ok(Ok(()))
}

async fn save(
    conn: &mut PgConnection,
    community: CommunityId,
    contact: MembershipId,
    edit: &CheckedEdit,
) -> Result<Result<Saved, Refusal>, AppError> {
    let stored = stored_contact(conn, community, contact).await?;
    let address_changed = !stored.email.eq_ignore_ascii_case(edit.email.as_ref());
    let name_changed = stored.name != edit.name;
    let details_changed = stored.details != edit.details;
    let mut known_as = None;
    if address_changed {
        match change_address(conn, community, contact, stored.user, edit).await? {
            Ok(names) => known_as = names,
            Err(refusal) => return Ok(Err(refusal)),
        }
    } else if name_changed
        && let Err(refusal) = rename(conn, contact, stored.user, &edit.name).await?
    {
        return Ok(Err(refusal));
    }
    if details_changed {
        sqlx::query!(
            "update memberships
             set contact_job_title = $2, contact_description = $3, contact_phone_numbers = $4
             where id = $1",
            contact as MembershipId,
            edit.details.job_title.as_deref(),
            edit.details.description.as_deref(),
            edit.details.phone_numbers.as_deref()
        )
        .execute(&mut *conn)
        .await
        .map_err(AppError::internal)?;
    }
    Ok(Ok(Saved {
        changed: address_changed || name_changed || details_changed,
        known_as,
    }))
}

/// `POST /settings/syndic-contacts/{membership_id}`.
pub(crate) async fn update_contact(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<MembershipId>,
    Form(form): Form<EditContactForm>,
) -> Result<Response, AppError> {
    let edit = match check(&form) {
        Ok(edit) => edit,
        Err(errors) => return render(&cs, contact, form, errors),
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    // Two CS members saving at once: the second waits, then sees the first.
    sqlx::query!(
        "select id from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let saved = match save(&mut tx, cs.community.id, contact, &edit).await? {
        Ok(saved) => saved,
        Err(refusal) => {
            drop(tx);
            return render(&cs, contact, form, vec![refusal.message()]);
        }
    };
    if !saved.changed {
        return Ok(Redirect::to("/settings").into_response());
    }
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::SyndicChanged,
        json!({ "action": "contact_updated", "membership_id": contact }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("syndic contact updated");
    Ok(Redirect::to(settings_after_saving(saved.known_as.as_ref(), &edit.name)).into_response())
}

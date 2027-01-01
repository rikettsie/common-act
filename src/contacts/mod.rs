//! The contact book (0056): the people and organisations the community
//! deals with besides its members (partners, providers, a notary…), kept by
//! the CS at `/contacts`, searchable, and named as « Intervenants » on the
//! subjects they are involved in. Only the CS sees the book and its details;
//! members see a subject's contacts by name and role. Nothing is sent to
//! them. The Syndic's contacts are memberships, managed in the settings and
//! only listed here.

use axum::Router;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::ids::{CommunityId, ContactId, ContactPersonId, UserId};
use crate::domain::phone::{phone_links, phone_numbers};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::lots::fields;

pub(crate) mod book;
pub(crate) mod card;
pub(crate) mod subject;

const MAX_NAME_CHARS: usize = 200;
const MAX_ROLE_CHARS: usize = 120;
const MAX_DESCRIPTION_CHARS: usize = 2000;
const MAX_JOB_TITLE_CHARS: usize = 100;
/// The most people on one card.
const MAX_PEOPLE: i64 = 20;

/// The contact book routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/contacts", get(book::book_page))
        .route("/contacts/new", get(card::new_form).post(card::create))
        .route(
            "/contacts/{contact_id}",
            get(card::edit_form).post(card::save),
        )
        .route(
            "/contacts/{contact_id}/archive",
            get(card::archive_form).post(card::archive),
        )
        .route("/contacts/{contact_id}/people", post(card::add_person))
        .route(
            "/contacts/{contact_id}/people/{person_id}",
            get(card::person_form).post(card::save_person),
        )
        .route(
            "/contacts/{contact_id}/people/{person_id}/remove",
            get(card::remove_person_form).post(card::remove_person),
        )
        .route("/subjects/{subject_id}/contacts", post(subject::attach))
        .route(
            "/subjects/{subject_id}/contacts/{contact_id}/detach",
            post(subject::detach),
        )
}

/// A card's fields, as typed.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct CardForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    description: String,
}

/// A card's fields, checked.
struct CheckedCard {
    name: String,
    role: String,
    description: Option<String>,
}

fn bounded(text: &str, max: usize, missing: &str, label: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        Err(missing.to_owned())
    } else if text.chars().count() > max {
        Err(format!("{label} : {max} caractères au plus."))
    } else {
        Ok(text.to_owned())
    }
}

fn optional(text: &str, max: usize, label: &str) -> Result<Option<String>, String> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    if text.is_empty() {
        Ok(None)
    } else if text.chars().count() > max {
        Err(format!("{label} : {max} caractères au plus."))
    } else {
        Ok(Some(text.to_owned()))
    }
}

fn checked_card(form: &CardForm) -> Result<CheckedCard, Vec<String>> {
    let name = bounded(
        &form.name,
        MAX_NAME_CHARS,
        "Indiquez le nom de l'organisme ou du professionnel.",
        "Nom",
    );
    let role = bounded(
        &form.role,
        MAX_ROLE_CHARS,
        "Indiquez son rôle pour l'immeuble, par exemple « Serrurier » ou « Accompagnement OAHD ».",
        "Rôle",
    );
    let description = optional(&form.description, MAX_DESCRIPTION_CHARS, "Description");
    match (name, role, description) {
        (Ok(name), Ok(role), Ok(description)) => Ok(CheckedCard {
            name,
            role,
            description,
        }),
        (name, role, description) => Err([name.err(), role.err(), description.err()]
            .into_iter()
            .flatten()
            .collect()),
    }
}

/// A person's fields, as typed.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct PersonForm {
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: String,
    #[serde(default)]
    job_title: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    phone_numbers: String,
}

/// A person's fields, checked.
struct CheckedPerson {
    first_name: String,
    last_name: String,
    job_title: Option<String>,
    email: Option<String>,
    phone_numbers: Vec<String>,
}

fn checked_person(form: &PersonForm) -> Result<CheckedPerson, Vec<String>> {
    let mut errors = Vec::new();
    let first_name = fields::person_name(&form.first_name, "Prénom")
        .map_err(|e| errors.push(e))
        .ok();
    let last_name = fields::person_name(&form.last_name, "Nom")
        .map_err(|e| errors.push(e))
        .ok();
    let job_title = optional(&form.job_title, MAX_JOB_TITLE_CHARS, "Fonction")
        .map_err(|e| errors.push(e))
        .ok()
        .flatten();
    let email = if form.email.trim().is_empty() {
        None
    } else {
        fields::email(&form.email)
            .map(|address| address.to_string())
            .map_err(|e| errors.push(e))
            .ok()
    };
    let phones = phone_numbers(&form.phone_numbers)
        .map_err(|more| errors.extend(more))
        .ok()
        .flatten()
        .unwrap_or_default();
    match (first_name, last_name) {
        (Some(first_name), Some(last_name)) if errors.is_empty() => Ok(CheckedPerson {
            first_name,
            last_name,
            job_title,
            email,
            phone_numbers: phones,
        }),
        _ => Err(errors),
    }
}

/// A card as stored.
#[derive(Debug, Clone)]
pub(crate) struct StoredCard {
    pub(crate) id: ContactId,
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) description: Option<String>,
}

/// The card `contact` of `community`, locked, if it is still in the book.
async fn lock_card(
    conn: &mut PgConnection,
    community: CommunityId,
    contact: ContactId,
) -> Result<StoredCard, AppError> {
    sqlx::query_as!(
        StoredCard,
        r#"select id as "id: ContactId", name, role, description from contacts
           where id = $1 and community_id = $2 and archived_at is null
           for update"#,
        contact as ContactId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)
}

/// A person of a card, as shown to the CS.
#[derive(Debug, Clone)]
pub(crate) struct PersonView {
    pub(crate) id: ContactPersonId,
    pub(crate) contact: ContactId,
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) job_title: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) phone_numbers: Vec<String>,
}

impl PersonView {
    pub(crate) fn name(&self) -> String {
        format!("{} {}", self.first_name, self.last_name)
    }

    /// Each phone number with its `tel:` address.
    pub(crate) fn phone_links(&self) -> Vec<(&str, String)> {
        phone_links(&self.phone_numbers)
    }
}

/// The people of the cards in `contacts`, in the order they were added.
async fn people_of(
    conn: &mut PgConnection,
    community: CommunityId,
    contacts: &[ContactId],
) -> Result<Vec<PersonView>, AppError> {
    let ids: Vec<uuid::Uuid> = contacts.iter().map(|id| id.as_uuid()).collect();
    sqlx::query_as!(
        PersonView,
        r#"select id as "id: ContactPersonId", contact_id as "contact: ContactId",
                  first_name, last_name, job_title, email::text as email, phone_numbers
           from contact_people
           where community_id = $1 and contact_id = any($2)
           order by created_at, id"#,
        community as CommunityId,
        &ids
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)
}

/// Records a change of the book: the card's name, never a person's details.
async fn record_change(
    conn: &mut PgConnection,
    community: CommunityId,
    actor: UserId,
    contact: ContactId,
    name: &str,
    change: &str,
) -> Result<(), AppError> {
    record_member_event(
        conn,
        community,
        actor,
        CommunityEvent::ContactChanged,
        json!({ "contact_id": contact, "name": name, "change": change }),
    )
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

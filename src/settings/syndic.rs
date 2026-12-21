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
    pub(crate) job_title: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) phone_numbers: Vec<String>,
}

impl SyndicContact {
    /// Each phone number with its `tel:` address.
    pub(crate) fn phone_links(&self) -> Vec<(&str, String)> {
        self.phone_numbers
            .iter()
            .map(|number| (number.as_str(), tel_href(number)))
            .collect()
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

/// A contact's details, as typed in the edit form.
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub(crate) struct DetailsForm {
    #[serde(default)]
    job_title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    phone_numbers: String,
}

const MAX_JOB_TITLE_CHARS: usize = 100;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_PHONE_NUMBERS: usize = 5;
const MAX_PHONE_CHARS: usize = 30;
/// ITU E.164 allows 15 digits; fewer than 4 is no phone number at all.
const PHONE_DIGITS: std::ops::RangeInclusive<usize> = 4..=15;

/// A contact's details for this community, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ContactDetails {
    job_title: Option<String>,
    description: Option<String>,
    phone_numbers: Option<Vec<String>>,
}

/// A phone number as people write it: digits, spaces, dots, dashes and
/// brackets, with an optional leading `+`.
fn phone_number(text: &str) -> Result<String, String> {
    let invalid = || format!("Numéro de téléphone invalide « {text} ».");
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let allowed = text
        .char_indices()
        .all(|(index, c)| c.is_ascii_digit() || " .-()".contains(c) || (c == '+' && index == 0));
    if !allowed || !PHONE_DIGITS.contains(&digits) || text.chars().count() > MAX_PHONE_CHARS {
        return Err(invalid());
    }
    Ok(text.to_owned())
}

/// One number per line; blank lines are skipped. `None` when there is none.
fn phone_numbers(text: &str) -> Result<Option<Vec<String>>, Vec<String>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() > MAX_PHONE_NUMBERS {
        return Err(vec![format!(
            "Téléphones : {MAX_PHONE_NUMBERS} numéros au plus."
        )]);
    }
    let (numbers, errors): (Vec<_>, Vec<_>) =
        lines.into_iter().map(phone_number).partition(Result::is_ok);
    if !errors.is_empty() {
        return Err(errors.into_iter().filter_map(Result::err).collect());
    }
    let numbers: Vec<String> = numbers.into_iter().filter_map(Result::ok).collect();
    Ok((!numbers.is_empty()).then_some(numbers))
}

/// The `tel:` address of a checked number: its digits and leading `+`.
fn tel_href(number: &str) -> String {
    let dialable: String = number
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .collect();
    format!("tel:{dialable}")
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
fn details(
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
    let user = find_or_create_user(&mut tx, &email, Some(&name))
        .await
        .map_err(AppError::internal)?;
    let contact = listed_contact(&mut tx, cs.community.id, user, &contact_details).await?;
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
    contact_details: &ContactDetails,
) -> Result<MembershipId, AppError> {
    sqlx::query_scalar!(
        r#"insert into memberships (community_id, user_id, role, status, invited_at, digest_enabled,
                                    contact_job_title, contact_description, contact_phone_numbers)
           values ($1, $2, 'syndic', 'listed', null, false, $3, $4, $5)
           on conflict (community_id, user_id) do update
               set status = 'listed', removed_at = null, invited_at = null, joined_at = null,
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

/// `POST /settings/syndic-contacts/{membership_id}`: changes a contact's
/// job title and description.
pub(crate) async fn update_contact(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<MembershipId>,
    Form(form): Form<DetailsForm>,
) -> Result<Response, AppError> {
    let new = match details(&form.job_title, &form.description, &form.phone_numbers) {
        Ok(details) => details,
        Err(errors) => {
            let shown = SettingsState {
                contact_errors: errors,
                ..SettingsState::default()
            };
            return render_settings(&state, cs, shown).await;
        }
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let current = sqlx::query!(
        "select contact_job_title, contact_description, contact_phone_numbers from memberships
         where id = $1 and community_id = $2 and role = 'syndic'
           and status in ('listed', 'invited', 'active')
         for update",
        contact as MembershipId,
        cs.community.id as CommunityId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    let old = ContactDetails {
        job_title: current.contact_job_title,
        description: current.contact_description,
        phone_numbers: current.contact_phone_numbers,
    };
    if old == new {
        return Ok(Redirect::to("/settings").into_response());
    }
    sqlx::query!(
        "update memberships
         set contact_job_title = $2, contact_description = $3, contact_phone_numbers = $4
         where id = $1",
        contact as MembershipId,
        new.job_title.as_deref(),
        new.description.as_deref(),
        new.phone_numbers.as_deref()
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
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
    Ok(Redirect::to("/settings").into_response())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_numbers_are_read_one_per_line() {
        assert_eq!(
            phone_numbers(" 01 23 45 67 89 \r\n\n+33 (0)6.12.34.56.78"),
            Ok(Some(vec![
                "01 23 45 67 89".to_owned(),
                "+33 (0)6.12.34.56.78".to_owned()
            ]))
        );
        assert_eq!(phone_numbers(" \n "), Ok(None));
    }

    #[test]
    fn a_plus_inside_letters_or_too_few_digits_make_a_number_invalid() {
        for text in ["06 12 + 34", "appelez-moi", "12", "0612345678901234567"] {
            assert!(phone_number(text).is_err(), "{text}");
        }
    }

    #[test]
    fn more_than_five_numbers_are_refused() {
        let six = "0102030405\n".repeat(6);
        assert!(phone_numbers(&six).is_err());
    }

    #[test]
    fn tel_links_keep_digits_and_the_leading_plus() {
        assert_eq!(tel_href("+33 (0)6.12-34"), "tel:+33061234");
    }
}

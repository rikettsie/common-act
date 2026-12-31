//! `/settings`: the community's name, address and welcome text, and the
//! Syndic's firm name and head office address. Each changed value is recorded with its old and new
//! value (none of them is personal data); an unchanged one records nothing.

use askama::Template;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::CommunityId;
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::layout::{Layout, Section};
use crate::settings::syndic::{ContactForm, SyndicContact, syndic_contacts};

const MAX_NAME_CHARS: usize = 120;
const MAX_ADDRESS_CHARS: usize = 300;
const MAX_WELCOME_CHARS: usize = 2000;
const MAX_FIRM_CHARS: usize = 120;
const MAX_FIRM_ADDRESS_CHARS: usize = 300;

/// The identity settings, as stored or as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct IdentityForm {
    name: String,
    address: String,
    welcome_text: String,
    syndic_name: String,
    /// Absent from forms sent by pages older than this field.
    #[serde(default)]
    syndic_address: String,
}

#[derive(Template)]
#[template(path = "settings/page.html")]
struct SettingsPage {
    layout: Layout,
    form: IdentityForm,
    errors: Vec<String>,
    contacts: Vec<SyndicContact>,
    contact_form: ContactForm,
    contact_errors: Vec<String>,
    notice: Option<&'static str>,
    /// Whether every member sees the lots and their owners (0055).
    lots_visible: bool,
}

/// What the settings page shows besides the stored values: a form as
/// typed and why it was refused.
#[derive(Default)]
pub(crate) struct SettingsState {
    pub(crate) identity: Option<IdentityForm>,
    pub(crate) errors: Vec<String>,
    pub(crate) contact_form: ContactForm,
    pub(crate) contact_errors: Vec<String>,
    /// A word about the last save, which went through.
    pub(crate) notice: Option<&'static str>,
}

async fn stored_identity(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<IdentityForm, AppError> {
    let row = sqlx::query!(
        "select name, address, welcome_text, syndic_name, syndic_address from communities where id = $1",
        community as CommunityId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(IdentityForm {
        name: row.name,
        address: row.address.unwrap_or_default(),
        welcome_text: row.welcome_text.unwrap_or_default(),
        syndic_name: row.syndic_name.unwrap_or_default(),
        syndic_address: row.syndic_address.unwrap_or_default(),
    })
}

/// The settings page, with `shown` forms as typed and their errors.
pub(crate) async fn render_settings(
    state: &AppState,
    cs: CsMember,
    shown: SettingsState,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let form = match shown.identity {
        Some(form) => form,
        None => stored_identity(&mut conn, cs.community.id).await?,
    };
    let contacts = syndic_contacts(&mut conn, cs.community.id).await?;
    let status = if shown.errors.is_empty() && shown.contact_errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = SettingsPage {
        layout: Layout::cs(&cs, Section::Settings),
        form,
        errors: shown.errors,
        contacts,
        contact_form: shown.contact_form,
        contact_errors: shown.contact_errors,
        notice: shown.notice,
        lots_visible: cs.community.lots_visible,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /settings` query: which notice to show after a save.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct SettingsQuery {
    notice: Option<String>,
}

/// Shown when a contact's address belonged to an account under another name.
const KNOWN_PERSON_NOTICE: &str = "Cette adresse correspond à une personne déjà inscrite sur Common Act : le nom affiché est celui de son compte.";

/// `GET /settings`.
pub(crate) async fn settings_page(
    State(state): State<AppState>,
    cs: CsMember,
    Query(query): Query<SettingsQuery>,
) -> Result<Response, AppError> {
    let notice = match query.notice.as_deref() {
        Some("known-person") => Some(KNOWN_PERSON_NOTICE),
        Some(_) | None => None,
    };
    let shown = SettingsState {
        notice,
        ..SettingsState::default()
    };
    render_settings(&state, cs, shown).await
}

/// The form, trimmed, with browsers' `\r\n` made `\n`, and every problem.
fn normalize(form: IdentityForm) -> (IdentityForm, Vec<String>) {
    let normalized = IdentityForm {
        name: form.name.trim().to_owned(),
        address: form.address.trim().to_owned(),
        welcome_text: form.welcome_text.replace("\r\n", "\n").trim().to_owned(),
        syndic_name: form.syndic_name.trim().to_owned(),
        syndic_address: form.syndic_address.trim().to_owned(),
    };
    let too_long = |value: &str, max: usize, label: &str| {
        (value.chars().count() > max).then(|| format!("{label} : {max} caractères au plus."))
    };
    let errors = [
        normalized
            .name
            .is_empty()
            .then(|| "Le nom de la copropriété est obligatoire.".to_owned()),
        too_long(&normalized.name, MAX_NAME_CHARS, "Nom de la copropriété"),
        too_long(&normalized.address, MAX_ADDRESS_CHARS, "Adresse"),
        too_long(
            &normalized.welcome_text,
            MAX_WELCOME_CHARS,
            "Texte d'accueil",
        ),
        too_long(&normalized.syndic_name, MAX_FIRM_CHARS, "Nom du cabinet"),
        too_long(
            &normalized.syndic_address,
            MAX_FIRM_ADDRESS_CHARS,
            "Adresse du siège du cabinet",
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    (normalized, errors)
}

/// An optional setting: empty means none.
fn optional(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

/// `POST /settings/identity`.
pub(crate) async fn save_identity(
    State(state): State<AppState>,
    cs: CsMember,
    Form(form): Form<IdentityForm>,
) -> Result<Response, AppError> {
    let (new, errors) = normalize(form);
    if !errors.is_empty() {
        let shown = SettingsState {
            identity: Some(new),
            errors,
            ..SettingsState::default()
        };
        return render_settings(&state, cs, shown).await;
    }
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    sqlx::query!(
        "select id from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let old = stored_identity(&mut tx, cs.community.id).await?;
    if old == new {
        return Ok(Redirect::to("/settings").into_response());
    }
    sqlx::query!(
        "update communities set name = $2, address = $3, welcome_text = $4, syndic_name = $5,
                                syndic_address = $6
         where id = $1",
        cs.community.id as CommunityId,
        new.name,
        optional(&new.address),
        optional(&new.welcome_text),
        optional(&new.syndic_name),
        optional(&new.syndic_address)
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let changes = [
        ("name", &old.name, &new.name),
        ("address", &old.address, &new.address),
        ("welcome_text", &old.welcome_text, &new.welcome_text),
        ("syndic_name", &old.syndic_name, &new.syndic_name),
        ("syndic_address", &old.syndic_address, &new.syndic_address),
    ];
    for (field, before, after) in changes
        .into_iter()
        .filter(|(_, before, after)| before != after)
    {
        record_member_event(
            &mut tx,
            cs.community.id,
            cs.user.user_id,
            CommunityEvent::SettingChanged,
            json!({ "field": field, "old": before, "new": after }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("community settings saved");
    Ok(Redirect::to("/settings").into_response())
}

/// The welcome text as paragraphs: blank lines separate them.
/// The welcome text the CS wrote for `community`, as paragraphs.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn welcome_paragraphs(
    db: &sqlx::PgPool,
    community: crate::domain::ids::CommunityId,
) -> Result<Vec<String>, sqlx::Error> {
    let welcome = sqlx::query_scalar!(
        "select welcome_text from communities where id = $1",
        community as crate::domain::ids::CommunityId
    )
    .fetch_one(db)
    .await?;
    Ok(welcome.as_deref().map(paragraphs).unwrap_or_default())
}

pub(crate) fn paragraphs(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n")
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_separate_paragraphs() {
        assert_eq!(
            paragraphs("Bienvenue.\r\n\r\nRéunion le 3.\n\n\n  Fin. "),
            ["Bienvenue.", "Réunion le 3.", "Fin."]
        );
        assert!(paragraphs("  ").is_empty());
    }

    #[test]
    fn form_is_trimmed_and_checked() {
        let (form, errors) = normalize(IdentityForm {
            name: "  ".to_owned(),
            address: "a".repeat(301),
            welcome_text: "Ligne 1\r\nLigne 2 ".to_owned(),
            syndic_name: " Cabinet ".to_owned(),
            syndic_address: String::new(),
        });
        assert_eq!(form.welcome_text, "Ligne 1\nLigne 2");
        assert_eq!(form.syndic_name, "Cabinet");
        assert_eq!(errors.len(), 2);
    }
}

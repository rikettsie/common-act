//! Co-owners' phone numbers (0041), to reach them in an emergency. Only the
//! CS sees them, and each owner their own; the owner and any CS member may
//! change them. The history records who changed whose numbers, never the
//! numbers.

use std::collections::HashMap;

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::auth::session::CurrentUser;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::domain::phone::phone_numbers;
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::household::page::{HouseholdShown, render_household_page};
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::routing::CurrentCommunity;

/// The phone numbers form: one number per line.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct PhonesForm {
    #[serde(default)]
    pub(crate) phone_numbers: String,
}

/// The numbers of every owner of `community` who has some.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn numbers_by_owner(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<HashMap<MembershipId, Vec<String>>, AppError> {
    let rows = sqlx::query!(
        r#"select id as "id: MembershipId", contact_phone_numbers as "numbers!"
           from memberships
           where community_id = $1 and role = 'owner' and contact_phone_numbers is not null"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows.into_iter().map(|row| (row.id, row.numbers)).collect())
}

/// The numbers of `owner`, if they are an owner of `community` still in it.
///
/// # Errors
///
/// Returns [`AppError::NotFound`] for anyone else, or the database error.
pub(crate) async fn numbers_of(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
) -> Result<Vec<String>, AppError> {
    sqlx::query_scalar!(
        r#"select contact_phone_numbers from memberships
           where id = $1 and community_id = $2 and role = 'owner'
             and status in ('listed', 'invited', 'active')"#,
        owner as MembershipId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .map(Option::unwrap_or_default)
    .ok_or(AppError::NotFound)
}

/// Stores `numbers` for the owner `owner`, recorded in the history when
/// they changed.
///
/// # Errors
///
/// Returns [`AppError::NotFound`] when `owner` is not an owner of
/// `community`, or the database error.
pub(crate) async fn store_numbers(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
    actor: UserId,
    numbers: Option<&[String]>,
) -> Result<(), AppError> {
    let current = numbers_of(&mut *conn, community, owner).await?;
    if current.as_slice() == numbers.unwrap_or_default() {
        return Ok(());
    }
    sqlx::query!(
        "update memberships set contact_phone_numbers = $2 where id = $1",
        owner as MembershipId,
        numbers
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    record_member_event(
        conn,
        community,
        actor,
        CommunityEvent::PhoneNumbersChanged,
        json!({ "membership_id": owner }),
    )
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// `POST /household/phones`: an owner changes their own numbers.
pub(crate) async fn save_own_numbers(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Form(form): Form<PhonesForm>,
) -> Result<Response, AppError> {
    let numbers = match phone_numbers(&form.phone_numbers) {
        Ok(numbers) => numbers,
        Err(errors) => {
            let shown = HouseholdShown {
                phones_draft: Some(form.phone_numbers),
                phone_errors: errors,
                ..HouseholdShown::default()
            };
            return render_household_page(&state, community, &user, shown).await;
        }
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    // A co-member has no numbers of their own here: only the owner does.
    store_numbers(
        &mut tx,
        community.id,
        user.membership_id,
        user.user_id,
        numbers.as_deref(),
    )
    .await
    .map_err(|error| match error {
        AppError::NotFound => AppError::Forbidden,
        other @ (AppError::Forbidden | AppError::Internal(_) | AppError::Domain(_)) => other,
    })?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/household#phones").into_response())
}

#[derive(Template)]
#[template(path = "lots/owner_phones.html")]
struct OwnerPhonesPage {
    layout: Layout,
    owner: MembershipId,
    owner_name: String,
    phone_numbers: String,
    errors: Vec<String>,
}

/// The name of `owner`, an owner of `community`; anyone else is not found,
/// so that no name leaks from another community.
async fn owner_name(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
) -> Result<String, AppError> {
    sqlx::query!(
        "select u.first_name, u.last_name from memberships m join users u on u.id = m.user_id
         where m.id = $1 and m.community_id = $2 and m.role = 'owner'",
        owner as MembershipId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .map(|row| display_name(row.first_name.as_deref(), row.last_name.as_deref()))
    .ok_or(AppError::NotFound)
}

async fn owner_phones_page(
    state: &AppState,
    cs: &CsMember,
    owner: MembershipId,
    phone_numbers: String,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let page = OwnerPhonesPage {
        layout: Layout::cs(cs, Section::Lots),
        owner,
        owner_name: owner_name(&mut conn, cs.community.id, owner).await?,
        phone_numbers,
        errors,
    };
    let status = if page.errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /owners/{membership_id}/phones`: a CS member's form for an owner's
/// numbers.
pub(crate) async fn owner_phones_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(owner): Path<MembershipId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let numbers = numbers_of(&mut conn, cs.community.id, owner).await?;
    drop(conn);
    owner_phones_page(&state, &cs, owner, numbers.join("\n"), Vec::new()).await
}

/// `POST /owners/{membership_id}/phones`: a CS member changes an owner's
/// numbers.
pub(crate) async fn save_owner_numbers(
    State(state): State<AppState>,
    cs: CsMember,
    Path(owner): Path<MembershipId>,
    Form(form): Form<PhonesForm>,
) -> Result<Response, AppError> {
    let numbers = match phone_numbers(&form.phone_numbers) {
        Ok(numbers) => numbers,
        Err(errors) => {
            return owner_phones_page(&state, &cs, owner, form.phone_numbers, errors).await;
        }
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    store_numbers(
        &mut tx,
        cs.community.id,
        owner,
        cs.user.user_id,
        numbers.as_deref(),
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/lots#owners").into_response())
}

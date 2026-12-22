//! Erasing one's account from the household page (0038): a confirmation
//! page says what goes and what stays, and only the POST erases.

use askama::Template;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

use crate::app::AppState;
use crate::auth::session::{CurrentUser, cleared_session_cookie, with_cookie};
use crate::domain::enums::MembershipRole;
use crate::error::AppError;
use crate::gdpr::{Erasure, erase_account};
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;

#[derive(Template)]
#[template(path = "account/delete.html")]
struct DeletePage {
    layout: Layout,
    /// Whether the person is an owner, whose co-member goes too.
    is_owner: bool,
    is_cs: bool,
}

#[derive(Template)]
#[template(path = "account/deleted.html")]
struct DeletedPage {
    layout: Layout,
}

fn render(status: StatusCode, page: &impl Template) -> Result<Response, AppError> {
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /account/delete`.
pub(crate) async fn delete_account_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    if user.role == MembershipRole::Syndic {
        return Err(AppError::NotFound);
    }
    let layout = Layout::for_viewer(&state, &community, Some(&user), Section::Household).await?;
    let is_cs = crate::auth::cs_member::has_cs_mandate(&state.db, community.id, user.membership_id)
        .await
        .map_err(AppError::internal)?;
    render(
        StatusCode::OK,
        &DeletePage {
            layout,
            is_owner: user.role == MembershipRole::Owner,
            is_cs,
        },
    )
}

/// `POST /account/delete`: erases the account and signs the person out.
pub(crate) async fn delete_account(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    if user.role == MembershipRole::Syndic {
        return Err(AppError::NotFound);
    }
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    erase_account(&mut tx, user.user_id, Erasure::Request)
        .await
        .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("account erased at its holder's request");
    let page = render(
        StatusCode::OK,
        &DeletedPage {
            layout: Layout::visitor(&community, Section::Other),
        },
    )?;
    Ok(with_cookie(page, cleared_session_cookie()))
}

//! `/privacy`: the community's privacy notice (`gdpr.md` §4), readable
//! without signing in, as invitations link to it.

use askama::Template;
use axum::Extension;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::ids::CommunityId;
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::routing::{CurrentCommunity, HostTarget};

/// Who answers for the community's personal data.
pub(crate) struct DataController {
    pub(crate) name: String,
    pub(crate) email: String,
}

#[derive(Template)]
#[template(path = "privacy.html")]
struct PrivacyPage {
    layout: Layout,
    community_name: String,
    controller: Option<DataController>,
    /// Whether backups run, so the notice mentions them only then.
    backups: bool,
    /// The instance's providers, as set with the publisher; empty, the
    /// notice names their roles only.
    processors: Vec<String>,
    /// Whether every member sees the lots and their owners (0055).
    lots_visible: bool,
}

/// The data controller of `community`, if the platform admin has named one.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn data_controller<'c>(
    executor: impl sqlx::PgExecutor<'c>,
    community: CommunityId,
) -> Result<Option<DataController>, sqlx::Error> {
    let row = sqlx::query!(
        r#"select data_controller_name, data_controller_email::text as data_controller_email
           from communities where id = $1"#,
        community as CommunityId
    )
    .fetch_one(executor)
    .await?;
    Ok(row
        .data_controller_name
        .zip(row.data_controller_email)
        .map(|(name, email)| DataController { name, email }))
}

/// `GET /privacy`: the community's notice on its subdomain, the platform's
/// on the bare domain.
pub(crate) async fn privacy_page(
    State(state): State<AppState>,
    Extension(target): Extension<HostTarget>,
    user: Option<CurrentUser>,
) -> Result<Response, AppError> {
    let HostTarget::Community(subdomain) = target else {
        return crate::platform::privacy_page(&state).await;
    };
    let community = CurrentCommunity::resolve(&state, &subdomain).await?;
    let controller = data_controller(&state.db, community.id)
        .await
        .map_err(AppError::internal)?;
    let layout = Layout::for_viewer(&state, &community, user.as_ref(), Section::Other).await?;
    let page = PrivacyPage {
        layout,
        lots_visible: community.lots_visible,
        community_name: community.name,
        controller,
        backups: crate::monitoring::backups_running(&state.db)
            .await
            .map_err(AppError::internal)?,
        processors: crate::admin::publisher::current_publisher(&state.db)
            .await
            .map_err(AppError::internal)?
            .map(|publisher| publisher.processors)
            .unwrap_or_default(),
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

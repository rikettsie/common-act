//! The platform's own pages, on the bare domain (0046): the home page that
//! says what Common Act is for, and the platform privacy notice. The legal
//! notice is served on every host, as every page links to it.

use askama::Template;
use axum::Extension;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};

use crate::admin::publisher::{Publisher, current_publisher};
use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::routing::{CurrentCommunity, HostTarget};

#[derive(Template)]
#[template(path = "platform/home.html")]
struct HomePage {
    layout: Layout,
    publisher: Option<Publisher>,
}

impl HomePage {
    /// Whether the publisher is a registered association (it has an RNA
    /// number): the home page then says so, instead of « en cours de
    /// création ».
    fn association_is_registered(&self) -> bool {
        self.publisher
            .as_ref()
            .is_some_and(|publisher| publisher.rna.is_some())
    }
}

#[derive(Template)]
#[template(path = "platform/legal.html")]
struct LegalPage {
    layout: Layout,
    publisher: Option<Publisher>,
}

#[derive(Template)]
#[template(path = "platform/privacy.html")]
struct PrivacyPage {
    layout: Layout,
    publisher: Option<Publisher>,
}

async fn publisher(state: &AppState) -> Result<Option<Publisher>, AppError> {
    current_publisher(&state.db)
        .await
        .map_err(AppError::internal)
}

fn render(page: &impl Template) -> Result<Response, AppError> {
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

/// The home page of the bare domain.
///
/// # Errors
///
/// Returns the database or template error.
pub(crate) async fn home_page(state: &AppState) -> Result<Response, AppError> {
    render(&HomePage {
        layout: Layout::platform(),
        publisher: publisher(state).await?,
    })
}

/// The platform privacy notice, on the bare domain.
///
/// # Errors
///
/// Returns the database or template error.
pub(crate) async fn privacy_page(state: &AppState) -> Result<Response, AppError> {
    render(&PrivacyPage {
        layout: Layout::platform(),
        publisher: publisher(state).await?,
    })
}

/// `GET /legal`: the legal notice, on the bare domain and on every
/// community.
pub(crate) async fn legal_page(
    State(state): State<AppState>,
    Extension(target): Extension<HostTarget>,
    user: Option<CurrentUser>,
) -> Result<Response, AppError> {
    let layout = match &target {
        HostTarget::Community(subdomain) => {
            let community = CurrentCommunity::resolve(&state, subdomain).await?;
            Layout::for_viewer(&state, &community, user.as_ref(), Section::Other).await?
        }
        HostTarget::BareDomain | HostTarget::Www | HostTarget::Unknown => Layout::platform(),
    };
    render(&LegalPage {
        layout,
        publisher: publisher(&state).await?,
    })
}

//! Application errors and how they are shown to users.

use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

/// An error raised while handling a request.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// An unexpected failure. Users see a generic page; details are logged.
    #[error("internal error: {0}")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl AppError {
    /// Wraps an unexpected failure.
    pub fn internal(source: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Internal(source.into())
    }
}

#[derive(Template)]
#[template(path = "internal_error.html")]
struct InternalErrorPage;

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            Self::Internal(source) => {
                tracing::error!(error = %source, "internal error");
                internal_error_page()
            }
        }
    }
}

fn internal_error_page() -> Response {
    let body = InternalErrorPage.render().unwrap_or_else(|error| {
        tracing::error!(%error, "cannot render the internal error page");
        "Une erreur est survenue.".to_owned()
    });
    (StatusCode::INTERNAL_SERVER_ERROR, Html(body)).into_response()
}

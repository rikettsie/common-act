//! Application errors and how they are shown to users.

use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

use crate::layout::Layout;

/// An error raised while handling a request.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// Nothing exists at this address. The same page is shown whatever the
    /// reason, so it never reveals whether a community exists.
    #[error("not found")]
    NotFound,
    /// The request is refused, e.g. a form sent from another site.
    #[error("forbidden")]
    Forbidden,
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
struct InternalErrorPage {
    layout: Layout,
}

#[derive(Template)]
#[template(path = "not_found.html")]
struct NotFoundPage {
    layout: Layout,
}

#[derive(Template)]
#[template(path = "forbidden.html")]
struct ForbiddenPage {
    layout: Layout,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            Self::NotFound => not_found_page(),
            Self::Forbidden => forbidden_page(),
            Self::Internal(source) => {
                tracing::error!(error = %source, "internal error");
                internal_error_page()
            }
        }
    }
}

fn internal_error_page() -> Response {
    let body = InternalErrorPage {
        layout: Layout::bare(),
    }
    .render()
    .unwrap_or_else(|error| {
        tracing::error!(%error, "cannot render the internal error page");
        "Une erreur est survenue.".to_owned()
    });
    (StatusCode::INTERNAL_SERVER_ERROR, Html(body)).into_response()
}

fn not_found_page() -> Response {
    let body = NotFoundPage {
        layout: Layout::bare(),
    }
    .render()
    .unwrap_or_else(|error| {
        tracing::error!(%error, "cannot render the not-found page");
        "Page introuvable.".to_owned()
    });
    (StatusCode::NOT_FOUND, Html(body)).into_response()
}

fn forbidden_page() -> Response {
    let body = ForbiddenPage {
        layout: Layout::bare(),
    }
    .render()
    .unwrap_or_else(|error| {
        tracing::error!(%error, "cannot render the forbidden page");
        "Action refusée.".to_owned()
    });
    (StatusCode::FORBIDDEN, Html(body)).into_response()
}

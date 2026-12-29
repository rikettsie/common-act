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
    /// An action the subject's state does not allow, or a form that cannot
    /// come from our pages: shown on a page of its own, in French.
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// What the rules of a subject refuse, each with its HTTP status and the
/// French message the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(test, derive(strum::EnumIter))]
pub enum DomainError {
    /// A poll runs on the subject, or a CS decision is pending on it.
    #[error("the subject is busy with a poll or a CS motion")]
    SubjectBusy,
    /// The CS member already decided on this motion; a decision is final.
    #[error("already decided on this motion")]
    AlreadyDecided,
    /// No certification is pending on the subject's poll any more.
    #[error("no certification pending")]
    NoPendingCertification,
    /// No abandonment is proposed on the subject.
    #[error("no abandonment pending")]
    NoPendingAbandonment,
    /// Only an adopted decision, not yet handed over, goes to the Syndic.
    #[error("not an adopted decision to hand over")]
    NotAnAdoptedDecision,
    /// The subject was never handed to the Syndic.
    #[error("not handed to the Syndic")]
    NotHandedToSyndic,
    /// The subject cannot be shown to the Syndic, or already is.
    #[error("cannot be shown to the Syndic")]
    CannotShowToSyndic,
    /// The subject cannot be shared by a read-only link (0037).
    #[error("cannot be shared by a read-only link")]
    CannotSharePermalink,
    /// The community has no Syndic contact to write to.
    #[error("no Syndic contact")]
    NoSyndicContact,
    /// Only an open public subject, without a poll under way or a CS motion
    /// pending, receives a decision taken outside the application (0053).
    #[error("cannot record a decision taken outside the application here")]
    CannotDecideOutside,
    /// Only an adopted decision taken outside the application, neither
    /// handed to the Syndic nor already carried out, gets a completion date.
    #[error("cannot record the completion of this decision")]
    CannotCompleteOutside,
    /// A form value our pages never send (a choice, a step, a decision).
    #[error("unknown form value")]
    UnknownFormValue,
}

impl DomainError {
    fn status(self) -> StatusCode {
        match self {
            Self::UnknownFormValue => StatusCode::UNPROCESSABLE_ENTITY,
            Self::SubjectBusy
            | Self::AlreadyDecided
            | Self::NoPendingCertification
            | Self::NoPendingAbandonment
            | Self::NotAnAdoptedDecision
            | Self::NotHandedToSyndic
            | Self::CannotShowToSyndic
            | Self::CannotSharePermalink
            | Self::NoSyndicContact
            | Self::CannotDecideOutside
            | Self::CannotCompleteOutside => StatusCode::CONFLICT,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::SubjectBusy => {
                "Un scrutin ou une décision du conseil syndical est en cours sur ce sujet."
            }
            Self::AlreadyDecided => {
                "Vous vous êtes déjà prononcé : une décision du conseil syndical est définitive."
            }
            Self::NoPendingCertification => "Ce résultat n'attend plus de certification.",
            Self::NoPendingAbandonment => "Aucun abandon n'est proposé sur ce sujet.",
            Self::NotAnAdoptedDecision => {
                "Seule une décision adoptée, pas encore transmise, peut être transmise au Syndic."
            }
            Self::NotHandedToSyndic => "Ce sujet n'a pas été transmis au Syndic.",
            Self::CannotShowToSyndic => {
                "Ce sujet ne peut pas être montré au Syndic, ou il le voit déjà."
            }
            Self::CannotSharePermalink => {
                "Seul un sujet public, une fois ouvert, peut être partagé par un lien."
            }
            Self::NoSyndicContact => "Aucun contact du Syndic : ajoutez-en un dans les réglages.",
            Self::CannotDecideOutside => {
                "Seul un sujet public ouvert, sans scrutin en cours, peut recevoir une décision prise hors application."
            }
            Self::CannotCompleteOutside => {
                "Seule une décision adoptée hors application, ni transmise au Syndic ni déjà réalisée, peut recevoir une date de réalisation."
            }
            Self::UnknownFormValue => "Ce formulaire contient une valeur inconnue.",
        }
    }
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

#[derive(Template)]
#[template(path = "domain_error.html")]
struct DomainErrorPage {
    layout: Layout,
    message: &'static str,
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
            Self::Domain(error) => domain_error_page(error),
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

fn domain_error_page(error: DomainError) -> Response {
    let body = DomainErrorPage {
        layout: Layout::bare(),
        message: error.message(),
    }
    .render()
    .unwrap_or_else(|render_error| {
        tracing::error!(error = %render_error, "cannot render the domain error page");
        error.message().to_owned()
    });
    (error.status(), Html(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::IntoEnumIterator;

    #[test]
    fn each_error_answers_with_its_own_status() {
        assert_eq!(
            AppError::NotFound.into_response().status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            AppError::Forbidden.into_response().status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            AppError::internal("database unreachable")
                .into_response()
                .status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn every_domain_error_has_a_client_status_and_a_french_page() {
        for error in DomainError::iter() {
            let status = error.status();
            assert!(status.is_client_error(), "{error:?} answers {status}");
            assert!(!error.message().is_empty(), "{error:?} has no message");
            let response = AppError::from(error).into_response();
            assert_eq!(response.status(), status, "{error:?}");
        }
    }
}

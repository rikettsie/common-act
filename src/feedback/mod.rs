//! Feedback to the Common Act team (0045). From the footer, a signed-in
//! person (member or Syndic) sends a problem, an idea or anything else.
//! The message goes to the operator, never to the CS: it is stored, then
//! emailed through the job queue with a Reply-To to its author. Five a day
//! at most; kept one year; unlinked from its author when their account is
//! erased (0038).

mod pages;
mod send;

pub use send::send_feedback;

use axum::Router;
use axum::routing::get;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::ids::MembershipId;

/// Messages one person may send in 24 hours.
const DAILY_LIMIT: i64 = 5;
/// Days a message is kept.
const KEEP_DAYS: i32 = 365;

/// The feedback form.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/feedback",
        get(pages::feedback_page).post(pages::send_feedback_form),
    )
}

/// What a message is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedbackKind {
    Problem,
    Idea,
    Other,
}

impl FeedbackKind {
    pub(crate) const ALL: [Self; 3] = [Self::Problem, Self::Idea, Self::Other];

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Problem => "problem",
            Self::Idea => "idea",
            Self::Other => "other",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Problem => "Un problème",
            Self::Idea => "Une idée d'amélioration",
            Self::Other => "Autre",
        }
    }
}

/// Removes the messages older than a year, and returns how many.
///
/// # Errors
///
/// Returns the database error.
pub async fn purge_old_feedback(conn: &mut PgConnection) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "delete from feedback_messages where created_at < now() - make_interval(days => $1)",
        KEEP_DAYS
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// Unlinks `membership`'s messages from them, when their account is erased.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn unlink_author(
    conn: &mut PgConnection,
    membership: MembershipId,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update feedback_messages set membership_id = null where membership_id = $1",
        membership as MembershipId
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// The path part of `from`, if it is an internal page: what the message
/// records as its origin. Queries and fragments are dropped, as they may
/// hold tokens.
pub(crate) fn internal_path(from: &str) -> Option<String> {
    let path = from.split(['?', '#']).next().unwrap_or_default();
    let internal = path.starts_with('/')
        && !path.starts_with("//")
        && path.chars().count() <= 300
        && !path.starts_with("/feedback")
        && path.chars().all(|c| c.is_ascii_graphic());
    internal.then(|| path.to_owned())
}

/// The path of a same-site `referer` (a full URL) on `host`.
pub(crate) fn referer_path(referer: &str, host: &str) -> Option<String> {
    let rest = referer
        .strip_prefix("https://")
        .or_else(|| referer.strip_prefix("http://"))?;
    let path = rest.strip_prefix(host)?;
    internal_path(path)
}

#[cfg(test)]
mod tests {
    use super::{internal_path, referer_path};

    #[test]
    fn only_internal_paths_are_kept_without_their_query() {
        assert_eq!(
            internal_path("/subjects/abc?token=x#y").as_deref(),
            Some("/subjects/abc")
        );
        assert_eq!(internal_path("https://evil.example"), None);
        assert_eq!(internal_path("//evil.example/x"), None);
        assert_eq!(internal_path("/feedback"), None);
        assert_eq!(internal_path("/sujets/été"), None);
    }

    #[test]
    fn the_referer_counts_only_on_the_same_host() {
        assert_eq!(
            referer_path(
                "https://demo.commonact.fr/subjects?x=1",
                "demo.commonact.fr"
            )
            .as_deref(),
            Some("/subjects")
        );
        assert_eq!(
            referer_path("https://evil.example/subjects", "demo.commonact.fr"),
            None
        );
    }
}

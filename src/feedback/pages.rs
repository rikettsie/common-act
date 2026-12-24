//! The feedback form: `GET` and `POST /feedback`.

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::http::header::{HOST, REFERER};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};

use super::{DAILY_LIMIT, FeedbackKind, referer_path};
use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::ids::{CommunityId, MembershipId};
use crate::error::AppError;
use crate::jobs::job::{FeedbackEmail, Job, enqueue_job};
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;

/// The longest message.
const MAX_CHARS: usize = 2000;
/// The longest page description.
const MAX_PAGE_CHARS: usize = 200;
/// The shortest message.
const MIN_CHARS: usize = 10;

#[derive(Template)]
#[template(path = "feedback/form.html")]
struct FormPage {
    layout: Layout,
    kinds: [FeedbackKind; 3],
    kind: Option<FeedbackKind>,
    body: String,
    from: String,
    error: Option<&'static str>,
}

impl FormPage {
    fn is_chosen(&self, kind: &FeedbackKind) -> bool {
        self.kind == Some(*kind)
    }
}

#[derive(Template)]
#[template(path = "feedback/sent.html")]
struct SentPage {
    layout: Layout,
}

fn render(status: StatusCode, page: &impl Template) -> Result<Response, AppError> {
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /feedback`: the form, with the page the person came from.
pub(crate) async fn feedback_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let from = header(REFERER)
        .zip(header(HOST))
        .and_then(|(referer, host)| referer_path(referer, host))
        .unwrap_or_default();
    let layout = Layout::for_viewer(&state, &community, Some(&user), Section::Other).await?;
    render(
        StatusCode::OK,
        &FormPage {
            layout,
            kinds: FeedbackKind::ALL,
            kind: None,
            body: String::new(),
            from,
            error: None,
        },
    )
}

/// What the form sends.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct FeedbackForm {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    from: String,
}

/// `POST /feedback`: stores the message and queues its email.
pub(crate) async fn send_feedback_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Form(form): Form<FeedbackForm>,
) -> Result<Response, AppError> {
    let kind = FeedbackKind::parse(&form.kind);
    let body = form.body.trim();
    let validated = match kind {
        None => Err("Choisissez de quoi il s'agit."),
        Some(_) if body.chars().count() < MIN_CHARS => {
            Err("Le message est trop court : dites-nous en un peu plus.")
        }
        Some(_) if body.chars().count() > MAX_CHARS => Err("Le message dépasse 2 000 caractères."),
        Some(_) if form.from.trim().chars().count() > MAX_PAGE_CHARS => {
            Err("La page concernée dépasse 200 caractères.")
        }
        Some(kind) => Ok(kind),
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (status, error) = match validated {
        Err(error) => (StatusCode::UNPROCESSABLE_ENTITY, error),
        Ok(_) if sent_today(&mut tx, user.membership_id).await? >= DAILY_LIMIT => (
            StatusCode::TOO_MANY_REQUESTS,
            "Vous avez déjà envoyé plusieurs messages aujourd'hui : merci, et réessayez plus tard.",
        ),
        Ok(kind) => {
            store(
                &mut tx,
                community.id,
                user.membership_id,
                kind,
                body,
                &form.from,
            )
            .await?;
            tx.commit().await.map_err(AppError::internal)?;
            tracing::info!(kind = kind.as_str(), "feedback received");
            let layout =
                Layout::for_viewer(&state, &community, Some(&user), Section::Other).await?;
            return render(StatusCode::OK, &SentPage { layout });
        }
    };
    drop(tx);
    let layout = Layout::for_viewer(&state, &community, Some(&user), Section::Other).await?;
    render(
        status,
        &FormPage {
            layout,
            kinds: FeedbackKind::ALL,
            kind,
            body: form.body,
            from: form.from,
            error: Some(error),
        },
    )
}

async fn sent_today(
    conn: &mut sqlx::PgConnection,
    membership: MembershipId,
) -> Result<i64, AppError> {
    sqlx::query_scalar!(
        r#"select count(*) as "count!" from feedback_messages
           where membership_id = $1 and created_at > now() - interval '24 hours'"#,
        membership as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

async fn store(
    conn: &mut sqlx::PgConnection,
    community: CommunityId,
    membership: MembershipId,
    kind: FeedbackKind,
    body: &str,
    from: &str,
) -> Result<(), AppError> {
    let id = sqlx::query_scalar!(
        r#"insert into feedback_messages (community_id, membership_id, kind, body, from_path)
           values ($1, $2, $3, $4, $5) returning id"#,
        community as CommunityId,
        membership as MembershipId,
        kind.as_str(),
        body,
        Some(from.trim()).filter(|page| !page.is_empty())
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    enqueue_job(
        &mut *conn,
        &Job::FeedbackEmail(FeedbackEmail { feedback_id: id }),
        None,
    )
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

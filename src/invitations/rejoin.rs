//! Coming back after declining (0042). An owner who declined their
//! invitation is never contacted again, unless they ask: from the login
//! page, they type their address and, if it is a declined owner's of this
//! community, receive one new invitation. Their request is their consent
//! to that email.
//!
//! The page answers the same whatever the address, so it never tells who
//! declined, and it shares the login form's limit per address of origin.
//! A co-member's « Ce n'est pas moi » stays final.

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::auth::rate_limit::client_ip;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::jobs::job::{InvitationEmail, Job, enqueue_job};
use crate::layout::{Layout, Section};
use crate::privacy::data_controller;
use crate::routing::CurrentCommunity;

#[derive(Template)]
#[template(path = "invitations/rejoin.html")]
struct RejoinPage<'a> {
    layout: Layout,
    community_name: &'a str,
    email: &'a str,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "invitations/rejoin_sent.html")]
struct RejoinSentPage<'a> {
    layout: Layout,
    community_name: &'a str,
}

/// The form: the address the person was invited at.
#[derive(Debug, Deserialize)]
pub(crate) struct RejoinForm {
    email: String,
}

fn page(template: &impl Template, status: StatusCode) -> Result<Response, AppError> {
    Ok((status, Html(template.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /rejoin`.
pub(crate) async fn rejoin_form(community: CurrentCommunity) -> Result<Response, AppError> {
    page(
        &RejoinPage {
            layout: Layout::visitor(&community, Section::Login),
            community_name: &community.name,
            email: "",
            error: None,
        },
        StatusCode::OK,
    )
}

/// `POST /rejoin`.
pub(crate) async fn ask_to_rejoin(
    State(state): State<AppState>,
    community: CurrentCommunity,
    headers: HeaderMap,
    Form(form): Form<RejoinForm>,
) -> Result<Response, AppError> {
    let email = form.email.trim();
    let Ok(address) = email.parse::<lettre::Address>() else {
        return page(
            &RejoinPage {
                layout: Layout::visitor(&community, Section::Login),
                community_name: &community.name,
                email,
                error: Some("Cette adresse e-mail n'est pas valide."),
            },
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    };
    if state.login_limiter.allow(client_ip(&headers)) {
        invite_again_if_declined(&state, community.id, &address).await?;
    } else {
        tracing::warn!("rejoin form: per-IP limit reached");
    }
    page(
        &RejoinSentPage {
            layout: Layout::visitor(&community, Section::Login),
            community_name: &community.name,
        },
        StatusCode::OK,
    )
}

/// Invites again the owner of `community` who declined at `address`, if
/// there is one; does nothing otherwise.
async fn invite_again_if_declined(
    state: &AppState,
    community: CommunityId,
    address: &lettre::Address,
) -> Result<(), AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let declined = sqlx::query!(
        r#"select m.id as "membership: MembershipId", m.user_id as "user: UserId"
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and u.email = $2::text::citext
             and m.role = 'owner' and m.status = 'declined'
           for update of m"#,
        community as CommunityId,
        address.to_string()
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let Some(declined) = declined else {
        return Ok(());
    };
    // Invitations name the data controller (gdpr.md): without one, nothing
    // can be sent, and the refusal stands.
    if data_controller(&mut *tx, community)
        .await
        .map_err(AppError::internal)?
        .is_none()
    {
        tracing::info!("rejoin request not served: no data controller named");
        return Ok(());
    }
    sqlx::query!(
        "update memberships
         set status = 'invited', do_not_contact = false, invited_at = now(), invited_by = null,
             invitation_reminded_at = null
         where id = $1",
        declined.membership as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let event = record_member_event(
        &mut tx,
        community,
        declined.user,
        CommunityEvent::MemberReturnRequested,
        json!({ "membership_id": declined.membership }),
    )
    .await
    .map_err(AppError::internal)?;
    let job = Job::InvitationEmail(InvitationEmail {
        community_id: community,
        membership_id: declined.membership,
        reminder: false,
    });
    // The first invitation already used `invitation:{membership}`.
    let dedup = format!("invitation:{}:return:{}", declined.membership, event.get());
    enqueue_job(&mut *tx, &job, Some(&dedup))
        .await
        .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("declined owner asked to come back: invited again");
    Ok(())
}

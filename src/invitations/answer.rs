//! An owner answers their invitation from the emailed link. Opening a link
//! changes nothing (mail scanners open links): joining or declining needs a
//! button press, which uses the token. Joining requires acknowledging the
//! privacy notice (`gdpr.md` §4) and signs the person in.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::{open_session, session_cookie, with_cookie};
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::invitations::email::INVITATION_PATH;
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::security::token::{SecretToken, TokenHash};

#[derive(Template)]
#[template(path = "invitations/join.html")]
struct JoinPage<'a> {
    layout: Layout,
    community_name: &'a str,
    first_name: &'a str,
    inviting_owner: Option<&'a str>,
    action: &'a str,
    decline_url: &'a str,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "invitations/decline.html")]
struct DeclinePage<'a> {
    layout: Layout,
    community_name: &'a str,
    action: &'a str,
    is_co_member: bool,
}

#[derive(Template)]
#[template(path = "invitations/declined.html")]
struct DeclinedPage<'a> {
    layout: Layout,
    community_name: &'a str,
}

#[derive(Template)]
#[template(path = "invitations/invalid.html")]
struct InvalidPage<'a> {
    layout: Layout,
    community_name: &'a str,
}

fn render(page: &impl Template, status: StatusCode) -> Result<Response, AppError> {
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

fn invalid(community: &CurrentCommunity) -> Result<Response, AppError> {
    render(
        &InvalidPage {
            community_name: &community.name,

            layout: Layout::visitor(community, Section::Login),
        },
        StatusCode::NOT_FOUND,
    )
}

/// The invitation behind a usable token.
struct PendingInvitation {
    membership: MembershipId,
    user: UserId,
    first_name: String,
    /// For a co-member: the owner who invited them.
    inviting_owner: Option<String>,
}

/// The invitation behind `hash` in `community`, if its link still works:
/// unused, not revoked or expired, and the owner still `invited`. With
/// `lock`, the token row is locked so two presses cannot both succeed.
async fn pending_invitation(
    conn: &mut PgConnection,
    community: CommunityId,
    hash: &TokenHash,
    lock: bool,
) -> Result<Option<PendingInvitation>, AppError> {
    let row = if lock {
        sqlx::query_as!(
            PendingInvitation,
            r#"select m.id as "membership: MembershipId", t.user_id as "user: UserId",
                      u.first_name as "first_name!",
                      case when m.role = 'co_member'
                           then owner.first_name || ' ' || owner.last_name end
                          as "inviting_owner?"
               from tokens t
               join memberships m on m.id = t.membership_id
               join users u on u.id = t.user_id
               left join memberships om on om.id = m.owner_membership_id
               left join users owner on owner.id = om.user_id
               where t.token_hash = $1 and t.purpose = 'invitation' and t.community_id = $2
                 and t.used_at is null and t.revoked_at is null and t.expires_at > now()
                 and m.status = 'invited' and u.first_name is not null
               for update of t, m"#,
            hash.as_bytes(),
            community as CommunityId
        )
        .fetch_optional(conn)
        .await
    } else {
        sqlx::query_as!(
            PendingInvitation,
            r#"select m.id as "membership: MembershipId", t.user_id as "user: UserId",
                      u.first_name as "first_name!",
                      case when m.role = 'co_member'
                           then owner.first_name || ' ' || owner.last_name end
                          as "inviting_owner?"
               from tokens t
               join memberships m on m.id = t.membership_id
               join users u on u.id = t.user_id
               left join memberships om on om.id = m.owner_membership_id
               left join users owner on owner.id = om.user_id
               where t.token_hash = $1 and t.purpose = 'invitation' and t.community_id = $2
                 and t.used_at is null and t.revoked_at is null and t.expires_at > now()
                 and m.status = 'invited' and u.first_name is not null"#,
            hash.as_bytes(),
            community as CommunityId
        )
        .fetch_optional(conn)
        .await
    };
    row.map_err(AppError::internal)
}

/// Marks the token used and revokes the owner's other invitation links.
async fn use_token(
    conn: &mut PgConnection,
    hash: &TokenHash,
    membership: MembershipId,
) -> Result<(), AppError> {
    sqlx::query!(
        "update tokens set used_at = now() where token_hash = $1",
        hash.as_bytes()
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where purpose = 'invitation' and membership_id = $1
           and used_at is null and revoked_at is null",
        membership as MembershipId
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// `GET /invitation/{token}`: the page to join. Uses nothing.
pub(crate) async fn join_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let Some(secret) = SecretToken::parse(&token) else {
        return invalid(&community);
    };
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let Some(invitation) =
        pending_invitation(&mut conn, community.id, &secret.hash(), false).await?
    else {
        return invalid(&community);
    };
    join_form(&community, &token, &invitation, None)
}

fn join_form(
    community: &CurrentCommunity,
    token: &str,
    invitation: &PendingInvitation,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let action = format!("{INVITATION_PATH}{token}");
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    render(
        &JoinPage {
            community_name: &community.name,

            layout: Layout::visitor(community, Section::Login),
            first_name: &invitation.first_name,
            inviting_owner: invitation.inviting_owner.as_deref(),
            decline_url: &format!("{action}/decline"),
            action: &action,
            error,
        },
        status,
    )
}

/// The join form.
#[derive(Debug, Deserialize)]
pub(crate) struct JoinForm {
    /// The « J'ai lu la note d'information » checkbox, absent when unticked.
    privacy_read: Option<String>,
}

/// `POST /invitation/{token}`: joins the community and signs in.
pub(crate) async fn join(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
    Form(form): Form<JoinForm>,
) -> Result<Response, AppError> {
    let Some(secret) = SecretToken::parse(&token) else {
        return invalid(&community);
    };
    let hash = secret.hash();
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let Some(invitation) = pending_invitation(&mut tx, community.id, &hash, true).await? else {
        return invalid(&community);
    };
    if form.privacy_read.is_none() {
        let error = "Cochez la case pour indiquer que vous avez lu la note d'information.";
        return join_form(&community, &token, &invitation, Some(error));
    }
    use_token(&mut tx, &hash, invitation.membership).await?;
    sqlx::query!(
        "update memberships set status = 'active', joined_at = now() where id = $1",
        invitation.membership as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_member_event(
        &mut tx,
        community.id,
        invitation.user,
        CommunityEvent::MemberJoined,
        json!({ "membership_id": invitation.membership }),
    )
    .await
    .map_err(AppError::internal)?;
    let session = open_session(&mut tx, invitation.user, community.id).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("owner joined");
    Ok(with_cookie(
        Redirect::to("/").into_response(),
        session_cookie(&session),
    ))
}

/// `GET /invitation/{token}/decline`: the page to decline. Uses nothing.
pub(crate) async fn decline_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let Some(secret) = SecretToken::parse(&token) else {
        return invalid(&community);
    };
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let Some(invitation) =
        pending_invitation(&mut conn, community.id, &secret.hash(), false).await?
    else {
        return invalid(&community);
    };
    render(
        &DeclinePage {
            community_name: &community.name,

            layout: Layout::visitor(&community, Section::Login),
            action: &format!("{INVITATION_PATH}{token}/decline"),
            is_co_member: invitation.inviting_owner.is_some(),
        },
        StatusCode::OK,
    )
}

/// `POST /invitation/{token}/decline`: declines for good; the person is
/// never contacted again.
pub(crate) async fn decline(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let Some(secret) = SecretToken::parse(&token) else {
        return invalid(&community);
    };
    let hash = secret.hash();
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let Some(invitation) = pending_invitation(&mut tx, community.id, &hash, true).await? else {
        return invalid(&community);
    };
    use_token(&mut tx, &hash, invitation.membership).await?;
    sqlx::query!(
        "update memberships set status = 'declined', do_not_contact = true where id = $1",
        invitation.membership as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_member_event(
        &mut tx,
        community.id,
        invitation.user,
        CommunityEvent::MemberDeclined,
        json!({ "membership_id": invitation.membership }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("owner declined the invitation");
    render(
        &DeclinedPage {
            community_name: &community.name,

            layout: Layout::visitor(&community, Section::Login),
        },
        StatusCode::OK,
    )
}

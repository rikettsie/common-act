//! The CS sends invitations: one owner, or every owner not invited yet.
//! Only `listed` owners who own a lot today can be invited, and only once
//! the community has a data controller.

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::jobs::job::{InvitationEmail, Job, enqueue_job};
use crate::lots::list::render_lots_page;
use crate::privacy::data_controller;

const NO_CONTROLLER: &str = "Aucune invitation n'a été envoyée : le responsable du traitement des données n'est pas encore désigné.";

/// `POST /owners/{membership_id}/invite`.
pub(crate) async fn invite_owner(
    State(state): State<AppState>,
    cs: CsMember,
    Path(membership): Path<MembershipId>,
) -> Result<Response, AppError> {
    invite(state, cs, Some(membership)).await
}

/// `POST /owners/invite`: every owner not invited yet.
pub(crate) async fn invite_all(
    State(state): State<AppState>,
    cs: CsMember,
) -> Result<Response, AppError> {
    invite(state, cs, None).await
}

async fn invite(
    state: AppState,
    cs: CsMember,
    only: Option<MembershipId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    if data_controller(&mut *tx, cs.community.id)
        .await
        .map_err(AppError::internal)?
        .is_none()
    {
        drop(tx);
        return render_lots_page(&state, cs, Some(NO_CONTROLLER.to_owned())).await;
    }
    let invited = mark_invited(&mut tx, cs.community.id, cs.user.user_id, only).await?;
    if only.is_some() && invited.is_empty() {
        return Err(AppError::NotFound);
    }
    for membership in &invited {
        let event = record_member_event(
            &mut tx,
            cs.community.id,
            cs.user.user_id,
            CommunityEvent::MemberInvited,
            json!({ "membership_id": membership }),
        )
        .await
        .map_err(AppError::internal)?;
        let job = Job::InvitationEmail(InvitationEmail {
            community_id: cs.community.id,
            membership_id: *membership,
            reminder: false,
        });
        // One key per invitation: an owner invited again (after a new
        // address, 0052) must not meet the first invitation's job.
        let dedup = format!("invitation:{membership}:{}", event.get());
        if enqueue_job(&mut *tx, &job, Some(&dedup))
            .await
            .map_err(AppError::internal)?
            .is_none()
        {
            return Err(AppError::internal("invitation already queued"));
        }
    }
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!(count = invited.len(), "owners invited");
    Ok(Redirect::to("/lots").into_response())
}

/// Moves `listed` owners who own a lot today to `invited` (all of them,
/// or only `only`) and returns them.
async fn mark_invited(
    conn: &mut PgConnection,
    community: CommunityId,
    actor: UserId,
    only: Option<MembershipId>,
) -> Result<Vec<MembershipId>, AppError> {
    sqlx::query_scalar!(
        r#"update memberships m
           set status = 'invited', invited_at = now(), invited_by = $2
           where m.community_id = $1 and m.role = 'owner' and m.status = 'listed'
             and ($3::uuid is null or m.id = $3)
             and exists (
                 select 1 from lot_ownerships o
                 where o.owner_membership_id = m.id and o.valid_during @> now()
             )
           returning m.id as "id: MembershipId""#,
        community as CommunityId,
        actor as UserId,
        only as Option<MembershipId>
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)
}

//! Removing an owner who no longer owns any lot (after a sale). Their
//! access ends at once; their contributions stay. The account itself is
//! deleted later, under the retention rules (0038).

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::lots::list::render_lots_page;

/// `POST /owners/{membership_id}/remove`.
pub(crate) async fn remove_owner(
    State(state): State<AppState>,
    cs: CsMember,
    Path(membership): Path<MembershipId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let owner = sqlx::query!(
        r#"select m.user_id as "user_id: UserId",
                  exists (select 1 from lot_ownerships o
                          where o.owner_membership_id = m.id and upper(o.valid_during) is null)
                      as "owns_a_lot!",
                  exists (select 1 from cs_mandates c
                          where c.membership_id = m.id and c.ended_on is null) as "has_cs_mandate!"
           from memberships m
           where m.id = $1 and m.community_id = $2 and m.role = 'owner'
             and m.status in ('listed', 'invited', 'active')
           for update of m"#,
        membership as MembershipId,
        cs.community.id as CommunityId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    let refusal = if owner.owns_a_lot {
        Some("Ce propriétaire possède encore un lot : enregistrez d'abord la vente.")
    } else if owner.has_cs_mandate {
        Some("Ce propriétaire est membre du conseil syndical : mettez d'abord fin à son mandat.")
    } else {
        None
    };
    if let Some(refusal) = refusal {
        drop(tx);
        return render_lots_page(&state, cs, Some(refusal.to_owned())).await;
    }

    sqlx::query!(
        "update memberships set status = 'removed', removed_at = now() where id = $1",
        membership as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update sessions set revoked_at = now()
         where user_id = $1 and community_id = $2 and revoked_at is null",
        owner.user_id as UserId,
        cs.community.id as CommunityId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where user_id = $1 and community_id = $2 and used_at is null and revoked_at is null",
        owner.user_id as UserId,
        cs.community.id as CommunityId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::MemberRemoved,
        json!({ "membership_id": membership }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("owner removed");
    Ok(Redirect::to("/lots").into_response())
}

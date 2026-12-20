//! Pages reserved to the conseil syndical: the signed-in member must hold a
//! current CS mandate in this community.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

use crate::app::AppState;
use crate::auth::session::{AuthRejection, CurrentUser, find_user};
use crate::domain::ids::{CommunityId, MembershipId};
use crate::error::AppError;
use crate::routing::CurrentCommunity;

/// A signed-in member of the current community with a current CS mandate.
#[derive(Debug, Clone)]
pub struct CsMember {
    /// The member.
    pub user: CurrentUser,
    /// The community they act in.
    pub community: CurrentCommunity,
}

impl FromRequestParts<AppState> for CsMember {
    type Rejection = AuthRejection;

    /// Redirects to the login page when nobody is signed in; refuses (403)
    /// a member without a current mandate.
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, AuthRejection> {
        let community = CurrentCommunity::from_request_parts(parts, state)
            .await
            .map_err(AuthRejection::Error)?;
        let user = find_user(state, &parts.headers, &community)
            .await
            .map_err(AuthRejection::Error)?
            .ok_or(AuthRejection::LoginRequired)?;
        let has_mandate = sqlx::query_scalar!(
            r#"select exists (
                   select 1 from cs_mandates
                   where community_id = $1 and membership_id = $2 and ended_on is null
               ) as "exists!""#,
            community.id as CommunityId,
            user.membership_id as MembershipId
        )
        .fetch_one(&state.db)
        .await
        .map_err(|error| AuthRejection::Error(AppError::internal(error)))?;
        if has_mandate {
            Ok(Self { user, community })
        } else {
            Err(AuthRejection::Error(AppError::Forbidden))
        }
    }
}

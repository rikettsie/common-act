//! The CS opens the list of lots to every member (0055): their
//! descriptions, tantièmes and owners' names, never their contact details.

use axum::Form;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::CommunityId;
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};

/// The checkbox, present when ticked.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct VisibilityForm {
    #[serde(default)]
    visible: Option<String>,
}

fn label(visible: bool) -> &'static str {
    if visible { "activée" } else { "désactivée" }
}

/// `POST /settings/lots-visibility`.
pub(crate) async fn save_lots_visibility(
    State(state): State<AppState>,
    cs: CsMember,
    Form(form): Form<VisibilityForm>,
) -> Result<Response, AppError> {
    let visible = form.visible.as_deref() == Some("on");
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let before = sqlx::query_scalar!(
        "select lots_visible_to_members from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if before != visible {
        sqlx::query!(
            "update communities set lots_visible_to_members = $2 where id = $1",
            cs.community.id as CommunityId,
            visible
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?;
        record_member_event(
            &mut tx,
            cs.community.id,
            cs.user.user_id,
            CommunityEvent::SettingChanged,
            json!({ "field": "lots_visible", "old": label(before), "new": label(visible) }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/settings#lots").into_response())
}

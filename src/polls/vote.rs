//! Voting in the application (0026). A vote belongs to the household: the
//! owner and their co-member share it, and the last one cast replaces the
//! previous one (`poll_votes`, one row per household). It may change until
//! the deadline, and is not written in the subject's history.

use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::VoteChoice;
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::error::AppError;
use crate::household::page::Household;
use crate::routing::CurrentCommunity;
use crate::subjects::view::{Viewer, visible_subject};

/// The vote form: which button was pressed.
#[derive(Debug, Deserialize)]
pub(crate) struct VoteForm {
    choice: String,
}

fn choice(text: &str) -> Option<VoteChoice> {
    match text {
        "yes" => Some(VoteChoice::Yes),
        "no" => Some(VoteChoice::No),
        "abstain" => Some(VoteChoice::Abstain),
        _ => None,
    }
}

/// `POST /subjects/{subject_id}/poll/vote`.
pub(crate) async fn cast_vote(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(form): Form<VoteForm>,
) -> Result<Response, AppError> {
    // Only a tampered form sends another value: no page to show it on.
    let Some(choice) = choice(&form.choice) else {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, "Choix de vote inconnu.").into_response());
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut tx, community.id, viewer, subject).await?;
    let household = Household::of(&mut tx, &user)
        .await?
        .ok_or(AppError::Forbidden)?
        .owner;
    let poll = sqlx::query_scalar!(
        r#"select p.id as "id: PollId" from polls p
           where p.subject_id = $1 and p.community_id = $2
             and p.status = 'open' and p.deadline > now()
             and exists (select 1 from poll_electors e
                         where e.poll_id = p.id and e.owner_membership_id = $3)
           for share of p"#,
        subject as SubjectId,
        community.id as CommunityId,
        household as MembershipId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::Forbidden)?;
    sqlx::query!(
        "insert into poll_votes
             (poll_id, owner_membership_id, community_id, choice, channel, cast_by_membership_id)
         values ($1, $2, $3, $4, 'app', $5)
         on conflict (poll_id, owner_membership_id) do update
             set choice = excluded.choice, channel = excluded.channel,
                 cast_by_membership_id = excluded.cast_by_membership_id, cast_at = now()",
        poll as PollId,
        household as MembershipId,
        community.id as CommunityId,
        choice as VoteChoice,
        user.membership_id as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("vote cast in the application");
    Ok(Redirect::to(&format!("/subjects/{subject}#poll")).into_response())
}

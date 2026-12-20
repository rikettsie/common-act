//! Ending a CS mandate during the year (resignation, departure). The last
//! mandate cannot end: the CS is never left empty. A member may end their
//! own mandate; they lose access to the CS pages at once.

use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use time::Date;
use time::macros::format_description;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::{CommunityId, MembershipId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};

use super::page::render_cs_page;

/// The form: when the mandate ends.
#[derive(Debug, Deserialize)]
pub(crate) struct EndForm {
    ended_on: String,
}

/// `POST /cs/mandates/{membership_id}/end`.
pub(crate) async fn end_mandate(
    State(state): State<AppState>,
    cs: CsMember,
    Path(membership): Path<MembershipId>,
    Form(form): Form<EndForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    sqlx::query!(
        "select id from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let mandate = sqlx::query!(
        r#"select ag_date, to_char(ag_date, 'DD/MM/YYYY') as "ag_label!",
                  (select count(*) from cs_mandates
                   where community_id = $1 and ended_on is null) as "current_count!"
           from cs_mandates
           where community_id = $1 and membership_id = $2 and ended_on is null"#,
        cs.community.id as CommunityId,
        membership as MembershipId
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;

    let Ok(ended_on) = Date::parse(
        form.ended_on.trim(),
        format_description!("[year]-[month]-[day]"),
    ) else {
        drop(tx);
        return render_cs_page(&state, cs, None, vec!["Date de fin invalide.".to_owned()]).await;
    };
    let refusal = if mandate.current_count <= 1 {
        Some(
            "C'est le dernier membre du conseil syndical : enregistrez d'abord le résultat d'une AG."
                .to_owned(),
        )
    } else if ended_on < mandate.ag_date {
        Some(format!(
            "Ce mandat a commencé à l'AG du {} : la fin ne peut pas être antérieure.",
            mandate.ag_label
        ))
    } else if is_future(&mut tx, ended_on).await? {
        Some("La date de fin ne peut pas être dans le futur.".to_owned())
    } else {
        None
    };
    if let Some(refusal) = refusal {
        drop(tx);
        return render_cs_page(&state, cs, None, vec![refusal]).await;
    }

    sqlx::query!(
        "update cs_mandates set ended_on = $3
         where community_id = $1 and membership_id = $2 and ended_on is null",
        cs.community.id as CommunityId,
        membership as MembershipId,
        ended_on
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::CsMandateEnded,
        json!({ "membership_id": membership, "ended_on": ended_on.to_string() }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("cs mandate ended");
    Ok(Redirect::to("/cs").into_response())
}

async fn is_future(conn: &mut sqlx::PgConnection, date: Date) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select $1::date > (now() at time zone 'Europe/Paris')::date as "future!""#,
        date
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

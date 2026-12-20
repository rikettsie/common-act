//! `/lots`: the CS's view of the building: each lot, its general tantièmes
//! and current owner, the owners' weights and the total.

use askama::Template;
use axum::extract::State;
use axum::response::Html;
use sqlx::PgExecutor;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, LotId, MembershipId};
use crate::domain::tantiemes::{Tantiemes, TantiemesTotal};
use crate::error::AppError;

/// A lot as the CS sees it.
#[derive(Debug, Clone)]
pub(crate) struct LotView {
    pub(crate) id: LotId,
    pub(crate) number: String,
    pub(crate) description: Option<String>,
    pub(crate) tantiemes: Option<Tantiemes>,
    pub(crate) owner: Option<OwnerView>,
}

/// A lot's current owner.
#[derive(Debug, Clone)]
pub(crate) struct OwnerView {
    pub(crate) membership_id: MembershipId,
    pub(crate) name: String,
    pub(crate) status: MembershipStatus,
}

/// One owner's line in the summary.
struct OwnerSummary {
    name: String,
    status: &'static str,
    lots: Vec<String>,
    weight: TantiemesTotal,
}

/// The lots of `community` with their current owners, in a natural order
/// (2 before 10, then numbers with letters).
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn current_lots<'c>(
    executor: impl PgExecutor<'c>,
    community: CommunityId,
) -> Result<Vec<LotView>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select l.id as "id: LotId", l.number, l.description,
                  lt.amount as "tantiemes?: Tantiemes",
                  m.id as "owner_id?: MembershipId",
                  m.status as "owner_status?: MembershipStatus",
                  u.first_name as "first_name?", u.last_name as "last_name?"
           from lots l
           left join tantieme_keys k on k.community_id = l.community_id and k.code = 'general'
           left join lot_tantiemes lt on lt.lot_id = l.id and lt.key_id = k.id
           left join lot_ownerships o on o.lot_id = l.id and o.valid_during @> now()
           left join memberships m on m.id = o.owner_membership_id
           left join users u on u.id = m.user_id
           where l.community_id = $1
           order by substring(l.number from '^[0-9]+')::bigint nulls last, l.number"#,
        community as CommunityId
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| LotView {
            id: row.id,
            number: row.number,
            description: row.description,
            tantiemes: row.tantiemes,
            owner: row
                .owner_id
                .zip(row.owner_status)
                .map(|(membership_id, status)| OwnerView {
                    membership_id,
                    name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
                    status,
                }),
        })
        .collect())
}

/// A person's name as shown to the CS; an anonymized account has none.
pub(crate) fn display_name(first_name: Option<&str>, last_name: Option<&str>) -> String {
    match (first_name, last_name) {
        (Some(first), Some(last)) => format!("{first} {last}"),
        _ => "Ancien copropriétaire".to_owned(),
    }
}

fn status_label(status: MembershipStatus) -> &'static str {
    match status {
        MembershipStatus::Listed => "pas encore invité",
        MembershipStatus::Invited => "invité",
        MembershipStatus::Active => "inscrit",
        MembershipStatus::Declined => "a refusé",
        MembershipStatus::Removed => "retiré",
    }
}

/// The sum of the lots' tantièmes, checked against overflow.
pub(crate) fn total_tantiemes(lots: &[LotView]) -> Result<TantiemesTotal, AppError> {
    TantiemesTotal::sum(lots.iter().filter_map(|lot| lot.tantiemes)).map_err(AppError::internal)
}

fn owner_summaries(lots: &[LotView]) -> Result<Vec<OwnerSummary>, AppError> {
    let mut summaries: Vec<(MembershipId, OwnerSummary)> = Vec::new();
    for lot in lots {
        let Some(owner) = &lot.owner else { continue };
        let index = match summaries
            .iter()
            .position(|(id, _)| *id == owner.membership_id)
        {
            Some(index) => index,
            None => {
                summaries.push((
                    owner.membership_id,
                    OwnerSummary {
                        name: owner.name.clone(),
                        status: status_label(owner.status),
                        lots: Vec::new(),
                        weight: TantiemesTotal::ZERO,
                    },
                ));
                summaries.len() - 1
            }
        };
        let summary = &mut summaries[index].1;
        summary.lots.push(lot.number.clone());
        if let Some(tantiemes) = lot.tantiemes {
            summary.weight = summary
                .weight
                .checked_add(tantiemes)
                .map_err(AppError::internal)?;
        }
    }
    Ok(summaries.into_iter().map(|(_, summary)| summary).collect())
}

#[derive(Template)]
#[template(path = "lots/list.html")]
struct LotsPage {
    community_name: String,
    lots: Vec<LotView>,
    owners: Vec<OwnerSummary>,
    total: TantiemesTotal,
}

/// `GET /lots`.
pub(crate) async fn lots_page(
    State(state): State<AppState>,
    cs: CsMember,
) -> Result<Html<String>, AppError> {
    let lots = current_lots(&state.db, cs.community.id)
        .await
        .map_err(AppError::internal)?;
    let page = LotsPage {
        community_name: cs.community.name,
        owners: owner_summaries(&lots)?,
        total: total_tantiemes(&lots)?,
        lots,
    };
    Ok(Html(page.render().map_err(AppError::internal)?))
}

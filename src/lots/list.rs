//! `/lots`: the CS's view of the building: each lot, its general tantièmes
//! and current owner, the owners' weights and the total. Once the CS turns
//! it on (0055), members see a read-only view: lots, descriptions,
//! tantièmes and owners' names, never contact details or statuses.

use askama::Template;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use sqlx::PgExecutor;

use crate::app::AppState;
use crate::auth::cs_member::{CsMember, has_cs_mandate};
use crate::auth::session::CurrentUser;
use crate::domain::enums::{MembershipRole, MembershipStatus};
use crate::domain::ids::{CommunityId, LotId, MembershipId};
use crate::domain::phone::phone_links;
use crate::domain::tantiemes::{Tantiemes, TantiemesTotal};
use crate::error::AppError;
use crate::household::phones::numbers_by_owner;
use crate::layout::{Layout, Section};
use crate::privacy::data_controller;
use crate::routing::CurrentCommunity;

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
    /// Their address; an anonymized account has none.
    pub(crate) email: Option<String>,
    pub(crate) status: MembershipStatus,
    /// When they were invited, as a date in Paris.
    pub(crate) invited_on: Option<String>,
    /// When they were reminded, as a date in Paris.
    pub(crate) reminded_on: Option<String>,
    /// Invited more than 90 days ago without answering: never contacted again.
    pub(crate) unanswered: bool,
    /// Whether their household has an active co-member.
    pub(crate) has_co_member: bool,
    /// When they declined their invitation, as a date in Paris.
    pub(crate) declined_on: Option<String>,
}

/// One owner's line in the summary.
struct OwnerSummary {
    membership_id: MembershipId,
    name: String,
    email: Option<String>,
    status: String,
    can_invite: bool,
    /// They declined: shown as a badge, and counted above the list.
    declined: bool,
    lots: Vec<String>,
    weight: TantiemesTotal,
    /// Their phone numbers, which only the CS sees (0041).
    phone_numbers: Vec<String>,
}

impl OwnerSummary {
    fn phone_links(&self) -> Vec<(&str, String)> {
        phone_links(&self.phone_numbers)
    }
}

/// An owner who owns no lot today.
pub(crate) struct OwnerWithoutLot {
    pub(crate) membership_id: MembershipId,
    pub(crate) name: String,
    /// A current CS mandate must end (0016) before they can be removed.
    pub(crate) has_cs_mandate: bool,
    /// Whether they ever owned one. Those who did are former owners, typically
    /// after a sale; those who never did wait for their lots, like the first
    /// CS member of a community that just opened.
    pub(crate) ever_owned_a_lot: bool,
}

/// Owners of `community` still listed, invited or active who own no lot
/// today.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn owners_without_lot<'c>(
    executor: impl PgExecutor<'c>,
    community: CommunityId,
) -> Result<Vec<OwnerWithoutLot>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select m.id as "id: MembershipId", u.first_name, u.last_name,
                  exists (select 1 from cs_mandates c
                          where c.membership_id = m.id and c.ended_on is null) as "has_cs_mandate!",
                  exists (select 1 from lot_ownerships o
                          where o.owner_membership_id = m.id) as "ever_owned_a_lot!"
           from memberships m
           join users u on u.id = m.user_id
           where m.community_id = $1 and m.role = 'owner'
             and m.status in ('listed', 'invited', 'active')
             and not exists (select 1 from lot_ownerships o
                             where o.owner_membership_id = m.id and upper(o.valid_during) is null)
           order by u.last_name, u.first_name"#,
        community as CommunityId
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| OwnerWithoutLot {
            membership_id: row.id,
            name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            has_cs_mandate: row.has_cs_mandate,
            ever_owned_a_lot: row.ever_owned_a_lot,
        })
        .collect())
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
                  u.first_name as "first_name?", u.last_name as "last_name?",
                  u.email::text as "email?",
                  to_char(m.invited_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as invited_on,
                  to_char(m.invitation_reminded_at at time zone 'Europe/Paris', 'DD/MM/YYYY')
                      as reminded_on,
                  coalesce(m.invited_at < now() - interval '90 days', false) as "unanswered!",
                  (select to_char(max(e.created_at) at time zone 'Europe/Paris', 'DD/MM/YYYY')
                   from community_events e
                   where e.kind = 'member_declined' and e.community_id = l.community_id
                     and e.data->>'membership_id' = m.id::text) as declined_on,
                  exists (select 1 from memberships cm
                          where cm.owner_membership_id = m.id and cm.status = 'active')
                      as "has_co_member!"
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
                    email: row.email.clone(),
                    status,
                    invited_on: row.invited_on,
                    reminded_on: row.reminded_on,
                    unanswered: row.unanswered,
                    has_co_member: row.has_co_member,
                    declined_on: row.declined_on.clone(),
                }),
        })
        .collect())
}

/// A person's name as shown to the CS; an anonymized account has none.
/// « de Bob Durand », « d'Alice Martin »: `name` after « de », elided
/// before a vowel or a mute h.
pub(crate) fn of_name(name: &str) -> String {
    let elided = name
        .chars()
        .next()
        .is_some_and(|first| "AEIOUYÀÂÉÈÊÎÏÔÛÜaeiouyàâéèêîïôûüHh".contains(first));
    if elided {
        format!("d'{name}")
    } else {
        format!("de {name}")
    }
}

pub(crate) fn display_name(first_name: Option<&str>, last_name: Option<&str>) -> String {
    match (first_name, last_name) {
        (Some(first), Some(last)) => format!("{first} {last}"),
        _ => "Ancien copropriétaire".to_owned(),
    }
}

fn status_label(owner: &OwnerView) -> String {
    match owner.status {
        MembershipStatus::Listed => "invitation pas encore envoyée".to_owned(),
        MembershipStatus::Invited => {
            let mut label = match &owner.invited_on {
                Some(date) => format!("invitation envoyée le {date}"),
                None => "invitation envoyée".to_owned(),
            };
            if let Some(date) = &owner.reminded_on {
                label.push_str(&format!(", relance le {date}"));
            }
            if owner.unanswered {
                label.push_str(" : sans réponse");
            }
            label
        }
        MembershipStatus::Active if owner.has_co_member => {
            "membre de l'espace, avec un co-membre".to_owned()
        }
        MembershipStatus::Active => "membre de l'espace".to_owned(),
        MembershipStatus::Declined => match &owner.declined_on {
            Some(date) => format!("A refusé le {date}"),
            None => "A refusé".to_owned(),
        },
        MembershipStatus::Removed => "retrait enregistré".to_owned(),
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
                        membership_id: owner.membership_id,
                        name: owner.name.clone(),
                        email: owner.email.clone(),
                        status: status_label(owner),
                        can_invite: owner.status == MembershipStatus::Listed,
                        declined: owner.status == MembershipStatus::Declined,
                        lots: Vec::new(),
                        weight: TantiemesTotal::ZERO,
                        phone_numbers: Vec::new(),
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
    layout: Layout,
    lots: Vec<LotView>,
    owners: Vec<OwnerSummary>,
    total: TantiemesTotal,
    /// Owners left without a lot, typically after a sale: the CS may remove them.
    former_owners: Vec<OwnerWithoutLot>,
    /// Owners who never had a lot yet: the CS assigns them their lots.
    awaiting_lots: Vec<OwnerWithoutLot>,
    /// Invitations need a data controller (gdpr.md).
    controller_named: bool,
    /// The outcome of the last action, when it could not be done.
    notice: Option<String>,
}

impl LotsPage {
    fn has_owners_to_invite(&self) -> bool {
        self.owners.iter().any(|owner| owner.can_invite)
    }

    /// « 2 propriétaires ont refusé l'invitation », or nothing.
    fn declined_summary(&self) -> Option<String> {
        match self.owners.iter().filter(|owner| owner.declined).count() {
            0 => None,
            1 => Some("1 propriétaire a refusé l'invitation".to_owned()),
            count => Some(format!("{count} propriétaires ont refusé l'invitation")),
        }
    }
}

/// `GET /lots`: the management page for the CS; the read-only view for
/// owners and co-members once the CS opened it; nothing for the Syndic.
pub(crate) async fn lots_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    let is_cs = has_cs_mandate(&state.db, community.id, user.membership_id)
        .await
        .map_err(AppError::internal)?;
    if is_cs {
        return render_lots_page(&state, CsMember { user, community }, None).await;
    }
    if user.role == MembershipRole::Syndic || !community.lots_visible {
        return Err(AppError::Forbidden);
    }
    render_members_page(&state, &community, &user).await
}

/// A lot as members see it.
struct MemberLot {
    number: String,
    description: Option<String>,
    tantiemes: Option<Tantiemes>,
    owner: Option<String>,
}

/// An owner as members see them: name, lots, weight and share.
struct MemberOwner {
    name: String,
    lots: Vec<String>,
    weight: TantiemesTotal,
    /// « 66,7 % » of the total.
    share: String,
}

#[derive(Template)]
#[template(path = "lots/members.html")]
struct MembersLotsPage {
    layout: Layout,
    lots: Vec<MemberLot>,
    owners: Vec<MemberOwner>,
    total: TantiemesTotal,
}

/// « 66,7 % »: `part` of `total`, to a tenth of a percent.
fn share(part: i64, total: i64) -> String {
    if total <= 0 {
        return "—".to_owned();
    }
    let tenths = part
        .saturating_mul(2000)
        .saturating_add(total)
        .checked_div(total.saturating_mul(2))
        .unwrap_or(0);
    format!("{},{} %", tenths / 10, tenths % 10)
}

async fn render_members_page(
    state: &AppState,
    community: &CurrentCommunity,
    user: &CurrentUser,
) -> Result<Response, AppError> {
    let lots = current_lots(&state.db, community.id)
        .await
        .map_err(AppError::internal)?;
    let total = total_tantiemes(&lots)?;
    let mut owners: Vec<MemberOwner> = owner_summaries(&lots)?
        .into_iter()
        .map(|owner| MemberOwner {
            share: share(owner.weight.get(), total.get()),
            name: owner.name,
            lots: owner.lots,
            weight: owner.weight,
        })
        .collect();
    owners.sort_by_key(|owner| owner.name.to_lowercase());
    let page = MembersLotsPage {
        layout: Layout::member(community, user, false, Section::Lots),
        lots: lots
            .into_iter()
            .map(|lot| MemberLot {
                number: lot.number,
                description: lot.description,
                tantiemes: lot.tantiemes,
                owner: lot.owner.map(|owner| owner.name),
            })
            .collect(),
        owners,
        total,
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

/// The lots page, with `notice` explaining why an action was refused.
pub(crate) async fn render_lots_page(
    state: &AppState,
    cs: CsMember,
    notice: Option<String>,
) -> Result<Response, AppError> {
    let lots = current_lots(&state.db, cs.community.id)
        .await
        .map_err(AppError::internal)?;
    let controller_named = data_controller(&state.db, cs.community.id)
        .await
        .map_err(AppError::internal)?
        .is_some();
    let (former_owners, awaiting_lots) = owners_without_lot(&state.db, cs.community.id)
        .await
        .map_err(AppError::internal)?
        .into_iter()
        .partition(|owner| owner.ever_owned_a_lot);
    let status = if notice.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let mut phones = numbers_by_owner(&mut conn, cs.community.id).await?;
    drop(conn);
    let page = LotsPage {
        layout: Layout::cs(&cs, Section::Lots),
        owners: owner_summaries(&lots)?
            .into_iter()
            .map(|mut owner| {
                owner.phone_numbers = phones.remove(&owner.membership_id).unwrap_or_default();
                owner
            })
            .collect(),
        total: total_tantiemes(&lots)?,
        lots,
        former_owners,
        awaiting_lots,
        controller_named,
        notice,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

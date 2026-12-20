//! `/history`: the community's history, for the CS, newest first.

use askama::Template;
use axum::extract::{Query, State};
use axum::response::Html;
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::enums::ActorKind;
use crate::domain::ids::CommunityId;
use crate::error::AppError;
use crate::history::describe::{Names, describe, referenced_memberships};
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;

const PAGE_SIZE: i64 = 100;

/// `?before=<id>`: the entries older than `id`.
#[derive(Debug, Deserialize)]
pub(crate) struct HistoryQuery {
    before: Option<i64>,
}

struct Entry {
    when: String,
    actor: String,
    sentence: String,
}

#[derive(Template)]
#[template(path = "history/page.html")]
struct HistoryPage {
    layout: Layout,
    entries: Vec<Entry>,
    older: Option<i64>,
}

/// `GET /history`.
pub(crate) async fn history_page(
    State(state): State<AppState>,
    cs: CsMember,
    Query(query): Query<HistoryQuery>,
) -> Result<Html<String>, AppError> {
    let mut rows = sqlx::query!(
        r#"select e.id, e.kind, e.data, e.actor_kind as "actor_kind: ActorKind",
                  u.first_name, u.last_name,
                  to_char(e.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY HH24:MI') as "when!"
           from community_events e
           left join users u on u.id = e.actor_user_id
           where e.community_id = $1 and ($2::bigint is null or e.id < $2)
           order by e.id desc
           limit $3"#,
        cs.community.id as CommunityId,
        query.before,
        PAGE_SIZE + 1
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::internal)?;
    let has_more = rows.len() as i64 > PAGE_SIZE;
    rows.truncate(PAGE_SIZE as usize);

    let ids: Vec<String> = rows
        .iter()
        .flat_map(|row| referenced_memberships(&row.data).map(str::to_owned))
        .collect();
    let names: Names = sqlx::query!(
        r#"select m.id::text as "id!", u.first_name, u.last_name
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and m.id::text = any($2)"#,
        cs.community.id as CommunityId,
        &ids
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::internal)?
    .into_iter()
    .map(|row| {
        (
            row.id,
            display_name(row.first_name.as_deref(), row.last_name.as_deref()),
        )
    })
    .collect();

    let older = has_more.then(|| rows.last().map(|row| row.id)).flatten();
    let entries = rows
        .into_iter()
        .map(|row| Entry {
            when: row.when,
            actor: match row.actor_kind {
                ActorKind::Member => {
                    display_name(row.first_name.as_deref(), row.last_name.as_deref())
                }
                ActorKind::PlatformAdmin => "Administrateur de la plateforme".to_owned(),
                ActorKind::SyndicLink => "Le Syndic".to_owned(),
                ActorKind::System => "Automatique".to_owned(),
            },
            sentence: describe(&row.kind, &row.data, &names)
                .unwrap_or_else(|| format!("Modification ({})", row.kind)),
        })
        .collect();
    let page = HistoryPage {
        layout: Layout::cs(&cs, Section::History),
        entries,
        older,
    };
    Ok(Html(page.render().map_err(AppError::internal)?))
}

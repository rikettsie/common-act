//! `/contacts`: the book, searchable like the subjects (French words,
//! accents and typos forgiven), with the Syndic's contacts, read-only.

use askama::Template;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::contacts::{PersonView, people_of};
use crate::domain::ids::{CommunityId, ContactId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::settings::syndic::{SyndicContact, syndic_contacts};

/// The longest search accepted.
const MAX_SEARCH_CHARS: usize = 200;
/// How close a misspelt word must be to count as found (as for subjects).
const FUZZY_MATCH: f32 = 0.5;

/// `GET /contacts` query.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct BookQuery {
    q: Option<String>,
}

/// A card, with its people.
pub(crate) struct CardView {
    pub(crate) id: ContactId,
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) description: Option<String>,
    pub(crate) people: Vec<PersonView>,
}

#[derive(Template)]
#[template(path = "contacts/book.html")]
struct BookPage {
    layout: Layout,
    search: String,
    cards: Vec<CardView>,
    syndic: Vec<SyndicContact>,
    error: Option<String>,
}

impl BookPage {
    /// « 3 contacts », counting the Syndic's.
    fn count_line(&self) -> String {
        match self.cards.len() + self.syndic.len() {
            0 => "Aucun contact".to_owned(),
            1 => "1 contact".to_owned(),
            count => format!("{count} contacts"),
        }
    }
}

/// `GET /contacts`.
pub(crate) async fn book_page(
    State(state): State<AppState>,
    cs: CsMember,
    Query(query): Query<BookQuery>,
) -> Result<Response, AppError> {
    let search = query.q.unwrap_or_default().trim().to_owned();
    if search.chars().count() > MAX_SEARCH_CHARS {
        let page = BookPage {
            layout: Layout::cs(&cs, Section::Contacts),
            search,
            cards: Vec::new(),
            syndic: Vec::new(),
            error: Some(format!(
                "Recherche : {MAX_SEARCH_CHARS} caractères au plus."
            )),
        };
        let body = page.render().map_err(AppError::internal)?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Html(body)).into_response());
    }
    let wanted = (!search.is_empty()).then_some(search.as_str());
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let cards = matching_cards(&mut conn, cs.community.id, wanted).await?;
    let syndic = syndic_contacts(&mut conn, cs.community.id)
        .await?
        .into_iter()
        .filter(|contact| wanted.is_none_or(|search| syndic_matches(contact, search)))
        .collect();
    let page = BookPage {
        layout: Layout::cs(&cs, Section::Contacts),
        search,
        cards,
        syndic,
        error: None,
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

/// The cards in the book matching `search` (all of them without one),
/// by name, with their people.
async fn matching_cards(
    conn: &mut sqlx::PgConnection,
    community: CommunityId,
    search: Option<&str>,
) -> Result<Vec<CardView>, AppError> {
    let rows = sqlx::query!(
        r#"select c.id as "id: ContactId", c.name, c.role, c.description
           from contacts c
           cross join lateral (
               select lower(immutable_unaccent(concat_ws(' ', c.name, c.role, c.description,
                   (select string_agg(concat_ws(' ', p.first_name, p.last_name, p.job_title,
                                                p.email::text,
                                                array_to_string(p.phone_numbers, ' '),
                                                regexp_replace(array_to_string(p.phone_numbers, ' '),
                                                               '[^0-9 ]', '', 'g')), ' ')
                    from contact_people p where p.contact_id = c.id)))) as text
           ) haystack
           where c.community_id = $1 and c.archived_at is null
             and ($2::text is null
                  or strpos(haystack.text, lower(immutable_unaccent($2))) > 0
                  or word_similarity(lower(immutable_unaccent($2)), haystack.text) >= $3)
           order by lower(c.name), c.id"#,
        community as CommunityId,
        search,
        FUZZY_MATCH
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let ids: Vec<ContactId> = rows.iter().map(|row| row.id).collect();
    let mut people = people_of(conn, community, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let (mine, others): (Vec<PersonView>, Vec<PersonView>) = people
                .drain(..)
                .partition(|person| person.contact == row.id);
            people = others;
            CardView {
                id: row.id,
                name: row.name,
                role: row.role,
                description: row.description,
                people: mine,
            }
        })
        .collect())
}

/// Whether a Syndic contact matches `search`, ignoring case.
fn syndic_matches(contact: &SyndicContact, search: &str) -> bool {
    let search = search.to_lowercase();
    [
        Some(contact.name.as_str()),
        Some(contact.email.as_str()),
        contact.job_title.as_deref(),
        contact.description.as_deref(),
    ]
    .into_iter()
    .flatten()
    .chain(contact.phone_numbers.iter().map(String::as_str))
    .any(|text| text.to_lowercase().contains(&search))
}

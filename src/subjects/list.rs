//! `GET /subjects` (0023): the subjects the viewer may see, by status view,
//! tag and search, 100 at a time. A search looks in titles and
//! descriptions, by French full text (accents, plurals) or by trigram
//! resemblance (typos, missing letters, word beginnings).
//!
//! The next ones come from a cursor, not a page number, so subjects created
//! meanwhile are neither skipped nor repeated. With htmx (`HX-Request`),
//! only the next items are sent, to append to the list.

use askama::Template;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::http::header::VARY;
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{DecisionOutcome, MembershipRole, SubjectStatus, SubjectVisibility};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::routing::CurrentCommunity;
use crate::subjects::syndic_access::syndic_subject_list;
use crate::subjects::tags::tag_name;
use crate::subjects::view::{Badge, OVERDUE_AFTER_DAYS, Viewer, decision_badge};

/// Subjects shown at once.
const PAGE_SIZE: usize = 100;

/// Every subject status (a test checks none is missing).
const STATUSES: [SubjectStatus; 9] = [
    SubjectStatus::Pending,
    SubjectStatus::Open,
    SubjectStatus::Decided,
    SubjectStatus::HandedToSyndic,
    SubjectStatus::Acknowledged,
    SubjectStatus::Done,
    SubjectStatus::Closed,
    SubjectStatus::Abandoned,
    SubjectStatus::Withdrawn,
];
const MAX_SEARCH_CHARS: usize = 200;
/// How closely the typed words must resemble a passage of a subject
/// (`word_similarity`, 0 to 1) for a search to find it despite typos:
/// 0.5 lets « acsenseur », « interfone » or « electrisite » through, and
/// nothing unrelated in the cases we tried.
const FUZZY_MATCH: f32 = 0.5;

/// The status views: which statuses each one shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusView {
    /// Pending (as the viewer may see them) and open: the default.
    Current,
    /// Decided, handed to the Syndic, acknowledged or done.
    Decided,
    /// Ended without a decision: closed, abandoned or withdrawn.
    Closed,
    All,
}

impl StatusView {
    const ALL: [Self; 4] = [Self::Current, Self::Decided, Self::Closed, Self::All];

    /// The view named in the URL; the default without one, `None` for an
    /// unknown name.
    fn from_param(param: Option<&str>) -> Option<Self> {
        match param {
            None | Some("current") => Some(Self::Current),
            Some("decided") => Some(Self::Decided),
            Some("closed") => Some(Self::Closed),
            Some("all") => Some(Self::All),
            Some(_) => None,
        }
    }

    pub(crate) fn param(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Decided => "decided",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Current => "En cours",
            Self::Decided => "Décidés",
            Self::Closed => "Clos, abandonnés ou retirés",
            Self::All => "Tous",
        }
    }

    /// The view a subject in `status` belongs to, besides « Tous ».
    fn of(status: SubjectStatus) -> Self {
        match status {
            SubjectStatus::Pending | SubjectStatus::Open => Self::Current,
            SubjectStatus::Decided
            | SubjectStatus::HandedToSyndic
            | SubjectStatus::Acknowledged
            | SubjectStatus::Done => Self::Decided,
            SubjectStatus::Closed | SubjectStatus::Abandoned | SubjectStatus::Withdrawn => {
                Self::Closed
            }
        }
    }

    /// The statuses this view shows.
    fn statuses(self) -> Vec<SubjectStatus> {
        STATUSES
            .into_iter()
            .filter(|status| self == Self::All || Self::of(*status) == self)
            .collect()
    }

    /// Whether sorting by closing date means anything here.
    fn may_sort_by_closing(self) -> bool {
        self != Self::Current
    }
}

/// The order of the list, when there is no search (a search is sorted by
/// relevance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortOrder {
    Created,
    Closed,
}

impl SortOrder {
    fn from_param(param: Option<&str>) -> Option<Self> {
        match param {
            None | Some("created") => Some(Self::Created),
            Some("closed") => Some(Self::Closed),
            Some(_) => None,
        }
    }
}

/// Where the next subjects start: just after this one, in list order.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cursor {
    group: i32,
    key: f64,
    id: SubjectId,
}

impl Cursor {
    fn to_param(self) -> String {
        format!("{}_{}_{}", self.group, self.key, self.id)
    }

    fn from_param(param: &str) -> Option<Self> {
        let mut parts = param.splitn(3, '_');
        Some(Self {
            group: parts.next()?.parse().ok()?,
            key: parts
                .next()?
                .parse()
                .ok()
                .filter(|key: &f64| key.is_finite())?,
            id: parts.next()?.parse().ok()?,
        })
    }
}

/// The list's URL parameters, as received.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ListQuery {
    q: Option<String>,
    status: Option<String>,
    tag: Option<String>,
    sort: Option<String>,
    after: Option<String>,
}

/// The list's filters, checked.
#[derive(Debug, Clone)]
struct Filters {
    view: StatusView,
    sort: SortOrder,
    tag: Option<String>,
    search: Option<String>,
}

impl Filters {
    /// The filters in `query`; `None` when one of them is not a valid value,
    /// which no link of the application produces.
    fn from_query(query: &ListQuery) -> Option<Self> {
        let view = StatusView::from_param(query.status.as_deref())?;
        let sort = SortOrder::from_param(query.sort.as_deref())?;
        let tag = match query.tag.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(tag) => Some(tag_name(tag).ok()?),
        };
        let search = query
            .q
            .as_deref()
            .map(str::trim)
            .filter(|search| !search.is_empty())
            .map(str::to_owned);
        Some(Self {
            view,
            sort: if view.may_sort_by_closing() {
                sort
            } else {
                SortOrder::Created
            },
            tag,
            search,
        })
    }

    /// The list's URL with these filters, starting after `after`.
    fn url(&self, after: Option<Cursor>) -> String {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(search) = &self.search {
            pairs.push(("q", search.clone()));
        }
        if self.view != StatusView::Current {
            pairs.push(("status", self.view.param().to_owned()));
        }
        if let Some(tag) = &self.tag {
            pairs.push(("tag", tag.clone()));
        }
        if self.sort == SortOrder::Closed {
            pairs.push(("sort", "closed".to_owned()));
        }
        if let Some(after) = after {
            pairs.push(("after", after.to_param()));
        }
        with_query("/subjects", &pairs)
    }

    fn with_view(&self, view: StatusView) -> Self {
        Self {
            view,
            sort: SortOrder::Created,
            ..self.clone()
        }
    }

    fn with_tag(&self, tag: Option<&str>) -> Self {
        Self {
            tag: tag.map(str::to_owned),
            ..self.clone()
        }
    }

    fn with_sort(&self, sort: SortOrder) -> Self {
        Self {
            sort,
            ..self.clone()
        }
    }

    fn without_search(&self) -> Self {
        Self {
            search: None,
            ..self.clone()
        }
    }

    fn is_filtered(&self) -> bool {
        self.tag.is_some() || self.search.is_some()
    }
}

/// `path?name=value&…`, each part percent-encoded (RFC 3986); `path` alone
/// without pairs.
fn with_query(path: &str, pairs: &[(&str, String)]) -> String {
    if pairs.is_empty() {
        return path.to_owned();
    }
    let query: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{}={}", percent_encoded(name), percent_encoded(value)))
        .collect();
    format!("{path}?{}", query.join("&"))
}

fn percent_encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The list's URL for one tag, in `view`: what a tag links to.
pub(crate) fn tag_url(view: StatusView, tag: &str) -> String {
    Filters {
        view,
        sort: SortOrder::Created,
        tag: Some(tag.to_owned()),
        search: None,
    }
    .url(None)
}

/// A subject in the list.
pub(crate) struct ListedSubject {
    pub(crate) id: SubjectId,
    pub(crate) title: String,
    pub(crate) author: String,
    pub(crate) created_on: String,
    pub(crate) badge: Badge,
    pub(crate) overdue: bool,
    pub(crate) private: bool,
    /// Each tag with the list's URL filtered on it.
    pub(crate) tags: Vec<(String, String)>,
}

/// The two sorting links, for the views where closing dates mean something.
struct SortLinks {
    by_creation: String,
    by_closing: String,
    closing_first: bool,
}

/// A tag of the subjects in view, as a filter.
struct TagChip {
    name: String,
    /// Subjects in view that carry it.
    count: i64,
    /// The list filtered on it, or without it when it is the current filter.
    url: String,
    current: bool,
}

/// A link of the status views.
struct ViewLink {
    label: &'static str,
    url: String,
    current: bool,
}

#[derive(Template)]
#[template(path = "subjects/list.html")]
struct ListPage {
    layout: Layout,
    views: Vec<ViewLink>,
    search: String,
    /// The current filters, to keep them when searching.
    status_param: Option<&'static str>,
    tag: Option<String>,
    /// The link that drops the tag filter, the search, or both.
    without_tag: String,
    without_search: String,
    clear_all: String,
    sort_links: Option<SortLinks>,
    tag_chips: Vec<TagChip>,
    /// « 3 sujets en cours », for the whole list, beyond the first page.
    count_line: String,
    /// How many subjects each view holds, whatever the view shown.
    view_counts: ViewCounts,
    filtered: bool,
    /// Why the search could not run.
    error: Option<String>,
    subjects: Vec<ListedSubject>,
    more_url: Option<String>,
}

/// The next items only, for htmx to append.
#[derive(Template)]
#[template(path = "subjects/list_items.html")]
struct ListItems {
    subjects: Vec<ListedSubject>,
    more_url: Option<String>,
}

/// `GET /subjects`.
pub(crate) async fn subject_list(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    if user.role == MembershipRole::Syndic {
        return syndic_subject_list(&mut conn, &community, &user).await;
    }
    let Some(viewer) = Viewer::of(&mut conn, community.id, &user).await? else {
        return Err(AppError::NotFound);
    };
    let filters = Filters::from_query(&query).ok_or(AppError::NotFound)?;
    let after = match query.after.as_deref() {
        None => None,
        Some(param) => Some(Cursor::from_param(param).ok_or(AppError::NotFound)?),
    };
    let search_too_long = filters
        .search
        .as_ref()
        .is_some_and(|search| search.chars().count() > MAX_SEARCH_CHARS);
    let (subjects, more) = if search_too_long {
        (Vec::new(), None)
    } else {
        page_of_subjects(&mut conn, community.id, viewer, &filters, after).await?
    };
    let more_url = more.map(|cursor| filters.url(Some(cursor)));
    let (total, tag_counts) = if search_too_long {
        (0, Vec::new())
    } else {
        facets(&mut conn, community.id, viewer, &filters).await?
    };
    let view_counts = if search_too_long {
        ViewCounts::default()
    } else {
        view_counts(&mut conn, community.id, viewer, &filters).await?
    };
    let tag_chips = tag_counts
        .into_iter()
        .map(|(name, count)| {
            let current = filters
                .tag
                .as_deref()
                .is_some_and(|tag| tag.to_lowercase() == name.to_lowercase());
            let url = if current {
                filters.with_tag(None).url(None)
            } else {
                filters.with_tag(Some(&name)).url(None)
            };
            TagChip {
                name,
                count,
                url,
                current,
            }
        })
        .collect();

    if headers.contains_key("hx-request") && after.is_some() {
        let items = ListItems { subjects, more_url };
        return Ok((
            [(VARY, "HX-Request")],
            Html(items.render().map_err(AppError::internal)?),
        )
            .into_response());
    }
    let page = ListPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        views: StatusView::ALL
            .into_iter()
            .map(|view| ViewLink {
                label: view.label(),
                url: filters.with_view(view).url(None),
                current: view == filters.view,
            })
            .collect(),
        search: filters.search.clone().unwrap_or_default(),
        status_param: (filters.view != StatusView::Current).then(|| filters.view.param()),
        tag: filters.tag.clone(),
        without_tag: filters.with_tag(None).url(None),
        without_search: filters.without_search().url(None),
        clear_all: filters.with_tag(None).without_search().url(None),
        sort_links: (filters.view.may_sort_by_closing() && filters.search.is_none()).then(|| {
            SortLinks {
                by_creation: filters.with_sort(SortOrder::Created).url(None),
                by_closing: filters.with_sort(SortOrder::Closed).url(None),
                closing_first: filters.sort == SortOrder::Closed,
            }
        }),
        tag_chips,
        count_line: count_line(total, filters.view),
        view_counts,
        filtered: filters.is_filtered(),
        error: search_too_long
            .then(|| format!("Recherche : {MAX_SEARCH_CHARS} caractères au plus.")),
        subjects,
        more_url,
    };
    let body = page.render().map_err(AppError::internal)?;
    Ok(([(VARY, "HX-Request")], Html(body)).into_response())
}

/// « 1 sujet en cours », « 3 sujets décidés », « 12 sujets au total ».
fn count_line(total: i64, view: StatusView) -> String {
    let one = total == 1;
    let noun = if one { "sujet" } else { "sujets" };
    let qualifier = match (view, one) {
        (StatusView::Current, _) => "en cours",
        (StatusView::Decided, true) => "décidé",
        (StatusView::Decided, false) => "décidés",
        (StatusView::Closed, true) => "clos, abandonné ou retiré",
        (StatusView::Closed, false) => "clos, abandonnés ou retirés",
        (StatusView::All, _) => "au total",
    };
    format!("{total} {noun} {qualifier}")
}

/// How many subjects each view holds, for the summary under the search bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ViewCounts {
    current: i64,
    decided: i64,
    closed: i64,
}

impl ViewCounts {
    fn total(self) -> i64 {
        self.current
            .saturating_add(self.decided)
            .saturating_add(self.closed)
    }

    /// « En cours : 2 · Décidés : 1 · Clos, abandonnés ou retirés : 1 · Total : 4 ».
    fn line(self) -> String {
        format!(
            "{} : {} · {} : {} · {} : {} · Total : {}",
            StatusView::Current.label(),
            self.current,
            StatusView::Decided.label(),
            self.decided,
            StatusView::Closed.label(),
            self.closed,
            self.total()
        )
    }
}

/// The subjects the viewer sees in each view, with the search and the tag
/// filter applied, whatever the view shown.
async fn view_counts(
    conn: &mut sqlx::PgConnection,
    community: CommunityId,
    viewer: Viewer,
    filters: &Filters,
) -> Result<ViewCounts, AppError> {
    let rows = sqlx::query!(
        r#"select s.status as "status!: SubjectStatus", count(*) as "count!"
           from subjects s
           where s.community_id = $1
             and can_see_subject(s.id, $2, $3)
             and ($4::text is null
                  or s.search_vector @@ websearch_to_tsquery('fr_unaccent', $4)
                  or word_similarity(lower(immutable_unaccent($4)), s.search_text) >= $6)
             and ($5::text is null
                  or exists (select 1 from subject_tags st join tags t on t.id = st.tag_id
                             where st.subject_id = s.id and t.name = $5::text::citext))
           group by s.status"#,
        community as CommunityId,
        viewer.membership_id as MembershipId,
        viewer.is_cs,
        filters.search.as_deref(),
        filters.tag.as_deref(),
        FUZZY_MATCH
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .fold(ViewCounts::default(), |mut counts, row| {
            let slot = match StatusView::of(row.status) {
                StatusView::Current => &mut counts.current,
                StatusView::Decided => &mut counts.decided,
                StatusView::Closed | StatusView::All => &mut counts.closed,
            };
            *slot = slot.saturating_add(row.count);
            counts
        }))
}

/// How many subjects match every filter, and the tags of the subjects in
/// the status view and search (whatever the tag filter), with how many
/// carry each: the list's count line and its tag filters.
async fn facets(
    conn: &mut sqlx::PgConnection,
    community: CommunityId,
    viewer: Viewer,
    filters: &Filters,
) -> Result<(i64, Vec<(String, i64)>), AppError> {
    let rows = sqlx::query!(
        r#"with matching as (
               select s.id from subjects s
               where s.community_id = $1
                 and can_see_subject(s.id, $2, $3)
                 and s.status = any($4)
                 and ($5::text is null
                      or s.search_vector @@ websearch_to_tsquery('fr_unaccent', $5)
                      or word_similarity(lower(immutable_unaccent($5)), s.search_text) >= $7)
           )
           select null::text as tag,
                  (select count(*) from matching m
                   where $6::text is null
                      or exists (select 1 from subject_tags st join tags t on t.id = st.tag_id
                                 where st.subject_id = m.id and t.name = $6::text::citext))
                      as "count!"
           union all
           (select t.name::text, count(*)
            from matching m
            join subject_tags st on st.subject_id = m.id
            join tags t on t.id = st.tag_id
            group by t.name
            order by count(*) desc, t.name)"#,
        community as CommunityId,
        viewer.membership_id as MembershipId,
        viewer.is_cs,
        &filters.view.statuses() as &[SubjectStatus],
        filters.search.as_deref(),
        filters.tag.as_deref(),
        FUZZY_MATCH
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    let total = rows
        .iter()
        .find(|row| row.tag.is_none())
        .map_or(0, |row| row.count);
    let tags = rows
        .into_iter()
        .filter_map(|row| row.tag.map(|tag| (tag, row.count)))
        .collect();
    Ok((total, tags))
}

/// One page of subjects after `after`, and where the next page starts if
/// there is one.
async fn page_of_subjects(
    conn: &mut sqlx::PgConnection,
    community: CommunityId,
    viewer: Viewer,
    filters: &Filters,
    after: Option<Cursor>,
) -> Result<(Vec<ListedSubject>, Option<Cursor>), AppError> {
    let sort = match filters.sort {
        SortOrder::Created => "created",
        SortOrder::Closed => "closed",
    };
    let limit = i64::try_from(PAGE_SIZE + 1).map_err(AppError::internal)?;
    // `grp` puts the subjects the CS must validate first; `sort_key` is the
    // relevance of a search, or the date the list is sorted by, in seconds.
    let rows = sqlx::query!(
        r#"with listed as (
               select s.id, s.title, s.status, s.decision_outcome, s.visibility, s.created_at,
                      u.first_name, u.last_name,
                      (case when s.status = 'pending' and $3 then 0 else 1 end) as grp,
                      (case
                           when $7::text is not null
                               then greatest(
                                   ts_rank(s.search_vector,
                                           websearch_to_tsquery('fr_unaccent', $7)),
                                   word_similarity(lower(immutable_unaccent($7)), s.search_text)
                               )::float8
                           when $8 = 'closed'
                               then extract(epoch from coalesce(s.closed_at, s.created_at))::float8
                           else extract(epoch from s.created_at)::float8
                       end) as sort_key
               from subjects s
               join memberships m on m.id = s.author_membership_id
               join users u on u.id = m.user_id
               where s.community_id = $1
                 and can_see_subject(s.id, $2, $3)
                 and s.status = any($5)
                 and ($6::text is null
                      or exists (select 1 from subject_tags st join tags t on t.id = st.tag_id
                                 where st.subject_id = s.id and t.name = $6::text::citext))
                 and ($7::text is null
                      or s.search_vector @@ websearch_to_tsquery('fr_unaccent', $7)
                      or word_similarity(lower(immutable_unaccent($7)), s.search_text)
                         >= $13)
           )
           select l.id as "id!: SubjectId", l.title as "title!",
                  l.status as "status!: SubjectStatus",
                  l.decision_outcome as "outcome: DecisionOutcome",
                  exists (select 1 from outside_decision_completions oc
                          where oc.subject_id = l.id) as "done_outside!",
                  l.visibility as "visibility!: SubjectVisibility",
                  l.first_name, l.last_name,
                  to_char(l.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "created_on!",
                  ((l.status = 'pending'
                   and l.created_at < now() - make_interval(days => $4))
                   or exists (select 1 from cs_motions cm
                              where cm.subject_id = l.id and cm.status = 'pending'
                                and cm.deadline < now())) as "overdue!",
                  array(select t.name::text from subject_tags st join tags t on t.id = st.tag_id
                        where st.subject_id = l.id order by t.name) as "tags!",
                  l.grp as "grp!", l.sort_key as "sort_key!"
           from listed l
           where $9::int is null
              or l.grp > $9
              or (l.grp = $9 and (l.sort_key < $10 or (l.sort_key = $10 and l.id < $11)))
           order by l.grp, l.sort_key desc, l.id desc
           limit $12"#,
        community as CommunityId,
        viewer.membership_id as MembershipId,
        viewer.is_cs,
        OVERDUE_AFTER_DAYS,
        &filters.view.statuses() as &[SubjectStatus],
        filters.tag.as_deref(),
        filters.search.as_deref(),
        sort,
        after.map(|cursor| cursor.group),
        after.map(|cursor| cursor.key),
        after.map(|cursor| cursor.id) as Option<SubjectId>,
        limit,
        FUZZY_MATCH
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    let more = rows.len() > PAGE_SIZE;
    let next = rows.get(PAGE_SIZE - 1).filter(|_| more).map(|row| Cursor {
        group: row.grp,
        key: row.sort_key,
        id: row.id,
    });
    let subjects = rows
        .into_iter()
        .take(PAGE_SIZE)
        .map(|row| ListedSubject {
            id: row.id,
            title: row.title,
            author: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            created_on: row.created_on,
            badge: decision_badge(row.status, row.outcome, row.done_outside),
            overdue: row.overdue,
            private: row.visibility == SubjectVisibility::Private,
            tags: row
                .tags
                .into_iter()
                .map(|tag| {
                    let url = tag_url(filters.view, &tag);
                    (tag, url)
                })
                .collect(),
        })
        .collect();
    Ok((subjects, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_survives_its_round_trip_through_the_url() {
        let cursor = Cursor {
            group: 1,
            key: 1_797_865_313.123_456,
            id: "01a2982a-8244-7cbb-867c-28690bf3e837".parse().unwrap(),
        };
        assert_eq!(Cursor::from_param(&cursor.to_param()), Some(cursor));
        assert_eq!(Cursor::from_param("1_NaN_x"), None);
    }

    #[test]
    fn urls_keep_the_filters_and_encode_them() {
        let filters = Filters {
            view: StatusView::Decided,
            sort: SortOrder::Closed,
            tag: Some("Parties communes".to_owned()),
            search: Some("fuite & eau".to_owned()),
        };
        assert_eq!(
            filters.url(None),
            "/subjects?q=fuite%20%26%20eau&status=decided&tag=Parties%20communes&sort=closed"
        );
        assert_eq!(
            filters
                .with_view(StatusView::Current)
                .with_tag(None)
                .without_search()
                .url(None),
            "/subjects"
        );
    }

    #[test]
    fn the_status_list_is_complete_and_all_shows_every_status() {
        use strum::IntoEnumIterator;
        assert_eq!(STATUSES.len(), SubjectStatus::iter().count());
        assert_eq!(StatusView::All.statuses().len(), STATUSES.len());
    }
}

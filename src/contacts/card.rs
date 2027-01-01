//! A card of the book: creating, correcting and archiving it, and its
//! people. Archiving and removing a person ask for a confirmation first.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::contacts::{
    CardForm, MAX_PEOPLE, PersonForm, PersonView, StoredCard, checked_card, checked_person,
    lock_card, people_of, record_change,
};
use crate::domain::ids::{CommunityId, ContactId, ContactPersonId};
use crate::error::AppError;
use crate::layout::{Layout, Section};

#[derive(Template)]
#[template(path = "contacts/card.html")]
struct CardPage {
    layout: Layout,
    /// `None` while creating the card.
    contact: Option<ContactId>,
    form: CardForm,
    errors: Vec<String>,
    people: Vec<PersonView>,
    person_form: PersonForm,
    person_errors: Vec<String>,
}

fn status_of(failed: bool) -> StatusCode {
    if failed {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    }
}

fn render(page: &impl Template, failed: bool) -> Result<Response, AppError> {
    let body = page.render().map_err(AppError::internal)?;
    Ok((status_of(failed), Html(body)).into_response())
}

fn form_of(card: &StoredCard) -> CardForm {
    CardForm {
        name: card.name.clone(),
        role: card.role.clone(),
        description: card.description.clone().unwrap_or_default(),
    }
}

/// `GET /contacts/new`.
pub(crate) async fn new_form(cs: CsMember) -> Result<Response, AppError> {
    let page = CardPage {
        layout: Layout::cs(&cs, Section::Contacts),
        contact: None,
        form: CardForm::default(),
        errors: Vec::new(),
        people: Vec::new(),
        person_form: PersonForm::default(),
        person_errors: Vec::new(),
    };
    render(&page, false)
}

/// `POST /contacts/new`: adds a card, then opens it to add its people.
pub(crate) async fn create(
    State(state): State<AppState>,
    cs: CsMember,
    Form(form): Form<CardForm>,
) -> Result<Response, AppError> {
    let card = match checked_card(&form) {
        Ok(card) => card,
        Err(errors) => {
            let page = CardPage {
                layout: Layout::cs(&cs, Section::Contacts),
                contact: None,
                form,
                errors,
                people: Vec::new(),
                person_form: PersonForm::default(),
                person_errors: Vec::new(),
            };
            return render(&page, true);
        }
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let contact = sqlx::query_scalar!(
        r#"insert into contacts (community_id, name, role, description)
           values ($1, $2, $3, $4)
           returning id as "id: ContactId""#,
        cs.community.id as CommunityId,
        card.name,
        card.role,
        card.description
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_change(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        contact,
        &card.name,
        "added",
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("contact added");
    Ok(Redirect::to(&format!("/contacts/{contact}")).into_response())
}

async fn card_page(
    state: &AppState,
    cs: &CsMember,
    card: &StoredCard,
    form: CardForm,
    errors: Vec<String>,
    person_form: PersonForm,
    person_errors: Vec<String>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let people = people_of(&mut conn, cs.community.id, &[card.id]).await?;
    let failed = !errors.is_empty() || !person_errors.is_empty();
    let page = CardPage {
        layout: Layout::cs(cs, Section::Contacts),
        contact: Some(card.id),
        form,
        errors,
        people,
        person_form,
        person_errors,
    };
    render(&page, failed)
}

/// `GET /contacts/{contact_id}`.
pub(crate) async fn edit_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<ContactId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let card = lock_card(&mut tx, cs.community.id, contact).await?;
    drop(tx);
    let form = form_of(&card);
    card_page(
        &state,
        &cs,
        &card,
        form,
        Vec::new(),
        PersonForm::default(),
        Vec::new(),
    )
    .await
}

/// `POST /contacts/{contact_id}`: corrects the card.
pub(crate) async fn save(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<ContactId>,
    Form(form): Form<CardForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let stored = lock_card(&mut tx, cs.community.id, contact).await?;
    let card = match checked_card(&form) {
        Ok(card) => card,
        Err(errors) => {
            drop(tx);
            return card_page(
                &state,
                &cs,
                &stored,
                form,
                errors,
                PersonForm::default(),
                Vec::new(),
            )
            .await;
        }
    };
    let unchanged = card.name == stored.name
        && card.role == stored.role
        && card.description == stored.description;
    if !unchanged {
        sqlx::query!(
            "update contacts set name = $2, role = $3, description = $4 where id = $1",
            contact as ContactId,
            card.name,
            card.role,
            card.description
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?;
        record_change(
            &mut tx,
            cs.community.id,
            cs.user.user_id,
            contact,
            &card.name,
            "edited",
        )
        .await?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/contacts").into_response())
}

#[derive(Template)]
#[template(path = "contacts/confirm.html")]
struct ConfirmPage {
    layout: Layout,
    heading: String,
    effect: String,
    action: String,
    button: &'static str,
    back: String,
}

/// `GET /contacts/{contact_id}/archive`: what archiving does, before it.
pub(crate) async fn archive_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<ContactId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let card = lock_card(&mut tx, cs.community.id, contact).await?;
    drop(tx);
    let page = ConfirmPage {
        layout: Layout::cs(&cs, Section::Contacts),
        heading: format!("Retirer « {} » du carnet ?", card.name),
        effect: "La fiche et ses personnes n'apparaîtront plus dans le carnet ni dans les choix d'intervenants. Sur les sujets où ce contact est intervenu, il restera nommé, comme ancien contact.".to_owned(),
        action: format!("/contacts/{contact}/archive"),
        button: "Retirer du carnet",
        back: format!("/contacts/{contact}"),
    };
    render(&page, false)
}

/// `POST /contacts/{contact_id}/archive`.
pub(crate) async fn archive(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<ContactId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let card = lock_card(&mut tx, cs.community.id, contact).await?;
    sqlx::query!(
        "update contacts set archived_at = now() where id = $1",
        contact as ContactId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_change(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        contact,
        &card.name,
        "archived",
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("contact archived");
    Ok(Redirect::to("/contacts").into_response())
}

/// `POST /contacts/{contact_id}/people`: adds a person to the card.
pub(crate) async fn add_person(
    State(state): State<AppState>,
    cs: CsMember,
    Path(contact): Path<ContactId>,
    Form(form): Form<PersonForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let card = lock_card(&mut tx, cs.community.id, contact).await?;
    let count = sqlx::query_scalar!(
        r#"select count(*) as "count!" from contact_people where contact_id = $1"#,
        contact as ContactId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let checked = if count >= MAX_PEOPLE {
        Err(vec![format!(
            "Une fiche compte au plus {MAX_PEOPLE} personnes."
        )])
    } else {
        checked_person(&form)
    };
    let person = match checked {
        Ok(person) => person,
        Err(errors) => {
            drop(tx);
            let card_form = form_of(&card);
            return card_page(&state, &cs, &card, card_form, Vec::new(), form, errors).await;
        }
    };
    sqlx::query!(
        "insert into contact_people (contact_id, community_id, first_name, last_name, job_title,
                                     email, phone_numbers)
         values ($1, $2, $3, $4, $5, $6::text::citext, $7)",
        contact as ContactId,
        cs.community.id as CommunityId,
        person.first_name,
        person.last_name,
        person.job_title,
        person.email,
        &person.phone_numbers
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_change(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        contact,
        &card.name,
        "person_added",
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/contacts/{contact}")).into_response())
}

/// The person `person` of the card `contact`, if both are in the book.
async fn lock_person(
    conn: &mut sqlx::PgConnection,
    community: CommunityId,
    contact: ContactId,
    person: ContactPersonId,
) -> Result<(StoredCard, PersonView), AppError> {
    let card = lock_card(conn, community, contact).await?;
    let found = sqlx::query_as!(
        PersonView,
        r#"select id as "id: ContactPersonId", contact_id as "contact: ContactId",
                  first_name, last_name, job_title, email::text as email, phone_numbers
           from contact_people
           where id = $1 and contact_id = $2 and community_id = $3
           for update"#,
        person as ContactPersonId,
        contact as ContactId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    Ok((card, found))
}

#[derive(Template)]
#[template(path = "contacts/person.html")]
struct PersonPage {
    layout: Layout,
    contact: ContactId,
    card_name: String,
    person: ContactPersonId,
    person_form: PersonForm,
    errors: Vec<String>,
}

/// `GET /contacts/{contact_id}/people/{person_id}`.
pub(crate) async fn person_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path((contact, person)): Path<(ContactId, ContactPersonId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (card, found) = lock_person(&mut tx, cs.community.id, contact, person).await?;
    drop(tx);
    let page = PersonPage {
        layout: Layout::cs(&cs, Section::Contacts),
        contact,
        card_name: card.name,
        person,
        person_form: PersonForm {
            first_name: found.first_name,
            last_name: found.last_name,
            job_title: found.job_title.unwrap_or_default(),
            email: found.email.unwrap_or_default(),
            phone_numbers: found.phone_numbers.join("\n"),
        },
        errors: Vec::new(),
    };
    render(&page, false)
}

/// `POST /contacts/{contact_id}/people/{person_id}`: corrects a person.
pub(crate) async fn save_person(
    State(state): State<AppState>,
    cs: CsMember,
    Path((contact, person)): Path<(ContactId, ContactPersonId)>,
    Form(form): Form<PersonForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (card, _) = lock_person(&mut tx, cs.community.id, contact, person).await?;
    let checked = match checked_person(&form) {
        Ok(checked) => checked,
        Err(errors) => {
            drop(tx);
            let page = PersonPage {
                layout: Layout::cs(&cs, Section::Contacts),
                contact,
                card_name: card.name,
                person,
                person_form: form,
                errors,
            };
            return render(&page, true);
        }
    };
    sqlx::query!(
        "update contact_people
         set first_name = $2, last_name = $3, job_title = $4, email = $5::text::citext,
             phone_numbers = $6
         where id = $1",
        person as ContactPersonId,
        checked.first_name,
        checked.last_name,
        checked.job_title,
        checked.email,
        &checked.phone_numbers
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_change(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        contact,
        &card.name,
        "person_edited",
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/contacts/{contact}")).into_response())
}

/// `GET /contacts/{contact_id}/people/{person_id}/remove`.
pub(crate) async fn remove_person_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path((contact, person)): Path<(ContactId, ContactPersonId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (card, found) = lock_person(&mut tx, cs.community.id, contact, person).await?;
    drop(tx);
    let page = ConfirmPage {
        layout: Layout::cs(&cs, Section::Contacts),
        heading: format!("Retirer {} de la fiche {} ?", found.name(), card.name),
        effect: "Ses coordonnées seront effacées du carnet.".to_owned(),
        action: format!("/contacts/{contact}/people/{person}/remove"),
        button: "Retirer cette personne",
        back: format!("/contacts/{contact}"),
    };
    render(&page, false)
}

/// `POST /contacts/{contact_id}/people/{person_id}/remove`.
pub(crate) async fn remove_person(
    State(state): State<AppState>,
    cs: CsMember,
    Path((contact, person)): Path<(ContactId, ContactPersonId)>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (card, _) = lock_person(&mut tx, cs.community.id, contact, person).await?;
    sqlx::query!(
        "delete from contact_people where id = $1",
        person as ContactPersonId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_change(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        contact,
        &card.name,
        "person_removed",
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to(&format!("/contacts/{contact}")).into_response())
}

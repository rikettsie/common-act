//! The contact book (0056): the CS keeps the community's contacts
//! (partners, providers…), searches them, and names those involved in a
//! subject. Members see only the name and role of a subject's contacts.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Paul is on the CS; Alice is an owner; the Syndic has a contact.
struct Building {
    app: Router,
    community: support::Community,
    paul: Uuid,
    alice: Uuid,
    syndic: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let syndic = support::syndic(db, community.id, "gestion@cabinet.test").await;
    Building {
        app: app(db),
        community,
        paul,
        alice,
        syndic,
    }
}

impl Building {
    async fn get(&self, db: &PgPool, member: Uuid, path: &str) -> Reply {
        get(&self.app, "demo", path, Some(&sign_in(db, member).await)).await
    }

    async fn post(&self, db: &PgPool, member: Uuid, path: &str, form: &[(&str, &str)]) -> Reply {
        post_form(&self.app, "demo", path, &sign_in(db, member).await, form).await
    }

    /// Adds a contact as the CS and returns its id.
    async fn add_contact(&self, db: &PgPool, name: &str, role: &str) -> Uuid {
        let reply = self
            .post(
                db,
                self.paul,
                "/contacts/new",
                &[("name", name), ("role", role), ("description", "")],
            )
            .await;
        assert!(reply.status.is_redirection(), "{}", reply.body);
        sqlx::query_scalar("select id from contacts where name = $1")
            .bind(name)
            .fetch_one(db)
            .await
            .unwrap()
    }

    async fn add_person(&self, db: &PgPool, contact: Uuid, form: &[(&str, &str)]) -> Reply {
        self.post(db, self.paul, &format!("/contacts/{contact}/people"), form)
            .await
    }
}

const BRUNETEAU: [(&str, &str); 5] = [
    ("first_name", "Claire"),
    ("last_name", "Bruneteau"),
    ("job_title", "Cheffe de projet"),
    ("email", "c.bruneteau@soliha.example"),
    ("phone_numbers", "0612345678"),
];

#[sqlx::test]
async fn the_cs_adds_a_contact_and_its_people(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    let reply = building.add_person(&db, soliha, &BRUNETEAU).await;
    assert!(reply.status.is_redirection(), "{}", reply.body);

    let book = building.get(&db, building.paul, "/contacts").await;
    assert_eq!(book.status, StatusCode::OK);
    assert!(book.body.contains("SOLiHA Paris"), "{}", book.body);
    assert!(book.body.contains("Accompagnement OAHD"));
    assert!(book.body.contains("Claire Bruneteau"));
    assert!(book.body.contains("mailto:c.bruneteau@soliha.example"));
    assert!(
        book.body.contains("tel:+33612345678"),
        "numbers in international form"
    );
}

#[sqlx::test]
async fn a_contact_needs_a_name_and_a_role(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .post(
            &db,
            building.paul,
            "/contacts/new",
            &[("name", " "), ("role", "Serrurier")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let reply = building
        .post(
            &db,
            building.paul,
            "/contacts/new",
            &[("name", "Serrurerie Dupont"), ("role", "")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test]
async fn a_person_needs_a_name_and_valid_details(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    for form in [
        vec![("first_name", ""), ("last_name", "Bruneteau")],
        vec![
            ("first_name", "Claire"),
            ("last_name", "Bruneteau"),
            ("email", "pas-une-adresse"),
        ],
        vec![
            ("first_name", "Claire"),
            ("last_name", "Bruneteau"),
            ("phone_numbers", "appelez-moi"),
        ],
    ] {
        let reply = building.add_person(&db, soliha, &form).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{form:?}");
    }
}

#[sqlx::test]
async fn the_cs_edits_a_contact_and_a_person_and_removes_a_person(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    building.add_person(&db, soliha, &BRUNETEAU).await;
    let person: Uuid = sqlx::query_scalar("select id from contact_people")
        .fetch_one(&db)
        .await
        .unwrap();

    building
        .post(
            &db,
            building.paul,
            &format!("/contacts/{soliha}"),
            &[
                ("name", "SOLiHA Paris"),
                ("role", "Accompagnement OAHD et DPE"),
                ("description", ""),
            ],
        )
        .await;
    building
        .post(
            &db,
            building.paul,
            &format!("/contacts/{soliha}/people/{person}"),
            &[
                ("first_name", "Claire"),
                ("last_name", "Bruneteau"),
                ("job_title", "Directrice"),
            ],
        )
        .await;
    let book = building.get(&db, building.paul, "/contacts").await;
    assert!(
        book.body.contains("Accompagnement OAHD et DPE"),
        "{}",
        book.body
    );
    assert!(book.body.contains("Directrice"));

    let confirm = building
        .get(
            &db,
            building.paul,
            &format!("/contacts/{soliha}/people/{person}/remove"),
        )
        .await;
    assert!(
        confirm.body.contains("Claire Bruneteau"),
        "a confirmation page first"
    );
    building
        .post(
            &db,
            building.paul,
            &format!("/contacts/{soliha}/people/{person}/remove"),
            &[],
        )
        .await;
    let people: i64 = sqlx::query_scalar("select count(*) from contact_people")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(people, 0);
}

#[sqlx::test]
async fn members_and_the_syndic_have_no_contact_book(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    for member in [building.alice, building.syndic] {
        assert_eq!(
            building.get(&db, member, "/contacts").await.status,
            StatusCode::FORBIDDEN
        );
        let reply = building
            .post(
                &db,
                member,
                "/contacts/new",
                &[("name", "X"), ("role", "Y")],
            )
            .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        let reply = building
            .post(
                &db,
                member,
                &format!("/contacts/{soliha}/people"),
                &BRUNETEAU,
            )
            .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }
    let menu = building.get(&db, building.alice, "/subjects").await;
    assert!(!menu.body.contains(r#"href="/contacts""#));
    let cs_menu = building.get(&db, building.paul, "/subjects").await;
    assert!(cs_menu.body.contains(r#"href="/contacts""#));
}

#[sqlx::test]
async fn the_book_is_searched_by_name_role_person_email_even_with_a_typo(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    building.add_person(&db, soliha, &BRUNETEAU).await;
    building
        .add_contact(&db, "Serrurerie Dupont", "Serrurier")
        .await;

    for (query, found) in [
        ("serrurier", "Serrurerie Dupont"),
        ("bruneteau", "SOLiHA Paris"),
        ("soliha.example", "SOLiHA Paris"),
        ("serurier", "Serrurerie Dupont"),
        ("accompagnement", "SOLiHA Paris"),
    ] {
        let page = building
            .get(&db, building.paul, &format!("/contacts?q={query}"))
            .await;
        assert!(
            page.body.contains(found),
            "{query} finds {found}: {}",
            page.body
        );
    }
    let page = building
        .get(&db, building.paul, "/contacts?q=serrurier")
        .await;
    assert!(!page.body.contains("SOLiHA Paris"), "only what matches");
}

#[sqlx::test]
async fn the_book_shows_the_syndic_s_contacts_read_only(db: PgPool) {
    let building = building(&db).await;
    let book = building.get(&db, building.paul, "/contacts").await;
    assert!(book.body.contains("gestion@cabinet.test"), "{}", book.body);
    assert!(
        book.body.contains(r#"href="/settings""#),
        "managed in the settings"
    );
}

#[sqlx::test]
async fn an_archived_contact_leaves_the_book_but_stays_on_its_subjects(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    let subject = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Règlement",
        1,
        true,
    )
    .await;
    building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &soliha.to_string())],
        )
        .await;

    let confirm = building
        .get(&db, building.paul, &format!("/contacts/{soliha}/archive"))
        .await;
    assert!(
        confirm.body.contains("SOLiHA Paris"),
        "a confirmation page first"
    );
    building
        .post(
            &db,
            building.paul,
            &format!("/contacts/{soliha}/archive"),
            &[],
        )
        .await;

    let book = building.get(&db, building.paul, "/contacts").await;
    assert!(!book.body.contains("SOLiHA Paris"), "{}", book.body);
    let page = building
        .get(&db, building.alice, &format!("/subjects/{subject}"))
        .await;
    assert!(page.body.contains("SOLiHA Paris"));
    assert!(page.body.contains("ancien contact"));
}

#[sqlx::test]
async fn the_cs_attaches_and_detaches_contacts_on_a_subject(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    building.add_contact(&db, "Étude Martin", "Notaire").await;
    let subject = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Règlement",
        1,
        true,
    )
    .await;

    let before = building
        .get(&db, building.paul, &format!("/subjects/{subject}"))
        .await;
    assert!(
        before.body.contains("<select"),
        "the CS picks from the book"
    );
    assert!(before.body.contains("SOLiHA Paris — Accompagnement OAHD"));
    assert!(before.body.contains(r#"href="/contacts/new""#));

    let attach = building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &soliha.to_string())],
        )
        .await;
    assert!(attach.status.is_redirection(), "{}", attach.body);
    let cs_page = building
        .get(&db, building.paul, &format!("/subjects/{subject}"))
        .await;
    assert!(
        cs_page
            .body
            .contains(&format!(r#"href="/contacts/{soliha}""#)),
        "{}",
        cs_page.body
    );
    assert!(
        cs_page.body.contains("Intervenant ajouté : SOLiHA Paris"),
        "history"
    );

    let member_page = building
        .get(&db, building.alice, &format!("/subjects/{subject}"))
        .await;
    assert!(member_page.body.contains("SOLiHA Paris"));
    assert!(member_page.body.contains("Accompagnement OAHD"));
    assert!(
        !member_page.body.contains("/contacts/"),
        "no link for a member"
    );
    assert!(!member_page.body.contains("<select name=\"contact_id\""));

    building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts/{soliha}/detach"),
            &[],
        )
        .await;
    let linked: i64 = sqlx::query_scalar("select count(*) from subject_contacts")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(linked, 0);
}

#[sqlx::test]
async fn a_member_cannot_attach_a_contact(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    let subject = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Règlement",
        1,
        true,
    )
    .await;
    let reply = building
        .post(
            &db,
            building.alice,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &soliha.to_string())],
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn a_contact_of_another_community_cannot_be_attached(db: PgPool) {
    let building = building(&db).await;
    let other = support::community(&db, "autre").await;
    let foreign: Uuid = sqlx::query_scalar(
        "insert into contacts (community_id, name, role) values ($1, 'Ailleurs', 'Autre') returning id",
    )
    .bind(other.id)
    .fetch_one(&db)
    .await
    .unwrap();
    let subject = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Règlement",
        1,
        true,
    )
    .await;
    let reply = building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &foreign.to_string())],
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn the_history_names_contacts_but_never_a_person_s_details(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    building.add_person(&db, soliha, &BRUNETEAU).await;
    let data: Vec<serde_json::Value> = sqlx::query_scalar(
        "select data from community_events where kind = 'contact_changed' order by id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(data.len(), 2);
    let text = serde_json::Value::Array(data).to_string();
    assert!(text.contains("SOLiHA Paris"));
    for hidden in ["Bruneteau", "soliha.example", "612345678"] {
        assert!(!text.contains(hidden), "{hidden} in the history: {text}");
    }
    let history = building.get(&db, building.paul, "/history").await;
    assert!(
        history
            .body
            .contains("Personne ajoutée à la fiche SOLiHA Paris"),
        "{}",
        history.body
    );
}

#[sqlx::test]
async fn nobody_is_emailed_and_the_privacy_notice_mentions_the_book(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    building.add_person(&db, soliha, &BRUNETEAU).await;
    assert!(send_queued_emails(&db).await.is_empty());
    let notice = building.get(&db, building.alice, "/privacy").await;
    assert!(
        notice.body.contains("Contacts de la copropriété"),
        "{}",
        notice.body
    );
}

#[sqlx::test]
async fn an_archived_card_can_no_longer_be_edited_or_attached(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    building
        .post(
            &db,
            building.paul,
            &format!("/contacts/{soliha}/archive"),
            &[],
        )
        .await;
    assert_eq!(
        building
            .get(&db, building.paul, &format!("/contacts/{soliha}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let subject = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Règlement",
        1,
        true,
    )
    .await;
    let page = building
        .get(&db, building.paul, &format!("/subjects/{subject}"))
        .await;
    assert!(
        !page.body.contains("SOLiHA Paris — Accompagnement OAHD"),
        "not offered"
    );
    let reply = building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &soliha.to_string())],
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn a_card_holds_at_most_twenty_people(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    for index in 0..20 {
        let last = format!("Personne{index}");
        let reply = building
            .add_person(&db, soliha, &[("first_name", "Une"), ("last_name", &last)])
            .await;
        assert!(reply.status.is_redirection(), "{index}: {}", reply.body);
    }
    let reply = building
        .add_person(
            &db,
            soliha,
            &[("first_name", "Une"), ("last_name", "De trop")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("20 personnes"));
}

#[sqlx::test]
async fn a_search_too_long_is_refused(db: PgPool) {
    let building = building(&db).await;
    let long = "a".repeat(201);
    let page = building
        .get(&db, building.paul, &format!("/contacts?q={long}"))
        .await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test]
async fn a_private_subject_shows_its_contacts_only_to_those_who_see_it(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    let bob = support::owner(&db, building.community.id, "bob@example.test").await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Litige",
        &[],
        true,
    )
    .await;
    let reply = building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &soliha.to_string())],
        )
        .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    let author = building
        .get(&db, building.alice, &format!("/subjects/{subject}"))
        .await;
    assert!(author.body.contains("SOLiHA Paris"));
    let outsider = building
        .get(&db, bob, &format!("/subjects/{subject}"))
        .await;
    assert_eq!(outsider.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn a_member_cannot_detach_a_contact(db: PgPool) {
    let building = building(&db).await;
    let soliha = building
        .add_contact(&db, "SOLiHA Paris", "Accompagnement OAHD")
        .await;
    let subject = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Règlement",
        1,
        true,
    )
    .await;
    building
        .post(
            &db,
            building.paul,
            &format!("/subjects/{subject}/contacts"),
            &[("contact_id", &soliha.to_string())],
        )
        .await;
    let reply = building
        .post(
            &db,
            building.alice,
            &format!("/subjects/{subject}/contacts/{soliha}/detach"),
            &[],
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let linked: i64 = sqlx::query_scalar("select count(*) from subject_contacts")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(linked, 1);
}

#[sqlx::test]
async fn a_paused_community_refuses_changes_to_the_book(db: PgPool) {
    let building = building(&db).await;
    sqlx::query("update communities set suspended_at = now()")
        .execute(&db)
        .await
        .unwrap();
    let reply = building
        .post(
            &db,
            building.paul,
            "/contacts/new",
            &[("name", "SOLiHA Paris"), ("role", "OAHD")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    let book = building.get(&db, building.paul, "/contacts").await;
    assert_eq!(book.status, StatusCode::OK, "it can still be read");
}

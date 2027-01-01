//! Decisions taken outside the application (0053): a CS member records a
//! decision made by a general assembly, an agreement or a contract, on an
//! open subject or as a new one. The register shows it with the label
//! « Hors application » and its source, without voting figures.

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

/// Bob is on the CS; Alice is an owner and proposed « Canalisations »,
/// which is open.
struct Building {
    community: support::Community,
    app: Router,
    alice: Uuid,
    bob: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    let subject = support::public_subject(db, community.id, alice, "Canalisations", 30, true).await;
    Building {
        app: app(db),
        community,
        alice,
        bob,
        subject,
    }
}

const AGREEMENT: [(&str, &str); 3] = [
    ("decided_on", "2024-10-03"),
    ("source", "Convention signée avec les riverains"),
    ("outcome", "adopted"),
];

impl Building {
    async fn record(&self, db: &PgPool, member: Uuid, form: &[(&str, &str)]) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/subjects/{}/outside-decision", self.subject),
            &sign_in(db, member).await,
            form,
        )
        .await
    }

    async fn create(&self, db: &PgPool, form: &[(&str, &str)]) -> Reply {
        post_form(
            &self.app,
            "demo",
            "/decisions/new",
            &sign_in(db, self.bob).await,
            form,
        )
        .await
    }

    async fn page(&self, db: &PgPool, path: &str, member: Uuid) -> Reply {
        get(&self.app, "demo", path, Some(&sign_in(db, member).await)).await
    }
}

async fn subject_state(db: &PgPool, subject: Uuid) -> (String, Option<String>) {
    sqlx::query_as("select status::text, decision_outcome::text from subjects where id = $1")
        .bind(subject)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn a_cs_member_records_a_decision_on_an_open_subject(db: PgPool) {
    let building = building(&db).await;
    let reply = building.record(&db, building.bob, &AGREEMENT).await;
    assert_eq!(
        reply.location.as_deref(),
        Some(format!("/subjects/{}", building.subject).as_str()),
        "{}",
        reply.body
    );
    assert_eq!(
        subject_state(&db, building.subject).await,
        ("decided".to_owned(), Some("adopted".to_owned()))
    );
    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(page.body.contains("Hors application"), "{}", page.body);
    assert!(page.body.contains("Convention signée avec les riverains"));
    assert!(page.body.contains("03/10/2024"));
}

#[sqlx::test]
async fn the_subject_page_offers_it_to_the_cs_only(db: PgPool) {
    let building = building(&db).await;
    let link = format!("/subjects/{}/outside-decision", building.subject);
    let for_cs = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.bob,
        )
        .await;
    assert!(for_cs.body.contains(&link));
    let for_owner = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(!for_owner.body.contains(&link));
}

#[sqlx::test]
async fn an_owner_outside_the_cs_cannot_record_one(db: PgPool) {
    let building = building(&db).await;
    let reply = building.record(&db, building.alice, &AGREEMENT).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let creation = post_form(
        &building.app,
        "demo",
        "/decisions/new",
        &sign_in(&db, building.alice).await,
        &AGREEMENT,
    )
    .await;
    assert_eq!(creation.status, StatusCode::FORBIDDEN);
    assert_eq!(subject_state(&db, building.subject).await.0, "open");
}

#[sqlx::test]
async fn a_subject_with_a_poll_under_way_is_refused(db: PgPool) {
    let building = building(&db).await;
    support::poll(&db, building.community.id, building.subject, building.alice)
        .await
        .unwrap();
    let reply = building.record(&db, building.bob, &AGREEMENT).await;
    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.body);
    assert_eq!(subject_state(&db, building.subject).await.0, "open");
}

#[sqlx::test]
async fn a_future_date_an_empty_source_or_an_unknown_outcome_are_refused(db: PgPool) {
    let building = building(&db).await;
    for form in [
        [
            ("decided_on", "2999-01-01"),
            ("source", "AG"),
            ("outcome", "adopted"),
        ],
        [
            ("decided_on", "2024-10-03"),
            ("source", "  "),
            ("outcome", "adopted"),
        ],
        [
            ("decided_on", "pas une date"),
            ("source", "AG"),
            ("outcome", "adopted"),
        ],
        [
            ("decided_on", "1899-12-31"),
            ("source", "AG"),
            ("outcome", "adopted"),
        ],
    ] {
        let reply = building.record(&db, building.bob, &form).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{form:?}");
    }
    let unknown = building
        .record(
            &db,
            building.bob,
            &[
                ("decided_on", "2024-10-03"),
                ("source", "AG"),
                ("outcome", "peut-être"),
            ],
        )
        .await;
    assert!(unknown.status.is_client_error());
    assert_eq!(subject_state(&db, building.subject).await.0, "open");
}

#[sqlx::test]
async fn a_cs_member_records_a_decision_as_a_new_subject(db: PgPool) {
    let building = building(&db).await;
    let form = [
        ("title", "Accompagnement par SOLiHA Paris"),
        (
            "description",
            "Mission d'accompagnement pour la réfection de l'immeuble.",
        ),
        ("decided_on", "2025-06-12"),
        ("source", "Assemblée générale du 12/06/2025"),
        ("outcome", "adopted"),
    ];
    let reply = building.create(&db, &form).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let (id, status, visibility, created_on): (Uuid, String, String, String) = sqlx::query_as(
        "select id, status::text, visibility::text,
                to_char(created_at at time zone 'Europe/Paris', 'YYYY-MM-DD')
         from subjects where title = 'Accompagnement par SOLiHA Paris'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(reply.location, Some(format!("/subjects/{id}")));
    assert_eq!(
        (status.as_str(), visibility.as_str()),
        ("decided", "public")
    );
    assert_eq!(
        created_on, "2025-06-12",
        "the subject dates from the decision"
    );
    assert!(
        send_queued_emails(&db).await.is_empty(),
        "recording a decision emails nobody"
    );
}

#[sqlx::test]
async fn the_register_shows_it_with_its_source_and_without_votes(db: PgPool) {
    let building = building(&db).await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let register = building
        .page(&db, "/decisions?period=all", building.alice)
        .await;
    assert!(register.body.contains("Canalisations"), "{}", register.body);
    assert!(register.body.contains("Hors application"));
    assert!(
        register
            .body
            .contains("Convention signée avec les riverains")
    );
    assert!(register.body.contains("03/10/2024"));
    let csv = building
        .page(&db, "/decisions.csv?period=all", building.alice)
        .await;
    assert!(csv.body.contains("Source"), "{}", csv.body);
    assert!(csv.body.contains("Convention signée avec les riverains"));
}

#[sqlx::test]
async fn the_register_filters_it_by_period_and_outcome(db: PgPool) {
    let building = building(&db).await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let year = building
        .page(&db, "/decisions?period=2024", building.alice)
        .await;
    assert!(year.body.contains("Canalisations"), "{}", year.body);
    let other_year = building
        .page(&db, "/decisions?period=2025", building.alice)
        .await;
    assert!(!other_year.body.contains("Canalisations"));
    let rejected = building
        .page(
            &db,
            "/decisions?period=all&outcome=rejected",
            building.alice,
        )
        .await;
    assert!(!rejected.body.contains("Canalisations"));
}

#[sqlx::test]
async fn an_adopted_outside_decision_can_be_handed_to_the_syndic(db: PgPool) {
    let building = building(&db).await;
    support::syndic(&db, building.community.id, "gestion@cabinet.test").await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/subjects/{}/handoff", building.subject),
        &sign_in(&db, building.bob).await,
        &[("request", "Entretenir la canalisation commune.")],
    )
    .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    let sent = send_queued_emails(&db).await;
    let email = sent
        .iter()
        .find(|email| email.to.email.to_string() == "gestion@cabinet.test")
        .expect("the Syndic is emailed");
    assert!(
        email.text.contains("Convention signée avec les riverains"),
        "{}",
        email.text
    );
    assert!(email.text.contains("03/10/2024"));
    assert!(
        !email.text.contains("tantièmes"),
        "no voting figures: {}",
        email.text
    );
}

#[sqlx::test]
async fn the_history_names_who_recorded_it_and_its_source(db: PgPool) {
    let building = building(&db).await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(
        page.body
            .contains("Décision prise hors application consignée"),
        "{}",
        page.body
    );
}

#[sqlx::test]
async fn its_documents_go_with_a_comment_of_the_cs_member(db: PgPool) {
    let building = building(&db).await;
    let boundary = "outside-boundary-3c9a";
    let mut body = Vec::new();
    for (name, value) in AGREEMENT {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"convention.pdf\"\r\n\
             Content-Type: application/pdf\r\n\r\n%PDF-1.4 convention\r\n--{boundary}--\r\n"
        )
        .as_bytes(),
    );
    let reply = support::web::send(
        &building.app,
        "POST",
        "demo",
        &format!("/subjects/{}/outside-decision", building.subject),
        Some(&sign_in(&db, building.bob).await),
        Some((&format!("multipart/form-data; boundary={boundary}"), body)),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let (author, name): (Uuid, String) = sqlx::query_as(
        "select c.author_membership_id, f.original_name
         from stored_files f join comments c on c.id = f.comment_id
         where f.subject_id = $1",
    )
    .bind(building.subject)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((author, name.as_str()), (building.bob, "convention.pdf"));
}

async fn completion_of(db: &PgPool, subject: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "select done_on::text from outside_decision_completions where subject_id = $1",
    )
    .bind(subject)
    .fetch_optional(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn a_completion_date_may_be_given_when_recording(db: PgPool) {
    let building = building(&db).await;
    let mut form = AGREEMENT.to_vec();
    form.push(("done_on", "2025-12-18"));
    let reply = building.record(&db, building.bob, &form).await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    assert_eq!(
        completion_of(&db, building.subject).await.as_deref(),
        Some("2025-12-18")
    );
    let register = building
        .page(&db, "/decisions?period=all", building.alice)
        .await;
    assert!(
        register.body.contains("Réalisée le 18/12/2025"),
        "{}",
        register.body
    );
    let csv = building
        .page(&db, "/decisions.csv?period=all", building.alice)
        .await;
    assert!(csv.body.contains("18/12/2025"));
    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.bob,
        )
        .await;
    assert!(page.body.contains("Réalisée le 18/12/2025"));
    assert!(
        !page.body.contains("/handoff\""),
        "a decision carried out is not handed to the Syndic"
    );
}

#[sqlx::test]
async fn a_completion_before_the_decision_or_on_a_rejection_is_refused(db: PgPool) {
    let building = building(&db).await;
    let mut early = AGREEMENT.to_vec();
    early.push(("done_on", "2024-01-01"));
    let reply = building.record(&db, building.bob, &early).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let rejected = [
        ("decided_on", "2024-10-03"),
        ("source", "AG"),
        ("outcome", "rejected"),
        ("done_on", "2025-01-01"),
    ];
    let reply = building.record(&db, building.bob, &rejected).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(subject_state(&db, building.subject).await.0, "open");
}

#[sqlx::test]
async fn the_cs_indicates_the_completion_later(db: PgPool) {
    let building = building(&db).await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let link = format!("/subjects/{}/outside-decision/done", building.subject);
    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.bob,
        )
        .await;
    assert!(page.body.contains(&link), "{}", page.body);

    let by_owner = post_form(
        &building.app,
        "demo",
        &link,
        &sign_in(&db, building.alice).await,
        &[("done_on", "2025-12-18")],
    )
    .await;
    assert_eq!(by_owner.status, StatusCode::FORBIDDEN);

    let reply = post_form(
        &building.app,
        "demo",
        &link,
        &sign_in(&db, building.bob).await,
        &[("done_on", "2025-12-18")],
    )
    .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    assert_eq!(
        completion_of(&db, building.subject).await.as_deref(),
        Some("2025-12-18")
    );
    let again = post_form(
        &building.app,
        "demo",
        &link,
        &sign_in(&db, building.bob).await,
        &[("done_on", "2025-12-19")],
    )
    .await;
    assert_eq!(again.status, StatusCode::CONFLICT, "recorded once");
    let history = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(history.body.contains("Réalisation consignée"));
}

#[sqlx::test]
async fn a_decision_handed_to_the_syndic_is_not_completed_here(db: PgPool) {
    let building = building(&db).await;
    support::syndic(&db, building.community.id, "gestion@cabinet.test").await;
    building.record(&db, building.bob, &AGREEMENT).await;
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{}/handoff", building.subject),
        &sign_in(&db, building.bob).await,
        &[("request", "Entretenir la canalisation commune.")],
    )
    .await;
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/subjects/{}/outside-decision/done", building.subject),
        &sign_in(&db, building.bob).await,
        &[("done_on", "2025-12-18")],
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::CONFLICT,
        "the Syndic reports it done"
    );
}

async fn record_past_handoff(
    building: &Building,
    db: &PgPool,
    member: Uuid,
    form: &[(&str, &str)],
) -> Reply {
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{}/handoff/past", building.subject),
        &sign_in(db, member).await,
        form,
    )
    .await
}

#[sqlx::test]
async fn a_handoff_already_made_is_recorded_with_its_dates_and_no_email(db: PgPool) {
    let building = building(&db).await;
    support::syndic(&db, building.community.id, "gestion@cabinet.test").await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.bob,
        )
        .await;
    assert!(
        page.body
            .contains(&format!("/subjects/{}/handoff/past", building.subject))
    );

    let reply = record_past_handoff(
        &building,
        &db,
        building.bob,
        &[
            ("handed_on", "2024-11-05"),
            ("request", "Entretenir la canalisation commune."),
            ("acknowledged_on", "2024-11-20"),
            ("done_on", "2025-12-18"),
        ],
    )
    .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    assert_eq!(subject_state(&db, building.subject).await.0, "done");
    assert!(
        send_queued_emails(&db).await.is_empty(),
        "the Syndic is not emailed"
    );

    let register = building
        .page(&db, "/decisions?period=all", building.alice)
        .await;
    assert!(
        register.body.contains("Transmise au Syndic le 05/11/2024, prise en compte le 20/11/2024, réalisée le 18/12/2025"),
        "{}",
        register.body
    );
    let subject = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(
        subject.body.contains("05/11/2024"),
        "the progress shows the real dates"
    );
    assert!(
        subject
            .body
            .contains("Transmission consignée, faite hors application")
    );
}

#[sqlx::test]
async fn a_past_handoff_may_stop_at_its_transmission(db: PgPool) {
    let building = building(&db).await;
    building.record(&db, building.bob, &AGREEMENT).await;
    let reply = record_past_handoff(
        &building,
        &db,
        building.bob,
        &[("handed_on", "2024-11-05"), ("request", "Entretenir.")],
    )
    .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    assert_eq!(
        subject_state(&db, building.subject).await.0,
        "handed_to_syndic"
    );
}

#[sqlx::test]
async fn a_past_handoff_needs_ordered_dates_a_request_and_the_cs(db: PgPool) {
    let building = building(&db).await;
    building.record(&db, building.bob, &AGREEMENT).await;
    for form in [
        vec![("handed_on", "2024-01-01"), ("request", "Entretenir.")],
        vec![("handed_on", "2024-11-05"), ("request", "  ")],
        vec![
            ("handed_on", "2024-11-05"),
            ("request", "Entretenir."),
            ("acknowledged_on", "2024-11-01"),
        ],
        vec![
            ("handed_on", "2024-11-05"),
            ("request", "Entretenir."),
            ("acknowledged_on", "2024-11-20"),
            ("done_on", "2024-11-10"),
        ],
        vec![("handed_on", "2999-01-01"), ("request", "Entretenir.")],
    ] {
        let reply = record_past_handoff(&building, &db, building.bob, &form).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{form:?}");
    }
    let by_owner = record_past_handoff(
        &building,
        &db,
        building.alice,
        &[("handed_on", "2024-11-05"), ("request", "Entretenir.")],
    )
    .await;
    assert_eq!(by_owner.status, StatusCode::FORBIDDEN);
    assert_eq!(subject_state(&db, building.subject).await.0, "decided");
}

#[sqlx::test]
async fn a_decision_carried_out_without_the_syndic_gets_no_past_handoff(db: PgPool) {
    let building = building(&db).await;
    let mut form = AGREEMENT.to_vec();
    form.push(("done_on", "2025-12-18"));
    building.record(&db, building.bob, &form).await;
    let reply = record_past_handoff(
        &building,
        &db,
        building.bob,
        &[("handed_on", "2024-11-05"), ("request", "Entretenir.")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
}

#[sqlx::test]
async fn a_decision_carried_out_without_the_syndic_reads_as_done(db: PgPool) {
    let building = building(&db).await;
    let mut form = AGREEMENT.to_vec();
    form.push(("done_on", "2025-12-18"));
    building.record(&db, building.bob, &form).await;

    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(
        page.body
            .contains(r#"<span class="badge done">Réalisé</span>"#),
        "{}",
        page.body
    );
    assert!(!page.body.contains("Décidé : adopté"));
    assert!(
        !page.body.contains("Transmis au Syndic"),
        "no Syndic step for work done without them"
    );
    let list = building
        .page(&db, "/subjects?status=all", building.alice)
        .await;
    assert!(list.body.contains("Réalisé"), "{}", list.body);
}

#[sqlx::test]
async fn the_syndic_s_email_spells_out_the_description_s_links(db: PgPool) {
    let building = building(&db).await;
    support::syndic(&db, building.community.id, "gestion@cabinet.test").await;
    building
        .create(
            &db,
            &[
                ("title", "Entretien du local"),
                (
                    "description",
                    "Selon [le devis](https://example.org/devis) :\n- nettoyer ;\n- **repeindre**.",
                ),
                ("decided_on", "2025-06-12"),
                ("source", "AG du 12/06/2025"),
                ("outcome", "adopted"),
            ],
        )
        .await;
    let subject: Uuid =
        sqlx::query_scalar("select id from subjects where title = 'Entretien du local'")
            .fetch_one(&db)
            .await
            .unwrap();
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/handoff"),
        &sign_in(&db, building.bob).await,
        &[("request", "Faire le nécessaire.")],
    )
    .await;
    let sent = send_queued_emails(&db).await;
    let email = sent
        .iter()
        .find(|email| email.to.email.to_string() == "gestion@cabinet.test")
        .expect("the Syndic is emailed");
    assert!(
        email.text.contains("le devis (https://example.org/devis)"),
        "{}",
        email.text
    );
    assert!(email.text.contains("- repeindre."), "{}", email.text);
    assert!(
        !email.text.contains("**"),
        "no Markdown left: {}",
        email.text
    );
}

#[sqlx::test]
async fn the_source_reads_as_typed_and_a_completion_needs_no_suffix(db: PgPool) {
    let building = building(&db).await;
    let mut form = AGREEMENT.to_vec();
    form.push(("done_on", "2025-12-18"));
    building.record(&db, building.bob, &form).await;
    let register = building
        .page(&db, "/decisions?period=all", building.alice)
        .await;
    assert!(
        register
            .body
            .contains("Source : Convention signée avec les riverains</p>"),
        "no period added after the source: {}",
        register.body
    );
    assert!(register.body.contains("<p>Réalisée le 18/12/2025.</p>"));
    assert!(!register.body.contains("sans passer par le Syndic"));
    let page = building
        .page(
            &db,
            &format!("/subjects/{}", building.subject),
            building.alice,
        )
        .await;
    assert!(
        page.body
            .contains("<p>Source : Convention signée avec les riverains</p>")
    );
}

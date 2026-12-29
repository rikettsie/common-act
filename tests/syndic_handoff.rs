//! Handing a decision to the Syndic (0032): a CS member hands an adopted
//! decision over with a precise request; the Syndic acknowledges it, then
//! reports it done, from personal links that need no sign-in; the CS may
//! record either step for them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Alice wrote « Interphone », adopted and certified; Bob is the CS; Dan
/// is a plain owner; the Syndic has one contact.
struct Building {
    alice: Uuid,
    bob: Uuid,
    dan: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool, with_syndic: bool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    if with_syndic {
        support::syndic(db, community.id, "gestion@cabinet.test").await;
    }
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    decide(db, subject, "adopted").await;
    Building {
        alice,
        bob,
        dan,
        subject,
    }
}

async fn decide(db: &PgPool, subject: Uuid, outcome: &str) {
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = $2::decision_outcome,
                             closed_at = now()
         where id = $1",
    )
    .bind(subject)
    .bind(outcome)
    .execute(db)
    .await
    .unwrap();
}

impl Building {
    async fn post(&self, db: &PgPool, member: Uuid, action: &str, form: &[(&str, &str)]) -> Reply {
        let cookie = sign_in(db, member).await;
        post_form(
            &app(db),
            "demo",
            &format!("/subjects/{}/{action}", self.subject),
            &cookie,
            form,
        )
        .await
    }

    async fn hand_over(&self, db: &PgPool) -> Reply {
        self.post(
            db,
            self.bob,
            "handoff",
            &[(
                "request",
                "Faire intervenir un électricien sur l'interphone.",
            )],
        )
        .await
    }

    async fn status(&self, db: &PgPool) -> String {
        sqlx::query_scalar("select status::text from subjects where id = $1")
            .bind(self.subject)
            .fetch_one(db)
            .await
            .unwrap()
    }

    async fn page(&self, db: &PgPool, member: Uuid) -> String {
        let cookie = sign_in(db, member).await;
        get(
            &app(db),
            "demo",
            &format!("/subjects/{}", self.subject),
            Some(&cookie),
        )
        .await
        .body
    }
}

/// The Syndic's personal link path, from email 12.
fn syndic_link(text: &str) -> String {
    let start = text.find("/syndic/").expect("a Syndic link");
    text[start..start + "/syndic/".len() + 64].to_owned()
}

async fn syndic_post(db: &PgPool, path: &str, action: &str, comment: &str) -> Reply {
    support::web::send(
        &app(db),
        "POST",
        "demo",
        path,
        None,
        Some((
            "application/x-www-form-urlencoded",
            format!("action={action}&comment={}", urlencoding(comment)).into_bytes(),
        )),
    )
    .await
}

fn urlencoding(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[sqlx::test]
async fn a_cs_member_hands_an_adopted_decision_to_the_syndic(db: PgPool) {
    let building = building(&db, true).await;
    let reply = building.hand_over(&db).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(building.status(&db).await, "handed_to_syndic");
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    let email = &emails[0];
    assert_eq!(email.to.email.to_string(), "gestion@cabinet.test");
    assert_eq!(
        email.subject,
        "[demo] Décision des copropriétaires à exécuter : Interphone"
    );
    let reply_to: Vec<String> = email
        .reply_to
        .iter()
        .map(|to| to.email.to_string())
        .collect();
    assert_eq!(reply_to, ["bob@example.test"], "replies reach the CS");
    assert!(
        email
            .text
            .contains("Faire intervenir un électricien sur l'interphone.")
    );
    assert!(email.text.contains("Madame, Monsieur"));
    assert_eq!(
        email.text.matches("/syndic/").count(),
        2,
        "acknowledge and done"
    );
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains("Faire intervenir un électricien sur l&#39;interphone.")
    );
}

#[sqlx::test]
async fn only_the_cs_hands_over_and_only_an_adopted_decision_with_a_request(db: PgPool) {
    let building = building(&db, true).await;
    assert_eq!(
        building
            .post(&db, building.alice, "handoff", &[("request", "Réparer.")])
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let reply = building
        .post(&db, building.bob, "handoff", &[("request", "  ")])
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Indiquez ce que vous demandez au Syndic")
    );
    sqlx::query("update subjects set decision_outcome = 'rejected' where id = $1")
        .bind(building.subject)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        building.hand_over(&db).await.status,
        StatusCode::CONFLICT,
        "a rejected proposal stops at decided"
    );
}

#[sqlx::test]
async fn without_a_syndic_contact_nothing_can_be_handed_over(db: PgPool) {
    let building = building(&db, false).await;
    assert!(
        building
            .page(&db, building.bob)
            .await
            .contains("Ajoutez d'abord un contact du Syndic")
    );
    assert_eq!(building.hand_over(&db).await.status, StatusCode::CONFLICT);
    assert_eq!(building.status(&db).await, "decided");
}

#[sqlx::test]
async fn opening_the_syndic_link_shows_the_request_and_changes_nothing(db: PgPool) {
    let building = building(&db, true).await;
    building.hand_over(&db).await;
    let link = syndic_link(&send_queued_emails(&db).await[0].text);
    for _ in 0..3 {
        let page = get(&app(&db), "demo", &link, None).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("Faire intervenir un électricien"));
        assert!(page.body.contains("Accuser réception"));
        assert_eq!(page.set_cookie, None, "no session");
    }
    assert_eq!(building.status(&db).await, "handed_to_syndic");
}

#[sqlx::test]
async fn the_syndic_acknowledges_then_reports_the_work_done(db: PgPool) {
    let building = building(&db, true).await;
    building.hand_over(&db).await;
    let link = syndic_link(&send_queued_emails(&db).await[0].text);

    let reply = syndic_post(&db, &link, "acknowledge", "").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(building.status(&db).await, "acknowledged");
    let emails = send_queued_emails(&db).await;
    let mut to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    to.sort();
    assert_eq!(
        to,
        ["alice@example.test", "bob@example.test"],
        "author and CS"
    );
    assert_eq!(
        emails[0].subject,
        "Le Syndic a pris en charge : « Interphone »"
    );

    syndic_post(&db, &link, "done", "Électricien passé le 3 janvier.").await;
    assert_eq!(building.status(&db).await, "done");
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 3, "every member is told it is done");
    assert_eq!(
        emails[0].subject,
        "Le Syndic signale comme terminé : « Interphone »"
    );
    assert!(emails[0].text.contains("a laissé un commentaire"));
    assert!(
        !emails[0].text.contains("Électricien passé"),
        "the comment stays in the app"
    );
    let page = building.page(&db, building.dan).await;
    assert!(page.contains("Électricien passé le 3 janvier."));
    assert!(page.contains("Réalisé"));

    let again = get(&app(&db), "demo", &link, None).await;
    assert!(again.body.contains("Ce dossier est terminé"));
}

#[sqlx::test]
async fn reporting_done_at_once_also_acknowledges(db: PgPool) {
    let building = building(&db, true).await;
    building.hand_over(&db).await;
    let link = syndic_link(&send_queued_emails(&db).await[0].text);
    syndic_post(&db, &link, "done", "").await;
    let (acknowledged, done): (bool, bool) = sqlx::query_as(
        "select acknowledged_at is not null, done_at is not null from syndic_handoffs",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((acknowledged, done), (true, true));
}

#[sqlx::test]
async fn the_cs_records_the_syndics_answer_for_them(db: PgPool) {
    let building = building(&db, true).await;
    building.hand_over(&db).await;
    send_queued_emails(&db).await;
    assert_eq!(
        building
            .post(
                &db,
                building.dan,
                "syndic-status",
                &[("action", "acknowledge")]
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let reply = building
        .post(
            &db,
            building.bob,
            "syndic-status",
            &[("action", "acknowledge")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(building.status(&db).await, "acknowledged");
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains("Pris en compte par le Syndic, noté par le conseil syndical")
    );
}

#[sqlx::test]
async fn a_broken_or_unknown_syndic_link_is_no_longer_valid(db: PgPool) {
    building(&db, true).await;
    for path in [
        "/syndic/not-a-token",
        &format!("/syndic/{}", "ab".repeat(32)),
    ] {
        let page = get(&app(&db), "demo", path, None).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(
            page.body.contains("Ce lien n&#39;est plus valable"),
            "{path}"
        );
    }
}

#[sqlx::test]
async fn the_syndic_link_refuses_an_unknown_step_and_a_too_long_comment(db: PgPool) {
    let building = building(&db, true).await;
    building.hand_over(&db).await;
    let link = syndic_link(&send_queued_emails(&db).await[0].text);
    let unknown = syndic_post(&db, &link, "cancel", "").await;
    assert_eq!(unknown.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(unknown.body.contains("valeur inconnue"));
    let long = syndic_post(&db, &link, "acknowledge", &"a".repeat(10_001)).await;
    assert_eq!(long.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(long.body.contains("dépasse 10 000 caractères"));
    assert_eq!(
        building.status(&db).await,
        "handed_to_syndic",
        "nothing recorded"
    );
}

/// Contacts added in the settings used to stay `listed`, which the
/// handoff ignored: it said to add a contact although there was one.
#[sqlx::test]
async fn a_contact_added_in_the_settings_receives_the_handoff(db: PgPool) {
    let building = building(&db, false).await;
    let added = post_form(
        &app(&db),
        "demo",
        "/settings/syndic-contacts",
        &sign_in(&db, building.bob).await,
        &[
            ("first_name", "Service"),
            ("last_name", "Copropriété"),
            ("email", "gestion@cabinet.test"),
        ],
    )
    .await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let page = building.page(&db, building.bob).await;
    assert!(
        !page.contains("Ajoutez d'abord un contact du Syndic"),
        "{page}"
    );

    let reply = building.hand_over(&db).await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    assert_eq!(building.status(&db).await, "handed_to_syndic");
    let sent = send_queued_emails(&db).await;
    assert!(
        sent.iter()
            .any(|email| email.to.email.to_string() == "gestion@cabinet.test"),
        "the Syndic is emailed"
    );
}

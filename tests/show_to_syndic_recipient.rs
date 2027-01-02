//! Showing a subject to the Syndic, to the contacts ticked (all of them by
//! default), with the CS members in copy of one email.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Bob and Cleo are on the CS; the Syndic has three contacts.
struct Building {
    bob: Uuid,
    manager: Uuid,
    accountant: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    let cleo = support::owner(db, community.id, "cleo@example.test").await;
    support::cs_mandate(db, &community, cleo).await.unwrap();
    let manager = support::syndic(db, community.id, "gestionnaire@cabinet.test").await;
    let accountant = support::syndic(db, community.id, "comptable@cabinet.test").await;
    support::syndic(db, community.id, "directeur@cabinet.test").await;
    let subject =
        support::public_subject(db, community.id, alice, "Volets côté cour", 3, true).await;
    Building {
        bob,
        manager,
        accountant,
        subject,
    }
}

impl Building {
    /// Shows the subject with `recipients` ticked, as the form sends it.
    async fn show(&self, db: &PgPool, recipients: &[&str]) -> Reply {
        let mut form = vec![("message", "Pour information."), ("chose_recipients", "1")];
        form.extend(recipients.iter().map(|recipient| ("recipient", *recipient)));
        post_form(
            &app(db),
            "demo",
            &format!("/subjects/{}/show-to-syndic", self.subject),
            &sign_in(db, self.bob).await,
            &form,
        )
        .await
    }
}

fn addresses(mailboxes: &[lettre::message::Mailbox]) -> Vec<String> {
    let mut found: Vec<String> = mailboxes.iter().map(|m| m.email.to_string()).collect();
    found.sort();
    found
}

#[sqlx::test]
async fn the_form_offers_every_contact_ticked(db: PgPool) {
    let building = building(&db).await;
    let page = get(
        &app(&db),
        "demo",
        &format!("/subjects/{}", building.subject),
        Some(&sign_in(&db, building.bob).await),
    )
    .await;
    let manager_box = format!(r#"name="recipient" value="{}" checked"#, building.manager);
    assert!(page.body.contains(&manager_box), "{}", page.body);
    assert!(page.body.contains(r#"name="chose_recipients""#));
}

#[sqlx::test]
async fn one_contact_gets_the_email_with_the_cs_in_copy(db: PgPool) {
    let building = building(&db).await;
    let reply = building.show(&db, &[&building.manager.to_string()]).await;
    assert!(reply.status.is_redirection(), "{}", reply.body);

    let sent = send_queued_emails(&db).await;
    assert_eq!(sent.len(), 1, "only the contact ticked");
    assert_eq!(sent[0].to.email.to_string(), "gestionnaire@cabinet.test");
    assert_eq!(
        addresses(&sent[0].cc),
        ["bob@example.test", "cleo@example.test"],
        "the CS members in copy"
    );
}

#[sqlx::test]
async fn several_contacts_get_it_and_the_cs_is_copied_once(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .show(
            &db,
            &[
                &building.manager.to_string(),
                &building.accountant.to_string(),
            ],
        )
        .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);

    let sent = send_queued_emails(&db).await;
    let mut recipients: Vec<String> = sent.iter().map(|e| e.to.email.to_string()).collect();
    recipients.sort();
    assert_eq!(
        recipients,
        ["comptable@cabinet.test", "gestionnaire@cabinet.test"]
    );
    let copied = sent.iter().filter(|email| !email.cc.is_empty()).count();
    assert_eq!(copied, 1, "the CS receives one copy, not one per contact");
}

#[sqlx::test]
async fn no_box_ticked_is_refused_and_nothing_is_sent(db: PgPool) {
    let building = building(&db).await;
    let reply = building.show(&db, &[]).await;
    assert_eq!(reply.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply.body.contains("au moins un destinataire"),
        "{}",
        reply.body
    );
    assert!(send_queued_emails(&db).await.is_empty());
    let visible: bool =
        sqlx::query_scalar("select syndic_visible_at is not null from subjects where id = $1")
            .bind(building.subject)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(!visible, "the subject is not shown");
}

#[sqlx::test]
async fn without_boxes_all_contacts_get_it_as_before(db: PgPool) {
    let building = building(&db).await;
    let reply = post_form(
        &app(&db),
        "demo",
        &format!("/subjects/{}/show-to-syndic", building.subject),
        &sign_in(&db, building.bob).await,
        &[("message", "")],
    )
    .await;
    assert!(reply.status.is_redirection(), "{}", reply.body);
    assert_eq!(send_queued_emails(&db).await.len(), 3);
}

#[sqlx::test]
async fn a_recipient_who_is_no_syndic_contact_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .show(
            &db,
            &[&building.manager.to_string(), &building.bob.to_string()],
        )
        .await;
    assert!(reply.status.is_client_error(), "{}", reply.status);
    assert!(send_queued_emails(&db).await.is_empty());
    let reply = building.show(&db, &["n'importe quoi"]).await;
    assert!(reply.status.is_client_error());
}

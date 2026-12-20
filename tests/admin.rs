//! Platform administration commands, through the library API.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use common_act::admin::{self, AdminError, GrantOutcome, PersonName, RevokeOutcome};
use lettre::Address;
use sqlx::PgPool;

fn address(email: &str) -> Address {
    email.parse().unwrap()
}

fn name() -> Option<PersonName> {
    Some(PersonName {
        first_name: "Alice".to_owned(),
        last_name: "Démo".to_owned(),
    })
}

async fn admin_count(db: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from platform_admins")
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn grant_creates_the_account_and_the_admin_right(db: PgPool) {
    let outcome = admin::grant(&db, &address("alice@example.org"), name().as_ref())
        .await
        .unwrap();
    assert_eq!(outcome, GrantOutcome::Granted);
    assert_eq!(admin_count(&db).await, 1);
}

#[sqlx::test]
async fn grant_without_names_needs_an_existing_account(db: PgPool) {
    let result = admin::grant(&db, &address("nobody@example.org"), None).await;
    assert!(matches!(result, Err(AdminError::NamesRequired)));
    assert_eq!(admin_count(&db).await, 0);
}

#[sqlx::test]
async fn granting_twice_changes_nothing(db: PgPool) {
    let alice = address("alice@example.org");
    admin::grant(&db, &alice, name().as_ref()).await.unwrap();
    let again = admin::grant(&db, &address("ALICE@example.org"), None)
        .await
        .unwrap();
    assert_eq!(again, GrantOutcome::AlreadyAdmin);
    assert_eq!(admin_count(&db).await, 1);
}

#[sqlx::test]
async fn the_last_admin_cannot_be_revoked(db: PgPool) {
    let alice = address("alice@example.org");
    admin::grant(&db, &alice, name().as_ref()).await.unwrap();
    assert!(matches!(
        admin::revoke(&db, &alice).await,
        Err(AdminError::LastAdmin)
    ));
    assert_eq!(admin_count(&db).await, 1);
}

#[sqlx::test]
async fn an_admin_can_be_revoked_while_another_remains(db: PgPool) {
    let alice = address("alice@example.org");
    let bob = address("bob@example.org");
    admin::grant(&db, &alice, name().as_ref()).await.unwrap();
    admin::grant(&db, &bob, name().as_ref()).await.unwrap();

    assert_eq!(
        admin::revoke(&db, &bob).await.unwrap(),
        RevokeOutcome::Revoked
    );
    assert_eq!(
        admin::revoke(&db, &bob).await.unwrap(),
        RevokeOutcome::WasNotAdmin
    );
    assert_eq!(admin_count(&db).await, 1);
}

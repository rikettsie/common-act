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

mod subdomains {
    use super::*;
    use common_act::admin::subdomain::{Location, pick_subdomain};

    fn paris() -> Location {
        Location {
            city: "Paris".to_owned(),
            postcode: "75018".to_owned(),
        }
    }

    async fn take(db: &PgPool, subdomain: &str) {
        let admin: uuid::Uuid = sqlx::query_scalar(
            "insert into users (email, first_name, last_name)
             values ($1 || '@example.org', 'A', 'B') returning id",
        )
        .bind(subdomain)
        .fetch_one(db)
        .await
        .unwrap();
        sqlx::query("insert into communities (name, subdomain, created_by) values ($1, $1, $2)")
            .bind(subdomain)
            .bind(admin)
            .execute(db)
            .await
            .unwrap();
    }

    async fn pick(db: &PgPool, name: &str, imposed: Option<&str>) -> Result<String, AdminError> {
        let mut conn = db.acquire().await.unwrap();
        pick_subdomain(&mut conn, name, &paris(), imposed)
            .await
            .map(|subdomain| subdomain.as_str().to_owned())
    }

    #[sqlx::test]
    async fn free_suggestion_is_used(db: PgPool) {
        assert_eq!(
            pick(&db, "Résidence Les Tilleuls", None).await.unwrap(),
            "tilleuls"
        );
    }

    #[sqlx::test]
    async fn taken_suggestion_falls_back_to_the_city(db: PgPool) {
        take(&db, "tilleuls").await;
        assert_eq!(
            pick(&db, "Résidence Les Tilleuls", None).await.unwrap(),
            "tilleuls-paris"
        );
    }

    #[sqlx::test]
    async fn taken_city_variant_falls_back_to_the_postcode(db: PgPool) {
        take(&db, "tilleuls").await;
        take(&db, "tilleuls-paris").await;
        assert_eq!(
            pick(&db, "Résidence Les Tilleuls", None).await.unwrap(),
            "tilleuls-paris-75018"
        );
    }

    #[sqlx::test]
    async fn reserved_suggestion_counts_as_taken(db: PgPool) {
        assert_eq!(
            pick(&db, "Résidence Admin", None).await.unwrap(),
            "admin-paris"
        );
    }

    #[sqlx::test]
    async fn every_candidate_taken_is_an_error(db: PgPool) {
        for subdomain in ["tilleuls", "tilleuls-paris", "tilleuls-paris-75018"] {
            take(&db, subdomain).await;
        }
        let error = pick(&db, "Résidence Les Tilleuls", None).await.unwrap_err();
        assert!(error.to_string().contains("--subdomain"), "{error}");
    }

    #[sqlx::test]
    async fn imposed_subdomain_is_normalized(db: PgPool) {
        assert_eq!(
            pick(&db, "Peu importe", Some("Les Tilleuls"))
                .await
                .unwrap(),
            "les-tilleuls"
        );
    }

    #[sqlx::test]
    async fn taken_imposed_subdomain_is_an_error(db: PgPool) {
        take(&db, "tilleuls").await;
        assert!(pick(&db, "Peu importe", Some("tilleuls")).await.is_err());
    }
}

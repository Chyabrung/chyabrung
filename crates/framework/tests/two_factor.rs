//! Two-factor authentication: setup, login, recovery codes and limits.

use chyabrung::auth::totp;
use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, travel, TestClient};

mod migrations {
    pub mod two_factor {
        chyabrung::two_factor::tables!();
    }
}

async fn db() -> Db {
    let db = test_db_with(&Migrator::new()).await;
    let mut schema = Schema::new(db.dialect());
    migrations::two_factor::up(&mut schema);
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    db
}

async fn turn_on(user: i64) -> (String, Vec<String>) {
    let setup = TwoFactor::setup(user, "ann@example.com").await.unwrap();
    assert!(setup.qr.starts_with("data:image/svg+xml,%3Csvg"));
    assert_eq!(TwoFactor::setup(user, "ann@example.com").await.unwrap().secret, setup.secret, "reloading keeps the secret");
    assert!(!TwoFactor::enabled(user).await.unwrap());
    let codes = TwoFactor::confirm(user, &totp::code(&setup.secret).unwrap()).await.unwrap();
    assert_eq!(codes.len(), 8);
    travel(31.seconds());
    (setup.secret, codes)
}

#[chyabrung::test]
async fn codes_work_once_and_secrets_are_not_stored_as_text() {
    db().await
        .clone()
        .scope(async {
            TwoFactor::check(1, None).await.unwrap();
            let (secret, codes) = turn_on(1).await;
            assert!(TwoFactor::setup(1, "x").await.is_err(), "an active secret is never shown again");
            let err = TwoFactor::check(1, None).await.unwrap_err();
            assert_eq!((err.status().as_u16(), err.code()), (401, "two_factor_required"));

            let code = totp::code(&secret).unwrap();
            TwoFactor::check(1, Some(&code)).await.unwrap();
            assert_eq!(TwoFactor::check(1, Some(&code)).await.unwrap_err().status().as_u16(), 422, "used code");

            let messy = codes[0].replace('-', " ").to_uppercase();
            TwoFactor::check(1, Some(&messy)).await.unwrap();
            assert!(TwoFactor::check(1, Some(&codes[0])).await.is_err(), "used recovery code");

            let row: serde_json::Value = Db::current().unwrap().table("two_factor").first_or_fail().await.unwrap();
            assert!(!row.to_string().contains(&secret) && !row.to_string().contains(&codes[1]));

            let fresh = TwoFactor::new_recovery_codes(1, &codes[1]).await.unwrap();
            assert!(TwoFactor::check(1, Some(&codes[2])).await.is_err(), "old recovery codes stop working");
            assert!(TwoFactor::disable(1, "000").await.is_err());
            assert!(TwoFactor::enabled(1).await.unwrap());
            TwoFactor::disable(1, &fresh[0]).await.unwrap();
            assert!(!TwoFactor::enabled(1).await.unwrap());
        })
        .await;
}

#[chyabrung::test]
async fn wrong_codes_lock_for_a_while() {
    db().await
        .clone()
        .scope(async {
            let (secret, _) = turn_on(1).await;
            turn_on(2).await;
            for _ in 0..5 {
                assert_eq!(TwoFactor::check(1, Some("nope")).await.unwrap_err().status().as_u16(), 422);
            }
            let code = totp::code(&secret).unwrap();
            assert_eq!(TwoFactor::check(1, Some(&code)).await.unwrap_err().status().as_u16(), 429);
            assert_eq!(TwoFactor::check(2, Some("nope")).await.unwrap_err().status().as_u16(), 422, "others are not locked");
            travel(6.minutes());
            TwoFactor::check(1, Some(&totp::code(&secret).unwrap())).await.unwrap();
        })
        .await;
}

#[chyabrung::test]
async fn one_code_logs_in_only_one_of_many_requests() {
    db().await
        .clone()
        .scope(async {
            let (_, codes) = turn_on(1).await;
            let tries = (0..4).map(|_| TwoFactor::check(1, Some(&codes[0])));
            let results = chyabrung::futures_util::future::join_all(tries).await;
            assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        })
        .await;
}

async fn password_ok(session: Session) -> Result<&'static str> {
    let identity = Identity::new("1").with_name("Ann");
    if TwoFactor::challenge(&session, &identity).await? {
        return Ok("code please");
    }
    session.login(&identity)?;
    Ok("in")
}

#[derive(Deserialize, Validate)]
struct Code {
    code: String,
}

async fn code(session: Session, input: Code) -> Result<String> {
    Ok(TwoFactor::login(&session, &input.code).await?.name.unwrap_or_default())
}

#[chyabrung::test]
async fn session_login_waits_for_the_code() {
    let db = db().await;
    let app = || {
        App::bare().state(db.clone()).middleware(sessions(Key::new([7u8; 32]).unwrap())).routes(|route| {
            route.post("/login", password_ok);
            route.post("/two-factor", code);
            route.get("/me", |user: Auth| async move { user.0.id });
        })
    };
    let c = TestClient::new(app());
    c.post("/login").send().await.assert_see("in");
    c.get("/me").send().await.assert_ok();

    let (secret, _) = db.scope(turn_on(1)).await;
    c.post("/login").send().await.assert_see("code please");
    c.get("/me").send().await.assert_unauthorized();
    c.post("/two-factor").json(&json!({"code": "123"})).send().await.assert_invalid("code");
    c.get("/me").send().await.assert_unauthorized();
    let good = json!({"code": totp::code(&secret).unwrap()});
    TestClient::new(app()).post("/two-factor").json(&good).send().await.assert_unauthorized();
    c.post("/two-factor").json(&good).send().await.assert_see("Ann");
    c.get("/me").send().await.assert_ok();

    c.post("/login").send().await.assert_see("code please");
    travel(11.minutes());
    c.post("/two-factor").json(&json!({"code": totp::code(&secret).unwrap()})).send().await.assert_unauthorized();
}

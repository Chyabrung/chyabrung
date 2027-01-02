use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, travel, TestClient, TestResponse};

const EMAIL: &str = "ann@example.com";
const PASSWORD: &str = "correct horse battery";
const NEW_PASSWORD: &str = "a much better password";

async fn app() -> (Db, Key, Mailer) {
    let db = test_db_with(&{{crate_name}}::migrator().unwrap()).await;
    (db, Key::generate(), Mailer::memory("App <app@example.com>"))
}

async fn device((db, key, mailer): &(Db, Key, Mailer)) -> TestClient {
    let c = TestClient::new({{crate_name}}::app(db.clone(), key.clone()).state(mailer.clone()));
    c.get("/api/auth/me").send().await.assert_unauthorized();
    c
}

async fn post(c: &TestClient, path: &str, body: JsonValue) -> TestResponse {
    c.post(&format!("/api/auth/{path}")).csrf().json(&body).send().await
}

async fn register(c: &TestClient) {
    let body = json!({ "name": "Ann", "email": "Ann@Example.com", "password": PASSWORD, "password_confirmation": PASSWORD });
    post(c, "register", body).await.assert_status(201).assert_json_path("data.email", EMAIL).assert_dont_see("password_hash");
}

async fn login(c: &TestClient, password: &str) -> TestResponse {
    post(c, "login", json!({ "email": EMAIL, "password": password, "remember": true })).await
}

async fn me(c: &TestClient) -> TestResponse {
    c.get("/api/auth/me").send().await
}

fn link(mailer: &Mailer, subject: &str) -> String {
    let mail = mailer.sent().into_iter().rev().find(|mail| mail.subject == subject).expect("an email");
    let html = mail.html.unwrap().replace("&#x2f;", "/").replace("&amp;", "&");
    let url = html.split("href=\"").nth(1).unwrap().split('"').next().unwrap();
    format!("/{}", url.splitn(4, '/').nth(3).unwrap())
}

fn reset(mailer: &Mailer) -> JsonValue {
    let link = link(mailer, "Choose a new password");
    let (id, token) = link.strip_prefix("/reset-password?id=").unwrap().split_once("&token=").unwrap();
    let id: i64 = id.parse().unwrap();
    json!({ "id": id, "token": token, "password": NEW_PASSWORD, "password_confirmation": NEW_PASSWORD })
}

#[chyabrung::test]
async fn register_and_confirm_the_email() {
    let app = app().await;
    let c = device(&app).await;
    register(&c).await;
    me(&c).await.assert_ok().assert_json_path("data.email_verified_at", JsonValue::Null);
    c.get("/api/auth/verify-email/1/nonsense").send().await.assert_status(400);
    c.get(&link(&app.2, "Confirm your email")).send().await.assert_ok();
    assert!(me(&c).await.json::<JsonValue>()["data"]["email_verified_at"].is_string());
    post(&c, "resend-verification", json!({})).await.assert_status(204);
    assert_eq!(app.2.sent().len(), 1);
}

#[chyabrung::test]
async fn log_in_and_out() {
    let app = app().await;
    let c = device(&app).await;
    register(&c).await;
    post(&c, "logout", json!({})).await.assert_status(204);
    me(&c).await.assert_unauthorized();
    login(&c, "wrong password").await.assert_unauthorized();
    login(&c, PASSWORD).await.assert_ok().assert_json_path("data.name", "Ann");
    me(&c).await.assert_ok();
}

#[chyabrung::test]
async fn reset_a_forgotten_password() {
    let app = app().await;
    let (laptop, phone) = (device(&app).await, device(&app).await);
    register(&laptop).await;
    post(&phone, "forgot-password", json!({ "email": "nobody@example.com" })).await.assert_ok();
    assert_eq!(app.2.sent().len(), 1);
    post(&phone, "forgot-password", json!({ "email": EMAIL })).await.assert_ok();

    let new = reset(&app.2);
    post(&phone, "reset-password", new.clone()).await.assert_status(204);
    me(&laptop).await.assert_unauthorized();
    post(&phone, "reset-password", new).await.assert_status(400);
    login(&phone, PASSWORD).await.assert_unauthorized();
    login(&phone, NEW_PASSWORD).await.assert_ok();
}

#[chyabrung::test]
async fn a_reset_link_expires() {
    let app = app().await;
    let c = device(&app).await;
    register(&c).await;
    post(&c, "forgot-password", json!({ "email": EMAIL })).await.assert_ok();
    let new = reset(&app.2);
    post(&c, "logout", json!({})).await;
    travel(61.minutes());
    post(&c, "reset-password", new).await.assert_status(400).assert_json_path("error.code", "link_expired");
}

#[chyabrung::test]
async fn log_out_other_devices() {
    let app = app().await;
    let (laptop, phone) = (device(&app).await, device(&app).await);
    register(&laptop).await;
    login(&phone, PASSWORD).await.assert_ok();
    post(&laptop, "logout-others", json!({ "password": "wrong password" })).await.assert_invalid("password");
    me(&phone).await.assert_ok();
    post(&laptop, "logout-others", json!({ "password": PASSWORD })).await.assert_status(204);
    me(&phone).await.assert_unauthorized();
    me(&laptop).await.assert_ok();

    login(&phone, PASSWORD).await.assert_ok();
    let body = json!({ "current_password": PASSWORD, "password": NEW_PASSWORD, "password_confirmation": NEW_PASSWORD });
    post(&laptop, "change-password", body).await.assert_status(204);
    me(&phone).await.assert_unauthorized();
    me(&laptop).await.assert_ok();
}

#[chyabrung::test]
async fn see_and_end_devices() {
    let app = app().await;
    let (laptop, phone) = (device(&app).await, device(&app).await);
    register(&laptop).await;
    login(&phone, PASSWORD).await.assert_ok();
    let list: JsonValue = laptop.get("/api/auth/devices").send().await.assert_ok().json();
    let list = list["data"].as_array().unwrap();
    assert!(list.len() == 2 && list[0]["current"] == true && list[1]["current"] == false);
    let other = format!("/api/auth/devices/{}", list[1]["id"].as_str().unwrap());
    laptop.delete(&other).csrf().send().await.assert_status(204);
    laptop.delete(&other).csrf().send().await.assert_status(404);
    me(&phone).await.assert_unauthorized();
    me(&laptop).await.assert_ok();
}

#[chyabrung::test]
async fn log_in_with_tokens() {
    let app = app().await;
    let (laptop, phone) = (device(&app).await, device(&app).await);
    register(&laptop).await;
    let wrong = json!({ "email": EMAIL, "password": "wrong password" });
    phone.post("/api/auth/token").json(&wrong).send().await.assert_unauthorized();
    let right = json!({ "email": EMAIL, "password": PASSWORD });
    let first: JsonValue = phone.post("/api/auth/token").json(&right).send().await.assert_ok().json();
    let refresh = |old: &JsonValue| phone.post("/api/auth/token/refresh").json(&json!({ "refresh_token": old["refresh_token"] })).send();
    let second: JsonValue = refresh(&first).await.assert_ok().json();
    let access = second["access_token"].as_str().unwrap();
    phone.get("/api/auth/me").bearer(access).send().await.assert_ok().assert_json_path("data.name", "Ann");

    let body = json!({ "current_password": PASSWORD, "password": NEW_PASSWORD, "password_confirmation": NEW_PASSWORD });
    phone.post("/api/auth/change-password").bearer(access).json(&body).send().await.assert_status(204);
    me(&laptop).await.assert_unauthorized();
    let third: JsonValue = refresh(&second).await.assert_ok().json();
    let end = json!({ "refresh_token": third["refresh_token"] });
    phone.post("/api/auth/token/logout").json(&end).send().await.assert_status(204);
    refresh(&third).await.assert_unauthorized().assert_json_path("error.code", "login_ended");
}

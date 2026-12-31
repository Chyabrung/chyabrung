use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};
use helpdesk::models::{Ticket, User};

struct Desk {
    db: Db,
    c: TestClient,
    mailer: Mailer,
    customer: User,
    other: User,
    agent: User,
}

async fn desk() -> Desk {
    let db = test_db_with(&helpdesk::migrator().unwrap()).await;
    let mut people = User::factory().count(3).create(&db).await.unwrap();
    let mut agent = people.remove(0);
    agent.role = "agent".into();
    agent.save_on(&db).await.unwrap();
    let mailer = Mailer::memory("Helpdesk <help@example.com>");
    let c = TestClient::new(helpdesk::app(db.clone(), Key::generate()).state(mailer.clone()));
    c.get("/api/tickets").send().await.assert_unauthorized();
    Desk { db, c, mailer, other: people.remove(0), customer: people.remove(0), agent }
}

impl Desk {
    async fn open(&self) -> i64 {
        let form = json!({ "subject": "The printer is on fire", "body": "Please help" });
        let res = self.c.post("/api/tickets").csrf().acting_as(self.customer.identity()).json(&form).send().await;
        res.assert_status(201).assert_json_path("data.status", "open").json::<JsonValue>()["data"]["id"].as_i64().unwrap()
    }
}

#[chyabrung::test]
async fn a_ticket_is_answered_and_closed() {
    let desk = desk().await;
    let id = desk.open().await;
    let url = format!("/api/tickets/{id}");
    let answer = json!({ "body": "Did you try water?" });
    desk.c
        .post(&format!("{url}/comments"))
        .csrf()
        .acting_as(desk.agent.identity())
        .json(&answer)
        .send()
        .await
        .assert_status(201)
        .assert_json_path("data.status", "answered")
        .assert_json_path("data.agent.name", desk.agent.name.clone())
        .assert_json_path("data.comments.0.body", "Did you try water?");
    let mail = desk.mailer.sent().remove(0);
    assert_eq!((mail.to[0].as_str(), mail.subject.as_str()), (desk.customer.email.as_str(), "Re: The printer is on fire"));

    let thanks = json!({ "body": "It is wet now" });
    let as_customer = || desk.customer.identity();
    let res = desk.c.post(&format!("{url}/comments")).csrf().acting_as(as_customer()).json(&thanks).send().await;
    res.assert_status(201).assert_json_path("data.status", "open");
    assert_eq!(desk.mailer.sent().len(), 1);
    let res = desk.c.post(&format!("{url}/close")).csrf().acting_as(as_customer()).send().await;
    res.assert_ok().assert_json_path("data.status", "closed");
    let res = desk.c.get("/api/stats").acting_as(desk.agent.identity()).send().await;
    res.assert_json(json!({ "open": 0, "answered": 0, "closed": 1 }));
}

#[chyabrung::test]
async fn customers_see_only_their_own_tickets() {
    let desk = desk().await;
    let id = desk.open().await;
    let url = format!("/api/tickets/{id}");
    desk.c.get(&url).acting_as(desk.other.identity()).send().await.assert_not_found();
    desk.c.get("/api/tickets").acting_as(desk.other.identity()).send().await.assert_json_path("meta.total", 0);
    desk.c.get("/api/tickets").acting_as(desk.customer.identity()).send().await.assert_json_path("meta.total", 1);
    desk.c.get("/api/tickets?q=printer&status=open").acting_as(desk.agent.identity()).send().await.assert_json_path("meta.total", 1);
    desk.c.get("/api/tickets?status=closed").acting_as(desk.agent.identity()).send().await.assert_json_path("meta.total", 0);
    desk.c.post(&format!("{url}/assign")).csrf().acting_as(desk.customer.identity()).send().await.assert_forbidden();
    desk.c.get("/api/stats").acting_as(desk.customer.identity()).send().await.assert_forbidden();
}

#[chyabrung::test]
async fn a_ticket_needs_a_subject_and_a_confirmed_email() {
    let mut desk = desk().await;
    let bad = json!({ "subject": "", "body": "Please help", "priority": "urgent" });
    let res = desk.c.post("/api/tickets").csrf().acting_as(desk.customer.identity()).json(&bad).send().await;
    res.assert_invalid("subject").assert_invalid("priority");

    let db = desk.db.clone();
    desk.customer.email_verified_at = None;
    desk.customer.save_on(&db).await.unwrap();
    let form = json!({ "subject": "Hello", "body": "Please help" });
    let res = desk.c.post("/api/tickets").csrf().acting_as(desk.customer.identity()).json(&form).send().await;
    res.assert_forbidden().assert_json_path("error.code", "email_not_verified");
}

#[chyabrung::test]
async fn a_list_needs_few_queries() {
    let desk = desk().await;
    let db = desk.db.clone();
    let owner = desk.customer.id;
    Ticket::factory().count(20).state(move |ticket| ticket.user_id = owner).create(&db).await.unwrap();
    desk.c.get("/api/tickets").acting_as(desk.agent.identity()).send().await.assert_ok().assert_max_queries(5);
}

#[chyabrung::test]
async fn nobody_makes_themselves_an_agent() {
    let desk = desk().await;
    let password = "correct horse battery";
    let form = json!({ "name": "Eve", "email": "eve@example.com", "role": "agent", "password": password, "password_confirmation": password });
    desk.c.post("/api/auth/register").csrf().json(&form).send().await.assert_status(201).assert_json_path("data.role", "customer");
    desk.c.get("/api/stats").send().await.assert_forbidden();
}

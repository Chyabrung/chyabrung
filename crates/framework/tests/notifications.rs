//! Notifications: by email, in the database, through own channels, and later.

use chyabrung::notification::{self, async_trait, Channels, Message, NotificationChannel, SendNotification};
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[path = "../../cli/assets/migrations/notifications.rs"]
mod migration;

#[model]
struct Member {
    id: i64,
    name: String,
    email: String,
}

impl Notifiable for Member {
    fn email(&self) -> Option<String> {
        Some(self.email.clone())
    }
    fn address(&self, channel: &str) -> Option<String> {
        (channel == "sms").then(|| format!("+977-{}", self.id))
    }
}

struct OrderShipped {
    order_id: i64,
}

impl Notification<Member> for OrderShipped {
    fn via(&self, _user: &Member) -> Vec<Channel> {
        vec![Channel::Database, Channel::Mail, Channel::Custom("sms")]
    }
    fn data(&self, _user: &Member) -> JsonValue {
        json!({ "order_id": self.order_id })
    }
    fn mail(&self, user: &Member) -> Result<MailMessage> {
        Ok(MailMessage::new("On its way").text(format!("Hi {}", user.name)).attach(Attachment::bytes("bill.txt", vec![0, 255, 7])))
    }
}

struct Quiet;

impl Notification<Member> for Quiet {
    fn via(&self, _user: &Member) -> Vec<Channel> {
        vec![Channel::Database]
    }
}

struct Broken;

impl Notification<Member> for Broken {
    fn via(&self, _user: &Member) -> Vec<Channel> {
        vec![Channel::Database, Channel::Mail]
    }
}

#[derive(Clone, Default)]
struct Sms {
    sent: Arc<Mutex<Vec<Message>>>,
    down: Arc<AtomicBool>,
}

#[async_trait]
impl NotificationChannel for Sms {
    async fn send(&self, message: &Message) -> Result<()> {
        if self.down.load(Ordering::SeqCst) {
            return Err(Error::unavailable("no signal"));
        }
        self.sent.lock().unwrap().push(message.clone());
        Ok(())
    }
}

fn mailer() -> Mailer {
    Mailer::memory("App <app@example.com>")
}

async fn members(db: &Db) -> (Member, Member) {
    let mut schema = Schema::new(db.dialect());
    schema.drop_if_exists("members");
    migration::down(&mut schema);
    schema.create("members", |table| {
        table.id();
        table.string("name");
        table.string("email");
    });
    migration::up(&mut schema);
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    for name in ["ann", "bob"] {
        db.table("members").insert(&json!({ "name": name, "email": format!("{name}@example.com") })).await.unwrap();
    }
    db.scope(async { (Member::find(1).await.unwrap(), Member::find(2).await.unwrap()) }).await
}

fn app(db: &Db, mailer: &Mailer, sms: &Sms, queue: &Queue) -> TestClient {
    let app = App::bare().state(db.clone()).state(mailer.clone()).state(queue.clone()).state(Channels::new().add("sms", sms.clone()));
    TestClient::new(app.routes(|route| {
        route.get("/now/{member}", |member: Member| async move { member.notify(OrderShipped { order_id: 7 }).await.map(|_| "ok") });
        route.get("/later/{member}", |member: Member| async move { member.notify_later(OrderShipped { order_id: 8 }).await.map(|_| "ok") });
        route.get("/broken/{member}", |member: Member| async move { member.notify(Broken).await.map(|_| "ok") });
        route.get("/list/{member}", |member: Member| async move { member.notifications().get().await.map(Json) });
    }))
}

async fn list(db: Db) {
    let (ann, bob) = members(&db).await;
    db.scope(async {
        for _ in 0..3 {
            ann.notify(Quiet).await.unwrap();
        }
        bob.notify(Quiet).await.unwrap();
        let all = ann.notifications().get().await.unwrap();
        assert_eq!(all.iter().map(|n| (n.kind.as_str(), n.read_at.is_none())).collect::<Vec<_>>(), [("quiet", true); 3]);
        assert!(all[0].id > all[1].id, "newest first");
        assert_eq!(ann.notifications().take(2).get().await.unwrap().len(), 2);

        ann.notifications().mark_read(all[1].id).await.unwrap();
        ann.notifications().mark_read(all[1].id).await.unwrap();
        assert_eq!(ann.notifications().unread().count().await.unwrap(), 2);
        assert_eq!(ann.unread_notifications().await.unwrap().len(), 2);
        let page = ann.notifications().paginate(2, 2).await.unwrap();
        assert_eq!((page.total, page.last_page, page.data.len()), (3, 2, 1));

        for refused in [bob.notifications().mark_read(all[0].id).await, bob.notifications().delete(all[0].id).await] {
            assert_eq!(refused.unwrap_err().status().as_u16(), 404, "not theirs");
        }
        assert_eq!(ann.notifications().mark_all_read().await.unwrap(), 2);
        assert_eq!(bob.notifications().unread().count().await.unwrap(), 1, "somebody else's stay unread");
        ann.notifications().delete(all[0].id).await.unwrap();
        assert_eq!(ann.notifications().delete_all().await.unwrap(), 2);
        assert_eq!((ann.notifications().count().await.unwrap(), bob.notifications().count().await.unwrap()), (0, 1));
    })
    .await;
}

#[chyabrung::test]
async fn sqlite() {
    list(Db::memory().await.unwrap()).await;
}

#[chyabrung::test]
async fn postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else { return };
    list(Db::connect(&url).await.unwrap()).await;
}

#[chyabrung::test]
async fn mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else { return };
    list(Db::connect(&url).await.unwrap()).await;
}

#[chyabrung::test]
async fn goes_through_every_channel() {
    let db = Db::memory().await.unwrap();
    members(&db).await;
    let (mailer, sms) = (mailer(), Sms::default());
    let c = app(&db, &mailer, &sms, &Queue::memory());
    c.get("/now/1").send().await.assert_ok();
    assert_eq!((mailer.sent()[0].to[0].as_str(), mailer.sent()[0].subject.as_str()), ("ann@example.com", "On its way"));
    let text = sms.sent.lock().unwrap()[0].clone();
    assert_eq!((text.to.as_deref(), text.kind.as_str(), &text.data), (Some("+977-1"), "order_shipped", &json!({ "order_id": 7 })));
    let list: Vec<JsonValue> = c.get("/list/1").send().await.assert_ok().json();
    assert_eq!((list.len(), &list[0]["data"]["order_id"]), (1, &json!(7)));

    sms.down.store(true, Ordering::SeqCst);
    c.get("/now/2").send().await.assert_status(503);
    assert_eq!(mailer.sent().len(), 2, "one broken channel does not stop the others");
    c.get("/broken/1").send().await.assert_status(500);
    let list: Vec<JsonValue> = c.get("/list/1").send().await.json();
    assert_eq!(list.len(), 1, "a mistake shows before anything is sent");
}

#[chyabrung::test]
async fn later_each_channel_is_a_job() {
    let db = Db::memory().await.unwrap();
    members(&db).await;
    let (mailer, sms, queue) = (mailer(), Sms::default(), Queue::memory());
    let c = app(&db, &mailer, &sms, &queue);
    c.get("/later/1").send().await.assert_ok();
    let list: Vec<JsonValue> = c.get("/list/1").send().await.json();
    assert_eq!((list.len(), mailer.sent().len(), queue.size().await.unwrap()), (1, 0, 2));

    sms.down.store(true, Ordering::SeqCst);
    let worker = Worker::new(queue.clone()).register::<SendNotification>().state(mailer.clone()).state(Channels::new().add("sms", sms.clone()));
    worker.drain().await.unwrap();
    assert_eq!(mailer.sent()[0].attachments[0].data().unwrap(), [0, 255, 7]);
    sms.down.store(false, Ordering::SeqCst);
    chyabrung_testing::travel(1.hour());
    worker.drain().await.unwrap();
    assert_eq!((mailer.sent().len(), sms.sent.lock().unwrap().len()), (1, 1), "the email is not sent again");
}

#[chyabrung::test]
async fn a_fake_keeps_them() {
    let db = Db::memory().await.unwrap();
    let (ann, bob) = members(&db).await;
    let (mailer, sms, queue) = (mailer(), Sms::default(), Queue::memory());
    let c = app(&db, &mailer, &sms, &queue);
    let sent = notification::fake();
    sent.assert_nothing_sent();
    c.get("/now/1").send().await.assert_ok();
    c.get("/later/1").send().await.assert_ok();
    sent.assert_sent_to(&ann, "order_shipped");
    sent.assert_sent("order_shipped");
    sent.assert_not_sent("quiet");
    assert!(sent.sent().iter().all(|s| s.user_id != bob.id.to_string()) && sent.sent().len() == 2);
    assert_eq!((mailer.sent().len(), queue.size().await.unwrap()), (0, 0));
    drop(sent);
    c.get("/now/1").send().await.assert_ok();
    assert_eq!(mailer.sent().len(), 1);
}

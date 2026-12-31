//! Messages with the rest of the framework: validation, guards, models,
//! `client.message` and `service::fake`.

use chyabrung::prelude::*;
use chyabrung::service::{Failed, Message};
use chyabrung_testing::{test_db, TestClient};

#[model]
pub struct Book {
    pub id: i64,
    pub title: String,
    pub left: i64,
}

#[derive(Deserialize, Validate)]
pub struct Reserve {
    #[validate(required)]
    pub id: i64,
    #[validate(min = 1)]
    pub count: i64,
}

fn messages(messages: &mut Messages) {
    messages.prefix("books").group(|messages| {
        messages.answer("find", find);
        messages.answer("reserve", reserve);
        messages.on("sold", sold);
    });
    messages.prefix("admin").middleware(require_auth()).group(|messages| {
        messages.answer("whoami", |auth: Auth| async move { auth.id.to_string() });
    });
}

async fn find(Json(id): Json<i64>) -> Result<Book> {
    Book::find(id).await
}

async fn reserve(input: Reserve) -> Result<Json<i64>> {
    let mut book = Book::find(input.id).await?;
    book.left -= input.count;
    book.save().await?;
    service::emit("books.reserved", data! { id: book.id, left: book.left }).await?;
    Ok(Json(book.left))
}

async fn sold(message: Message, Json(id): Json<i64>) -> Result<()> {
    assert_eq!(message.name, "books.sold");
    let mut book = Book::find(id).await?;
    book.left -= 1;
    book.save().await
}

async fn show(Path(id): Path<i64>) -> Result<String> {
    let price: i64 = service::ask("prices.of", id).await?;
    Ok(format!("costs {price}"))
}

async fn client() -> TestClient {
    let db = test_db().await;
    db.execute("CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT NOT NULL, \"left\" INTEGER NOT NULL)", &[] as &[Value]).await.unwrap();
    db.execute("INSERT INTO books VALUES (1, 'Muna Madan', 5)", &[] as &[Value]).await.unwrap();
    let app = App::bare()
        .state(db)
        .state(Jwt::new([7u8; 32]).unwrap())
        .routes(|route| {
            route.get("/books/{id}/price", show);
        })
        .service(Service::new("books", messages).middleware(authenticate()).on_failed(|_: Failed| async {}));
    TestClient::new(app)
}

#[chyabrung::test]
async fn handlers_use_models_and_validation() {
    let sent = service::fake();
    let client = client().await;
    client.message("books.find").json(&1).send().await.assert_ok().assert_json_path("title", "Muna Madan");
    client.message("books.find").json(&9).send().await.assert_not_found();

    client.message("books.reserve").json(&json!({ "id": 1, "count": 0 })).send().await.assert_status(422).assert_invalid("count");
    sent.assert_nothing_emitted();

    client.message("books.reserve").json(&json!({ "id": 1, "count": 2 })).send().await.assert_ok();
    sent.assert_emitted("books.reserved");
    sent.assert_emitted_with("books.*", |data| data["left"] == 3);
    sent.assert_not_emitted("books.sold");

    client.message("books.sold").json(&1).send().await.assert_ok();
    client.message("books.find").json(&1).send().await.assert_json_path("left", 2);
    client.message("books.nope").json(&1).send().await.assert_not_found().assert_see("books.nope");
}

#[chyabrung::test]
async fn guards_protect_messages() {
    let client = client().await;
    client.message("admin.whoami").send().await.assert_unauthorized();
    client.message("admin.whoami").acting_as(Identity::new("7")).send().await.assert_ok().assert_see("7");
}

#[chyabrung::test]
async fn questions_get_fake_answers() {
    let client = client().await;
    let sent = service::fake().with("prices.of", 12);
    client.get("/books/1/price").send().await.assert_ok().assert_see("costs 12");
    sent.assert_asked("prices.of");
    drop(sent);

    let _sent = service::fake().with_error("prices.*", Error::not_found("No price yet"));
    client.get("/books/1/price").send().await.assert_not_found().assert_see("No price yet");

    let _sent = service::fake();
    client.get("/books/1/price").send().await.assert_status(500).assert_see("has no fake answer");
}

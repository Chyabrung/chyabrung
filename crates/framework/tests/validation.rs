//! Rules that compare fields and look into the database.

use chyabrung::prelude::*;
use chyabrung::validation;
use chyabrung_testing::TestClient;

#[derive(Debug, Deserialize, Validate)]
struct Register {
    #[validate(required, email, unique("vusers", "email", ignore_case))]
    email: String,
    #[validate(required, min = 4, confirmed)]
    password: String,
    password_confirmation: String,
    #[validate(one_of("free", "pro"))]
    plan: String,
    #[validate(required_if(plan, "pro"), label = "card number")]
    card: Option<String>,
}

#[derive(Deserialize, Validate)]
struct Profile {
    #[validate(required, unique("vusers", "email", ignore(route)))]
    email: String,
}

#[derive(Deserialize, Validate)]
struct Account {
    #[validate(unique("vusers", "email", ignore(auth)), message = "Somebody has this one.")]
    email: String,
}

#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(exists("vusers", "id"))]
    author_id: i64,
    #[validate(exists("vusers", "id"), one_of(1, 2, 9))]
    editors: Option<Vec<i64>>,
    #[validate(nested)]
    #[serde(default)]
    guests: Vec<Guest>,
}

#[derive(Deserialize, Validate)]
struct Guest {
    #[validate(exists("vusers", "email"))]
    email: String,
}

fn app(db: Db) -> TestClient {
    let login = |mut req: Request, next: Next| async move {
        if let Some(id) = req.header("x-user").map(str::to_owned) {
            req.extensions_mut().insert(Identity::new(id));
        }
        next(req).await
    };
    TestClient::new(App::bare().state(db).middleware(login).routes(|route| {
        route.post("/register", |i: Register| async move { i.email });
        route.put("/users/{id}", |i: Profile| async move { i.email });
        route.put("/people/{vuser}", |i: Profile| async move { i.email });
        route.put("/profile", |i: Profile| async move { i.email });
        route.put("/account", |i: Account| async move { i.email });
        route.post("/posts", |i: NewPost| async move { i.author_id.to_string() });
    }))
}

async fn rules(db: Db) {
    db.execute_script("DROP TABLE IF EXISTS vusers").await.unwrap();
    let mut schema = Schema::new(db.dialect());
    schema.create("vusers", |table| {
        table.id();
        table.string("email").unique();
    });
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    for email in ["ann@example.com", "bob@example.com"] {
        db.table("vusers").insert(&json!({ "email": email })).await.unwrap();
    }
    let c = app(db.clone());
    let register = |email: &str, again: &str, plan: &str| {
        c.post("/register").json(&json!({ "email": email, "password": "secret", "password_confirmation": again, "plan": plan })).send()
    };

    register("new@example.com", "secret", "free").await.assert_ok();
    register("new@example.com", "secret", "").await.assert_ok();
    let taken = register("Ann@Example.com", "other", "gold").await;
    taken
        .assert_see("The email has already been taken.")
        .assert_see("The password confirmation does not match.")
        .assert_see("The plan field must be one of: free, pro.");
    register("new@example.com", "secret", "pro").await.assert_see("The card number field is required when plan is pro.");
    register("nope", "secret", "free").await.assert_see("valid email").assert_dont_see("taken");

    let put = |url: &str, user: &str, email: &str| c.put(url).header("x-user", user).json(&json!({ "email": email })).send();
    put("/users/1", "", "ann@example.com").await.assert_ok();
    put("/people/1", "", "ann@example.com").await.assert_ok();
    put("/users/1", "", "bob@example.com").await.assert_invalid("email");
    put("/users/not-a-number", "", "bob@example.com").await.assert_invalid("email");
    put("/profile", "", "ann@example.com").await.assert_status(500);
    put("/account", "2", "bob@example.com").await.assert_ok();
    put("/account", "2", "ann@example.com").await.assert_see("Somebody has this one.");

    let post = |body: serde_json::Value| c.post("/posts").json(&body).send();
    post(json!({ "author_id": 1, "editors": [1, 2, 1] })).await.assert_ok();
    post(json!({ "author_id": 7 })).await.assert_see("The selected author id does not exist.");
    post(json!({ "author_id": 1, "editors": [1, 9] })).await.assert_invalid("editors");
    post(json!({ "author_id": 1, "editors": [3] })).await.assert_see("must be one of: 1, 2, 9");
    post(json!({ "author_id": 1, "guests": [{ "email": "bob@example.com" }, { "email": "x" }] })).await.assert_invalid("guests.1.email");

    db.scope(async {
        let guest = Guest { email: "x".into() };
        assert!(guest.validate().is_ok(), "`validate` does not ask the database");
        assert_eq!(validation::check(&guest).await.unwrap_err().status().as_u16(), 422);
        validation::check(&Guest { email: "bob@example.com".into() }).await.unwrap();
    })
    .await;
    db.execute_script("DROP TABLE vusers").await.unwrap();
}

#[chyabrung::test]
async fn sqlite() {
    rules(Db::memory().await.unwrap()).await;
}

#[chyabrung::test]
async fn postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else { return };
    rules(Db::connect(&url).await.unwrap()).await;
}

#[chyabrung::test]
async fn mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else { return };
    rules(Db::connect(&url).await.unwrap()).await;
}

#[test]
fn allowed_values_are_in_the_api_docs() {
    use chyabrung::openapi::{Components, ToSchema};
    let mut components = Components::default();
    let register = Register::schema(&mut components).to_string() + &serde_json::to_string(&components.schemas()).unwrap();
    assert!(register.contains(r#""enum":["free","pro"]"#), "{register}");
}

/// The errors of an input, as `field: message` lines.
fn errors<T: Validate + serde::de::DeserializeOwned>(input: serde_json::Value) -> Vec<String> {
    let input: T = serde_json::from_value(input).unwrap();
    let Err(errors) = input.validate() else { return Vec::new() };
    let details = Error::from(errors).details().cloned().unwrap();
    let fields = details["fields"].as_object().unwrap().clone();
    fields.iter().flat_map(|(field, list)| list.as_array().unwrap().iter().map(move |m| format!("{field}: {}", m.as_str().unwrap()))).collect()
}

#[derive(Deserialize, Validate, Default)]
#[serde(default)]
struct Texts {
    #[validate(alpha)]
    alpha: String,
    #[validate(alpha_num)]
    alpha_num: String,
    #[validate(alpha_dash)]
    alpha_dash: String,
    #[validate(ascii)]
    ascii: String,
    #[validate(lowercase)]
    lowercase: String,
    #[validate(uppercase)]
    uppercase: String,
    #[validate(ip)]
    ip: String,
    #[validate(ipv4)]
    ipv4: String,
    #[validate(ipv6)]
    ipv6: String,
    #[validate(mac_address)]
    mac_address: String,
    #[validate(hex_color)]
    hex_color: String,
    #[validate(uuid)]
    uuid: Option<String>,
    #[validate(ulid)]
    ulid: Option<String>,
    #[validate(json)]
    json: String,
    #[validate(starts_with("+977", "+91"))]
    phone: String,
    #[validate(ends_with("@acme.com"))]
    email: String,
    #[validate(doesnt_start_with("www."))]
    site: String,
    #[validate(doesnt_end_with(".exe"))]
    file: String,
    #[validate(not_regex = "[<>]")]
    bio: String,
    #[validate(not_one_of("admin", "root"))]
    username: String,
    #[validate(digits = 6)]
    code: String,
    #[validate(digits(min = 4, max = 6))]
    pin: Option<u32>,
    #[validate(size = 3)]
    currency: Option<String>,
}

#[test]
fn text_rules() {
    assert_eq!(errors::<Texts>(json!({})), [""; 0], "blank fields pass");
    let good = json!({
        "alpha": "Ann", "alpha_num": "Ann1", "alpha_dash": "my-post_1", "ascii": "a!", "lowercase": "abc", "uppercase": "ABC", "ip": "::1",
        "ipv4": "127.0.0.1", "ipv6": "::1", "mac_address": "00:1a:2b:3c:4d:5e", "hex_color": "#1a2b3c", "uuid": "0190a5d2-7b3c-7def-8a1b-2c3d4e5f6071",
        "ulid": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "json": "{}", "phone": "+9779800000000", "email": "ann@acme.com", "site": "acme.com", "file": "a.pdf",
        "bio": "Hi", "username": "ann", "code": "012345", "pin": 1234, "currency": "NPR",
    });
    assert_eq!(errors::<Texts>(good), [""; 0]);
    let bad = json!({
        "alpha": "Ann1", "alpha_num": "a-b", "alpha_dash": "a b", "ascii": "é", "lowercase": "Abc", "uppercase": "Abc", "ip": "x", "ipv4": "::1",
        "ipv6": "127.0.0.1", "mac_address": "00", "hex_color": "red", "uuid": "1", "ulid": "1", "json": "{", "phone": "980", "email": "ann@x.com",
        "site": "www.acme.com", "file": "a.exe", "bio": "<b>", "username": "root", "code": "1234", "pin": 123, "currency": "RUPEE",
    });
    let mut expected = vec![
        "alpha: The alpha field must only contain letters.",
        "alpha_num: The alpha num field must only contain letters and numbers.",
        "alpha_dash: The alpha dash field must only contain letters, numbers, dashes and underscores.",
        "ascii: The ascii field must only contain English letters, numbers and symbols.",
        "lowercase: The lowercase field must be lowercase.",
        "uppercase: The uppercase field must be uppercase.",
        "ip: The ip field must be a valid IP address.",
        "ipv4: The ipv4 field must be a valid IPv4 address.",
        "ipv6: The ipv6 field must be a valid IPv6 address.",
        "mac_address: The mac address field must be a valid MAC address.",
        "hex_color: The hex color field must be a valid color like #1a2b3c.",
        "uuid: The uuid field must be a valid UUID.",
        "ulid: The ulid field must be a valid ULID.",
        "json: The json field must be valid JSON.",
        "phone: The phone field must start with one of: +977, +91.",
        "email: The email field must end with one of: @acme.com.",
        "site: The site field must not start with one of: www..",
        "file: The file field must not end with one of: .exe.",
        "bio: The bio field format is invalid.",
        "username: The selected username is not allowed.",
        "code: The code field must be 6 digits.",
        "pin: The pin field must be between 4 and 6 digits.",
        "currency: The currency field must be 3 characters.",
    ];
    expected.sort();
    let mut found = errors::<Texts>(bad);
    found.sort();
    assert_eq!(found, expected);
}

#[derive(Deserialize, Validate, Default)]
#[serde(default)]
struct Order {
    #[validate(gt(0), multiple_of = 0.5, max_decimals = 2)]
    price: f64,
    #[validate(gte(price))]
    list_price: Option<f64>,
    #[validate(lt(100))]
    discount: i64,
    #[validate(lte(stock), label = "amount")]
    quantity: Option<u32>,
    stock: u32,
    #[validate(distinct, each(alpha_dash, max = 5))]
    tags: Option<Vec<String>>,
    #[validate(each(min = 1, lte(stock), message = "Check the sizes."), size = 2)]
    sizes: Vec<u32>,
}

#[test]
fn number_and_list_rules() {
    let good = json!({ "price": 9.5, "list_price": 9.5, "discount": 99, "quantity": 3, "stock": 3, "tags": ["a", "b"], "sizes": [1, 3] });
    assert_eq!(errors::<Order>(good), [""; 0]);
    let bad = json!({ "price": -0.125, "list_price": -1, "discount": 100, "quantity": 4, "stock": 3, "tags": ["ok", "a b", "too-long", "ok"], "sizes": [0, 2, 9] });
    assert_eq!(
        errors::<Order>(bad),
        [
            "discount: The discount field must be less than 100.",
            "list_price: The list price field must be greater than or equal to price.",
            "price: The price field must be greater than 0.",
            "price: The price field must be a multiple of 0.5.",
            "price: The price field must be a number with at most 2 decimals.",
            "quantity: The amount field must be less than or equal to stock.",
            "sizes: The sizes field must contain 2 items.",
            "sizes.0: Check the sizes.",
            "sizes.2: Check the sizes.",
            "tags: The tags field has a duplicate value.",
            "tags.1: The tags field must only contain letters, numbers, dashes and underscores.",
            "tags.2: The tags field may not be greater than 5 characters.",
        ]
    );
}

#[test]
fn a_multiple_is_exact_for_large_numbers() {
    use chyabrung::validation::rules::multiple_of as ok;
    assert!(ok(&1_000_000_000_i64, 2.0) && !ok(&1_000_000_001_i64, 2.0) && !ok(&10_000_000_000_001_i64, 10.0));
    assert!(ok(&0.3, 0.1) && ok(&1_234_567.89, 0.01) && ok(&-1.5, 0.5));
    assert!(!ok(&1_234_567.895, 0.01) && !ok(&0.35, 0.1));
}

#[derive(Deserialize, Validate, Default)]
#[serde(default)]
struct Depends {
    kind: String,
    #[validate(required_unless(kind, "guest", "bot"))]
    name: String,
    #[validate(required_with(city, zip))]
    street: Option<String>,
    #[validate(required_with_all(street, zip))]
    city: Option<String>,
    #[validate(required_without(phone))]
    email: Option<String>,
    #[validate(required_without_all(email, street))]
    phone: Option<String>,
    zip: Option<String>,
    #[validate(prohibited)]
    website: Option<String>,
    #[validate(prohibited_if(kind, "guest"))]
    coupon: Option<String>,
    #[validate(accepted_if(kind, "member"))]
    rules: bool,
    #[validate(declined)]
    robot: bool,
    #[validate(same(name))]
    again: String,
    #[validate(different(name))]
    nickname: String,
}

#[test]
fn rules_about_other_fields() {
    assert_eq!(errors::<Depends>(json!({ "kind": "guest", "email": "a", "nickname": "" })), [""; 0]);
    assert_eq!(
        errors::<Depends>(json!({ "kind": "member", "zip": "1", "robot": true, "website": "x", "again": "Bob" })),
        [
            "again: The again field must match name.",
            "email: The email field is required when phone is not present.",
            "name: The name field is required unless kind is guest, bot.",
            "phone: The phone field is required when none of email, street are present.",
            "robot: The robot field must be declined.",
            "rules: The rules field must be accepted when kind is member.",
            "street: The street field is required when city, zip is present.",
            "website: The website field must be left empty.",
        ]
    );
    assert_eq!(
        errors::<Depends>(json!({ "kind": "guest", "name": "Ann", "again": "Ann", "nickname": "Ann", "street": "s", "zip": "1", "email": "a", "coupon": "c" })),
        [
            "city: The city field is required when street, zip are present.",
            "coupon: The coupon field must be left empty when kind is guest.",
            "nickname: The nickname field and name must be different.",
        ]
    );
}

#[derive(Deserialize, Validate)]
struct NewPassword {
    #[validate(password)]
    simple: String,
    #[validate(password(min = 10, letters, mixed_case, numbers, symbols))]
    strong: String,
    #[validate(password(min = 10, numbers), message = "Too weak.")]
    own: String,
}

#[test]
fn password_rule() {
    assert_eq!(errors::<NewPassword>(json!({ "simple": "abcdefgh", "strong": "Abcdef-123", "own": "abcdefghi1" })), [""; 0]);
    assert_eq!(
        errors::<NewPassword>(json!({ "simple": "abc", "strong": "१", "own": "abc" })),
        [
            "own: Too weak.",
            "simple: The simple field must be at least 8 characters.",
            "strong: The strong field must be at least 10 characters.",
            "strong: The strong field must contain at least one letter.",
            "strong: The strong field must contain at least one uppercase and one lowercase letter.",
            "strong: The strong field must contain at least one symbol.",
        ]
    );
}

#[derive(Deserialize, Validate)]
struct ChangePassword {
    #[validate(required, current_password)]
    current: String,
    #[validate(accepted)]
    terms: bool,
    #[validate(min = 1, label = "your age")]
    age: Option<u32>,
    #[validate(each(alpha))]
    tags: Vec<String>,
}

#[derive(Deserialize, Validate)]
struct Search {
    age: Option<u32>,
    exact: bool,
}

#[derive(Deserialize, Validate)]
struct Picture {
    #[validate(required, dimensions(min_width = 100, ratio = "1/1"))]
    photo: UploadedFile,
}

#[chyabrung::test]
async fn current_password_and_forms() {
    let db = Db::memory().await.unwrap();
    db.execute_script("CREATE TABLE users (id INTEGER PRIMARY KEY, password_hash TEXT)").await.unwrap();
    db.table("users").insert(&json!({ "password_hash": password::hash("secret-1").unwrap() })).await.unwrap();
    db.table("users").insert(&json!({ "password_hash": password::hash("secret-2").unwrap() })).await.unwrap();
    let login = |mut req: Request, next: Next| async move {
        if let Some(id) = req.header("x-user").map(str::to_owned) {
            req.extensions_mut().insert(Identity::new(id));
        }
        next(req).await
    };
    let c = TestClient::new(App::bare().state(db).middleware(login).routes(|route| {
        route.post("/password", |i: ChangePassword| async move { format!("{:?} {:?}", i.age, i.tags) });
        route.get("/search", |i: Search| async move { format!("{:?} {}", i.age, i.exact) });
        route.get("/plain", |Query(i): Query<Search>| async move { format!("{:?}", i.age) });
        route.post("/plain", |Form(i): Form<Search>| async move { format!("{:?}", i.age) });
        route.post("/picture", |i: Picture| async move { i.photo.client_name().to_string() });
    }));
    let send = |user: &str, body: &'static str| {
        c.post("/password").header("x-user", user).header("content-type", "application/x-www-form-urlencoded").body(body).send()
    };
    send("1", "current=secret-1&terms=true").await.assert_ok();
    send("1", "current=secret-2&terms=true").await.assert_see("The password is incorrect.");
    send("9", "current=secret-1&terms=true").await.assert_invalid("current");
    c.post("/password").json(&json!({ "current": "secret-1", "terms": true, "tags": [] })).send().await.assert_invalid("current");
    send("1", "current=secret-1").await.assert_see("The terms field must be accepted.");
    send("1", "current=secret-1&terms=false").await.assert_see("The terms field must be accepted.");
    send("1", "current=secret-1&terms=on&age=&tags=a&tags=b").await.assert_ok().assert_see("None [\"a\", \"b\"]");
    send("1", "current=secret-1&terms=on&age=7").await.assert_see("Some(7) []");
    send("1", "current=secret-1&terms=on&age=x").await.assert_invalid("age").assert_see("The your age field must be a whole number.");
    c.get("/search?age=-5").send().await.assert_invalid("age").assert_see("between 0 and 4294967295");
    c.get("/search?age=").send().await.assert_ok().assert_see("None false");
    c.get("/plain?age=x").send().await.assert_status(400).assert_see("`age`");
    c.post("/plain").header("content-type", "application/x-www-form-urlencoded").body("age=x").send().await.assert_invalid("age");

    let picture = |w: u32, h: u32| {
        let mut body = b"--XX\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"a.png\"\r\n\r\n\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        body.extend([w.to_be_bytes(), h.to_be_bytes()].concat());
        body.extend(b"\x08\x06\0\0\0\0\0\0\0\r\n--XX--\r\n");
        c.post("/picture").header("content-type", "multipart/form-data; boundary=XX").body(body).send()
    };
    picture(200, 200).await.assert_ok();
    picture(50, 50).await.assert_see("The photo field has the wrong image size.");
    picture(200, 300).await.assert_invalid("photo");
}

#[chyabrung::test]
async fn a_browser_goes_back_to_the_form() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("form.chy.rs"), "<input value=\"{{ old(\"age\") }}\"><p>{{ error(\"age\") }}</p>").unwrap();
    let c = TestClient::new(App::bare().middleware(sessions(Key::generate())).views(Views::new(dir.path())).routes(|route| {
        route.get("/form", || async { view("form", data! {}) });
        route.post("/form", |i: Search| async move { format!("{:?}", i.age) });
    }));
    let send = c.post("/form").header("accept", "text/html").header("referer", "http://localhost/form").header("host", "localhost");
    let r = send.header("content-type", "application/x-www-form-urlencoded").body("age=abc").send().await;
    r.assert_status(303);
    c.get("/form").send().await.assert_see("<input value=\"abc\"><p>The age field must be a whole number.</p>");
}

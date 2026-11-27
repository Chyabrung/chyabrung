# Validation

```rust
fn not_reserved(name: &String) -> Result<(), String> {
    if ["admin", "root"].contains(&name.as_str()) { Err("This username is reserved.".into()) } else { Ok(()) }
}

#[derive(Deserialize, Validate)]
struct SignUp {
    #[validate(required, min = 2, max = 50)]
    name: String,
    #[validate(required, email)]
    email: String,
    #[validate(required, regex = "^[a-z0-9_]+$", custom = "not_reserved")]
    username: String,
    #[validate(min = 18, message = "You must be an adult.")]
    age: u32,
    #[validate(url)]
    website: Option<String>,
    #[validate(length(min = 1, max = 5))]
    tags: Vec<String>,
    #[validate(nested)]
    address: Address,
}
```

| rule | applies to | meaning |
|------|------------|---------|
| `required` | strings, `Option`, `Vec` | present and not blank |
| `email` | strings | a valid-looking email address |
| `url` | strings | an absolute `http(s)://` URL |
| `min = n`, `max = n` | numbers, strings (characters), `Vec` (items) | bounds |
| `length(min = n, max = n)` | same | both bounds |
| `regex = "..."` | strings | pattern match (compiled once) |
| `custom = "path::to::fn"` | any | `fn(&T) -> Result<(), String>` |
| `nested` | types implementing `Validate` | validate inside, errors as `address.city` |
| `message = "..."` | — | overrides the message for every rule on the field |

`Option` fields skip rules (except `required`) when `None`. Empty strings
skip `email`, `url` and `regex`; add `required` to forbid them.

## In handlers

```rust
async fn sign_up(Valid(Json(input)): Valid<Json<SignUp>>) -> StatusCode { StatusCode::CREATED }
async fn search(Valid(Query(q)): Valid<Query<Search>>) -> String { q.term }
async fn contact(Valid(Form(f)): Valid<Form<Contact>>) -> Redirect { Redirect::to("/thanks") }
```

Invalid input gets a `422`:

```json
{"error":{"status":422,"code":"validation_failed","message":"The given data was invalid.",
  "details":{"fields":{"email":["The email field must be a valid email address."],
                       "name":["The name field must be at least 2 characters."]}}}}
```

Or validate by hand: `input.validate()?` (the `ValidationErrors` converts into a 422 `Error`).

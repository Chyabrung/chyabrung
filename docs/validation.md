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

Take the type as a handler argument. It must be the **last** one, because
it reads the request body:

```rust
async fn sign_up(input: SignUp) -> Result<Created<User>> { ... }   // POST: JSON or form body
async fn search(input: Search) -> String { input.term }            // GET: the query string
async fn contact(input: Contact) -> Redirect { Redirect::to("/thanks") }
```

`GET`, `HEAD` and `DELETE` requests read the query string. Other methods
read the body: JSON (`Content-Type: application/json`) or an HTML form
(`application/x-www-form-urlencoded`). A field that is missing completely
counts as a failed `required` rule.

`chy make:request Post --fields "title,body:text"` writes a request type
to `src/requests/` with rules filled in.

Invalid input gets a `422`:

```json
{"error":{"status":422,"code":"validation_failed","message":"The given data was invalid.",
  "details":{"fields":{"email":["The email field must be a valid email address."],
                       "name":["The name field must be at least 2 characters."]}}}}
```

To check a [policy](authorization.md#authorizing-an-input-type) before the
input is read, add `#[validate(authorize(PostPolicy::update, route))]` to the struct.

Or validate by hand: `input.validate()?` (the `ValidationErrors` converts into a 422 `Error`).

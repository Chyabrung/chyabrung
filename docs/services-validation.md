# Validating messages

Never trust data only because it comes from another service: the two may be of different
versions. Check it like a [form](validation.md), and use the type as the argument:

```rust
#[derive(Deserialize, Validate)]
pub struct Reserve {
    pub book: i64,
    #[validate(min = 1, max = 100)]
    pub count: i64,
    #[validate(required, email)]
    pub email: String,
}

async fn reserve(input: Reserve) -> Result<Json<i64>> {
    // input is valid here
    Ok(Json(input.count))
}
```

The handler runs only when everything is right:

- For a **question**, the service that asked gets a `422` with the message for each field.
- An **event** is given up and logged. It is not tried again, and `on_failed`
  [gets it](services-errors.md#events-that-fail).

If a browser started the request, the errors can go straight back to it with `?`. The names
of the fields are then those of the message.

## Change data before the handler

Data is turned into the types you ask for: a number, a `Date`, an enum. For anything more, such
as removing spaces, use the same [rules](validation.md) as for forms.

## Change a message safely

Services are not released at the same moment. For a while, old and new ones talk to each other:

- **Add** fields as `Option<T>`, or with `#[serde(default)]`.
- **Don't rename or remove** a field while somebody still sends or reads it.
- For a bigger change, use a new name, such as `orders.paid.v2`, and send both for a while.

Unknown fields are ignored, so sending more never breaks a service.

use chyabrung::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct PasskeyLoginRequest {
    pub credential: JsonValue,
}

#[derive(Debug, Deserialize, Validate)]
pub struct PasskeyRequest {
    #[validate(required, max = 255)]
    pub name: String,
    pub credential: JsonValue,
}

pub struct PasskeyController;

#[controller]
impl PasskeyController {
    async fn options() -> Result<Json<JsonValue>> {
        Ok(Json(Passkey::challenge().await?))
    }

    async fn login(State(jwt): State<Jwt>, input: PasskeyLoginRequest) -> Result<Json<JsonValue>> {
        let user_id = Passkey::verify(&input.credential).await?;
        let token = jwt.issue(&Identity::new(user_id))?;
        Ok(Json(json!({ "token": token })))
    }

    async fn index(user: Auth) -> Result<Json<JsonValue>> {
        Ok(Json(json!({ "data": Passkey::list(&user.id).await? })))
    }

    async fn setup(user: Auth) -> Result<Json<JsonValue>> {
        let account = user.name.as_deref().unwrap_or(&user.id);
        Ok(Json(Passkey::setup(&user.id, account).await?))
    }

    async fn store(user: Auth, input: PasskeyRequest) -> Result<Created<JsonValue>> {
        let passkey = Passkey::confirm(&user.id, &input.name, &input.credential).await?;
        Ok(Created(json!({ "data": passkey })))
    }

    async fn destroy(user: Auth, Path(id): Path<i64>) -> Result<NoContent> {
        Passkey::remove(&user.id, id).await?;
        Ok(NoContent)
    }
}

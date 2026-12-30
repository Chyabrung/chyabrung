use chyabrung::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct TokenRequest {
    #[validate(required, max = 255)]
    pub name: String,
    #[validate(one_of(30, 90, 365))]
    pub days: Option<u64>,
}

pub struct ApiTokenController;

#[controller]
impl ApiTokenController {
    async fn index(user: Auth) -> Result<Json<serde_json::Value>> {
        Ok(Json(json!({ "data": ApiToken::list(&user.id).await? })))
    }

    async fn store(user: Auth, input: TokenRequest) -> Result<Created<serde_json::Value>> {
        let mut token = ApiToken::create(&user.id, input.name);
        if let Some(days) = input.days {
            token = token.expires_in(days.days());
        }
        Ok(Created(json!({ "data": token.await? })))
    }

    async fn destroy(user: Auth, Path(id): Path<i64>) -> Result<NoContent> {
        ApiToken::revoke(&user.id, id).await?;
        Ok(NoContent)
    }
}

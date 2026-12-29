use chyabrung::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct CodeRequest {
    #[validate(required, max = 20)]
    pub code: String,
}

pub struct TwoFactorController;

#[controller]
impl TwoFactorController {
    async fn setup(user: Auth) -> Result<Json<serde_json::Value>> {
        let account = user.name.clone().unwrap_or_else(|| user.id.clone());
        let setup = TwoFactor::setup(&user.id, &account).await?;
        Ok(Json(json!({ "qr": setup.qr, "secret": setup.secret, "url": setup.url })))
    }

    async fn confirm(user: Auth, input: CodeRequest) -> Result<Json<serde_json::Value>> {
        let codes = TwoFactor::confirm(&user.id, &input.code).await?;
        Ok(Json(json!({ "recovery_codes": codes })))
    }

    async fn disable(user: Auth, input: CodeRequest) -> Result<NoContent> {
        TwoFactor::disable(&user.id, &input.code).await?;
        Ok(NoContent)
    }
}

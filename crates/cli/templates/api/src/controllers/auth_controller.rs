use crate::mail::WelcomeMail;
use crate::models::User;
use crate::requests::{LoginRequest, RegisterRequest};
use crate::responses::UserResource;
use chyabrung::prelude::*;

#[derive(Serialize, ToSchema)]
pub struct TokenResponse {
    pub token: String,
    pub user: Resource<UserResource>,
}

pub struct AuthController;

#[controller]
impl AuthController {
    async fn register(jwt: Jwt, input: RegisterRequest) -> Result<Created<TokenResponse>> {
        let hash = password::hash_async(input.password).await?;
        let user = User::create(
            &json!({ "name": input.name, "email": input.email.to_lowercase(), "password_hash": hash }),
        )
        .await?;
        Mail::to(&user.email).send_later(WelcomeMail { name: user.name.clone() })?;
        let token = jwt.issue(&user.identity())?;
        Ok(Created(TokenResponse { token, user: UserResource::make(user) }))
    }

    async fn login(jwt: Jwt, input: LoginRequest) -> Result<Json<TokenResponse>> {
        let invalid = || Error::unauthorized("These credentials do not match our records.");
        let user: Option<User> = User::query().where_("email", input.email.to_lowercase()).first().await?;
        let hash = user.as_ref().map(|u| u.password_hash.clone());
        if !password::check_async(input.password, hash).await {
            return Err(invalid());
        }
        let user = user.ok_or_else(invalid)?;
        Ok(Json(TokenResponse { token: jwt.issue(&user.identity())?, user: UserResource::make(user) }))
    }

    async fn me(user: Auth) -> Result<Resource<UserResource>> {
        Ok(UserResource::make(User::find(user.id.parse::<i64>().unwrap_or_default()).await?))
    }
}

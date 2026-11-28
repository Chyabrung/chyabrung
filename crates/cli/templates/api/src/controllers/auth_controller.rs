//! Sign up, log in and "who am I".

use crate::models::User;
use crate::requests::{LoginRequest, RegisterRequest};
use chyabrung::prelude::*;

/// What register and login return: a token for `Authorization: Bearer <token>`.
#[derive(Serialize, ToSchema)]
pub struct TokenResponse {
    pub token: String,
    pub user: User,
}

/// `POST /api/auth/register`
pub async fn register(
    State(jwt): State<Jwt>,
    Valid(Json(input)): Valid<Json<RegisterRequest>>,
) -> Result<(StatusCode, Json<TokenResponse>)> {
    let hash = password::hash_async(input.password).await?;
    let user = User::create(
                &json!({ "name": input.name, "email": input.email.to_lowercase(), "password_hash": hash, "role": "user" }),
    )
    .await?;
    let token = jwt.issue(&user.identity())?;
    Ok((StatusCode::CREATED, Json(TokenResponse { token, user })))
}

/// `POST /api/auth/login`
pub async fn login(
    State(jwt): State<Jwt>,
    Valid(Json(input)): Valid<Json<LoginRequest>>,
) -> Result<Json<TokenResponse>> {
    let invalid = || Error::unauthorized("These credentials do not match our records.");
    let user: Option<User> = User::query().where_("email", input.email.to_lowercase()).first().await?;
    // `check_async` takes as long for an unknown email as for a wrong password,
    // so response times don't reveal who has an account.
    let hash = user.as_ref().map(|u| u.password_hash.clone());
    if !password::check_async(input.password, hash).await {
        return Err(invalid());
    }
    let user = user.ok_or_else(invalid)?;
    Ok(Json(TokenResponse { token: jwt.issue(&user.identity())?, user }))
}

/// `GET /api/me`: the logged-in user (`401` without a valid token).
pub async fn me(Auth(id): Auth) -> Result<Json<User>> {
    Ok(Json(User::find(id.id.parse::<i64>().unwrap_or_default()).await?))
}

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
    State(db): State<Db>,
    State(jwt): State<Jwt>,
    Valid(Json(input)): Valid<Json<RegisterRequest>>,
) -> Result<(StatusCode, Json<TokenResponse>)> {
    let hash = password::hash_async(input.password).await?;
    let user = User::create(
        &db,
        &json!({ "name": input.name, "email": input.email.to_lowercase(), "password_hash": hash, "role": "user" }),
    )
    .await?;
    let token = jwt.issue(&user.identity())?;
    Ok((StatusCode::CREATED, Json(TokenResponse { token, user })))
}

/// `POST /api/auth/login`
pub async fn login(
    State(db): State<Db>,
    State(jwt): State<Jwt>,
    Valid(Json(input)): Valid<Json<LoginRequest>>,
) -> Result<Json<TokenResponse>> {
    let invalid = || Error::unauthorized("These credentials do not match our records.");
    let user: User = User::query(&db).where_("email", input.email.to_lowercase()).first().await?.ok_or_else(invalid)?;
    if !password::verify_async(input.password, user.password_hash.clone()).await {
        return Err(invalid());
    }
    Ok(Json(TokenResponse { token: jwt.issue(&user.identity())?, user }))
}

/// `GET /api/me`: the logged-in user (`401` without a valid token).
pub async fn me(Auth(id): Auth, State(db): State<Db>) -> Result<Json<User>> {
    Ok(Json(User::find(&db, id.id.parse::<i64>().unwrap_or_default()).await?))
}

use crate::mail::{AccountExists, ResetPassword, VerifyEmail};
use crate::models::User;
use crate::requests::auth::*;
use chyabrung::prelude::*;

pub struct AuthController;

#[controller]
impl AuthController {
    async fn register(State(key): State<Key>, input: RegisterRequest) -> Result<Json<JsonValue>> {
        let email = input.email.to_lowercase();
        let allowed = rate_limit::attempt(&format!("register:{email}"), Limit::per_hour(5)).await?.is_ok();
        let password_hash = password::hash_async(input.password).await?;
        match User::query().where_("email", &email).first().await? {
            Some(user) if allowed => {
                let url = reset_url(&key, &user)?;
                Mail::to(&user.email).send_later(AccountExists { name: user.name, url })?;
            }
            Some(_) => {}
            None => {
                let user = User::create(&json!({ "name": input.name, "email": email, "password_hash": password_hash })).await?;
                send_verification(&key, &user)?;
            }
        }
        Ok(Json(json!({ "message": "Look in your inbox: we sent you an email to go on" })))
    }

    async fn login(session: Session, input: LoginRequest) -> Result<Json<JsonValue>> {
        let remember = input.remember;
        let user = check_login(input).await?;
        session.remember(remember)?;
        session.login(&user.identity())?;
        Ok(Json(json!({ "data": user })))
    }

    async fn token(tokens: Tokens, input: LoginRequest) -> Result<Json<TokenPair>> {
        let user = check_login(input).await?;
        Ok(Json(tokens.login(&user.identity()).await?))
    }

    async fn refresh_token(tokens: Tokens, input: RefreshTokenRequest) -> Result<Json<TokenPair>> {
        Ok(Json(tokens.refresh(&input.refresh_token, User::identity).await?))
    }

    async fn logout_token(tokens: Tokens, input: RefreshTokenRequest) -> Result<NoContent> {
        tokens.logout(&input.refresh_token).await?;
        Ok(NoContent)
    }

    async fn devices(_user: Auth, session: Session) -> Result<Json<JsonValue>> {
        Ok(Json(json!({ "data": session.devices().await? })))
    }

    async fn logout_device(_user: Auth, session: Session, Path(id): Path<String>) -> Result<NoContent> {
        session.logout_device(&id).await?;
        Ok(NoContent)
    }

    async fn me(user: Auth<User>) -> Json<JsonValue> {
        Json(json!({ "data": &*user }))
    }

    async fn logout(session: Session) -> NoContent {
        session.logout();
        NoContent
    }

    async fn logout_others(_user: Auth, session: Session, _input: LogoutOthersRequest) -> Result<NoContent> {
        session.logout_others().await?;
        Ok(NoContent)
    }

    async fn change_password(user: Auth<User>, session: Session, input: ChangePasswordRequest) -> Result<NoContent> {
        let mut user = user.refresh().await?;
        let hash = password::hash_async(input.password).await?;
        user.edit(|user| {
            user.password_hash = hash;
            Ok(())
        })
        .await?;
        session.logout_others().await?;
        Ok(NoContent)
    }

    async fn forgot_password(State(key): State<Key>, input: ForgotPasswordRequest) -> Result<Json<JsonValue>> {
        let email = input.email.to_lowercase();
        let allowed = rate_limit::attempt(&format!("forgot:{email}"), Limit::per_hour(5)).await?.is_ok();
        let user = User::query().where_("email", &email).first().await?;
        if let Some(user) = user.filter(|_| allowed) {
            let url = reset_url(&key, &user)?;
            Mail::to(&user.email).send_later(ResetPassword { name: user.name, url })?;
        }
        Ok(Json(json!({ "message": "If this email has an account, a link to choose a new password is on its way" })))
    }

    async fn reset_password(session: Session, State(key): State<Key>, input: ResetPasswordRequest) -> Result<NoContent> {
        let user = User::query().where_("id", input.id).first().await?;
        let valid = |user: &User| key.token_is_valid("reset-password", &[&user.id.to_string(), &user.password_hash], &input.token);
        let mut user = user.filter(valid).ok_or_else(expired_link)?;
        let hash = password::hash_async(input.password).await?;
        user.edit(|user| {
            user.password_hash = hash;
            user.email_verified_at = user.email_verified_at.or(Some(now().into()));
            Ok(())
        })
        .await?;
        session.logout_user(user.id).await?;
        rate_limit::clear(&format!("login:{}", user.email)).await?;
        Ok(NoContent)
    }

    async fn verify_email(State(key): State<Key>, Path((id, token)): Path<(i64, String)>) -> Result<Json<JsonValue>> {
        let user = User::query().where_("id", id).first().await?;
        let valid = |user: &User| key.token_is_valid("verify-email", &[&user.id.to_string(), &user.email], &token);
        let mut user = user.filter(valid).ok_or_else(expired_link)?;
        if user.email_verified_at.is_none() {
            user.edit(|user| {
                user.email_verified_at = Some(now().into());
                Ok(())
            })
            .await?;
        }
        Ok(Json(json!({ "message": "Your email is confirmed" })))
    }

    async fn resend_verification(State(key): State<Key>, input: ForgotPasswordRequest) -> Result<Json<JsonValue>> {
        let email = input.email.to_lowercase();
        let allowed = rate_limit::attempt(&format!("verify:{email}"), Limit::per_hour(5)).await?.is_ok();
        let user = User::query().where_("email", &email).first().await?;
        if let Some(user) = user.filter(|user| allowed && user.email_verified_at.is_none()) {
            send_verification(&key, &user)?;
        }
        Ok(Json(json!({ "message": "If this email waits to be confirmed, a new link is on its way" })))
    }
}

async fn check_login(input: LoginRequest) -> Result<User> {
    let email = input.email.to_lowercase();
    let attempts = format!("login:{email}");
    rate_limit::attempt(&attempts, Limit::per_hour(30)).await??;
    let user = User::query().where_("email", &email).first().await?;
    let hash = user.as_ref().map(|user| user.password_hash.clone());
    let invalid = || Error::unauthorized("The email or the password is wrong, or the email is not confirmed yet");
    if !password::check_async(input.password, hash).await {
        return Err(invalid());
    }
    let user = user.filter(|user| user.email_verified_at.is_some());
    let user = user.ok_or_else(invalid)?;
    rate_limit::clear(&attempts).await?;
    Ok(user)
}

fn expired_link() -> Error {
    Error::bad_request("This link has expired or was used already. Ask for a new one").with_code("link_expired")
}

fn reset_url(key: &Key, user: &User) -> Result<String> {
    let token = key.token("reset-password", &[&user.id.to_string(), &user.password_hash], 1.hour());
    absolute_url(&format!("/reset-password?id={}&token={token}", user.id))
}

fn send_verification(key: &Key, user: &User) -> Result<()> {
    let token = key.token("verify-email", &[&user.id.to_string(), &user.email], 24.hours());
    let url = absolute_url(&format!("/api/auth/verify-email/{}/{token}", user.id))?;
    Mail::to(&user.email).send_later(VerifyEmail { name: user.name.clone(), url })
}

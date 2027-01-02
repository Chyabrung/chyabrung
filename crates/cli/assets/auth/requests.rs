use chyabrung::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct RegisterRequest {
    #[validate(required, max = 255)]
    pub name: String,
    #[validate(required, email, max = 255, unique("users", "email", ignore_case))]
    pub email: String,
    #[validate(required, password, confirmed)]
    pub password: String,
    pub password_confirmation: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct LoginRequest {
    #[validate(required)]
    pub email: String,
    #[validate(required)]
    pub password: String,
    #[serde(default)]
    pub remember: bool,
}

#[derive(Debug, Deserialize, Validate)]
pub struct RefreshTokenRequest {
    #[validate(required)]
    pub refresh_token: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct ForgotPasswordRequest {
    #[validate(required, email)]
    pub email: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct ResetPasswordRequest {
    pub id: i64,
    #[validate(required)]
    pub token: String,
    #[validate(required, password, confirmed)]
    pub password: String,
    pub password_confirmation: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct ChangePasswordRequest {
    #[validate(required, current_password)]
    pub current_password: String,
    #[validate(required, password, confirmed, different(current_password))]
    pub password: String,
    pub password_confirmation: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct LogoutOthersRequest {
    #[validate(required, current_password)]
    pub password: String,
}

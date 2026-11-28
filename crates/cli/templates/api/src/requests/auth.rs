use chyabrung::prelude::*;

#[derive(Debug, Deserialize, Validate)]
pub struct RegisterRequest {
    #[validate(required, min = 2, max = 60)]
    pub name: String,
    #[validate(required, email)]
    pub email: String,
    #[validate(required, min = 8, max = 128, message = "Passwords need 8 to 128 characters.")]
    pub password: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct LoginRequest {
    #[validate(required, email)]
    pub email: String,
    #[validate(required, max = 128)]
    pub password: String,
}

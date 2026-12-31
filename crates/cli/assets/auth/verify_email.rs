use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct VerifyEmail {
    pub name: String,
    pub url: String,
}

impl Mailable for VerifyEmail {
    fn subject(&self) -> String {
        "Confirm your email".into()
    }
}

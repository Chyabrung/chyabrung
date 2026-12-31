use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct ResetPassword {
    pub name: String,
    pub url: String,
}

impl Mailable for ResetPassword {
    fn subject(&self) -> String {
        "Choose a new password".into()
    }
}

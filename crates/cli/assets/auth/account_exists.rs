use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct AccountExists {
    pub name: String,
    pub url: String,
}

impl Mailable for AccountExists {
    fn subject(&self) -> String {
        "You already have an account".into()
    }
}

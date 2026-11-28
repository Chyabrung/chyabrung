use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct WelcomeMail {
    pub name: String,
}

impl Mailable for WelcomeMail {
    fn subject(&self) -> String {
        format!("Welcome, {}!", self.name)
    }
}

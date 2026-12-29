use chyabrung::prelude::*;

#[derive(Deserialize, Validate)]
pub struct CodeRequest {
    #[validate(required, max = 20)]
    pub code: String,
}

pub fn routes(route: &mut Route) {
    route.view("/two-factor", "two_factor.login");
    route.post("/two-factor", login);
    route.get("/settings/two-factor", settings);
    route.post("/settings/two-factor", turn_on);
    route.post("/settings/two-factor/off", turn_off);
}

async fn settings(user: Auth) -> Result<View> {
    if TwoFactor::enabled(&user.id).await? {
        return Ok(view("two_factor.settings", data! { enabled: true }));
    }
    let account = user.name.as_deref().unwrap_or(&user.id);
    let setup = TwoFactor::setup(&user.id, account).await?;
    Ok(view("two_factor.settings", data! { enabled: false, qr: setup.qr, secret: setup.secret }))
}

async fn login(session: Session, input: CodeRequest) -> Result<Redirect> {
    TwoFactor::login(&session, &input.code).await?;
    Ok(Redirect::to("/"))
}

async fn turn_on(user: Auth, session: Session, input: CodeRequest) -> Result<Redirect> {
    let codes = TwoFactor::confirm(&user.id, &input.code).await?;
    session.flash("recovery_codes", &codes)?;
    Ok(Redirect::to("/settings/two-factor"))
}

async fn turn_off(user: Auth, input: CodeRequest) -> Result<Redirect> {
    TwoFactor::disable(&user.id, &input.code).await?;
    Ok(Redirect::to("/settings/two-factor"))
}

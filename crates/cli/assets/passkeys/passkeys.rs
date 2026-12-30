use chyabrung::prelude::*;

#[derive(Deserialize, Validate)]
pub struct LoginRequest {
    #[validate(required)]
    pub credential: String,
}

#[derive(Deserialize, Validate)]
pub struct PasskeyRequest {
    #[validate(required, max = 255)]
    pub name: String,
    #[validate(required)]
    pub credential: String,
}

pub fn routes(route: &mut Route) {
    route.view("/passkey", "passkeys.login");
    route.post("/passkey", login).middleware(Throttle::per_minute(20));
    route.post("/passkey/options", options).middleware(Throttle::per_minute(20));
    route.prefix("/settings/passkeys").middleware(require_login()).group(|route| {
        route.get("/", index);
        route.post("/", store);
        route.post("/options", setup);
        route.post("/{id}/remove", remove);
    });
}

async fn options() -> Result<Json<JsonValue>> {
    Ok(Json(Passkey::challenge().await?))
}

async fn login(session: Session, input: LoginRequest) -> Result<Redirect> {
    let user_id = Passkey::verify(&input.credential).await?;
    session.login(&Identity::new(user_id))?;
    Ok(Redirect::to("/"))
}

async fn index(user: Auth) -> Result<View> {
    let passkeys = Passkey::list(&user.id).await?;
    Ok(view("passkeys.settings", data! { passkeys }))
}

async fn setup(user: Auth) -> Result<Json<JsonValue>> {
    let account = user.name.as_deref().unwrap_or(&user.id);
    Ok(Json(Passkey::setup(&user.id, account).await?))
}

async fn store(user: Auth, session: Session, input: PasskeyRequest) -> Result<Redirect> {
    Passkey::confirm(&user.id, &input.name, &input.credential).await?;
    session.toast("Passkey added")?;
    Ok(Redirect::to("/settings/passkeys"))
}

async fn remove(user: Auth, Path(id): Path<i64>) -> Result<Redirect> {
    Passkey::remove(&user.id, id).await?;
    Ok(Redirect::to("/settings/passkeys"))
}

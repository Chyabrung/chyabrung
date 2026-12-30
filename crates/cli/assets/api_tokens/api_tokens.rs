use chyabrung::prelude::*;

#[derive(Deserialize, Validate)]
pub struct TokenRequest {
    #[validate(required, max = 255)]
    pub name: String,
    #[validate(one_of("30", "90", "365"))]
    pub days: String,
}

pub fn routes(route: &mut Route) {
    route.prefix("/settings/api-tokens").middleware(require_login()).group(|route| {
        route.get("/", index);
        route.post("/", store);
        route.post("/{id}/revoke", revoke);
    });
}

async fn index(user: Auth) -> Result<View> {
    let tokens = ApiToken::list(&user.id).await?;
    Ok(view("api_tokens.index", data! { tokens }))
}

async fn store(user: Auth, session: Session, input: TokenRequest) -> Result<Redirect> {
    let mut token = ApiToken::create(&user.id, input.name);
    if let Ok(days) = input.days.parse::<u64>() {
        token = token.expires_in(days.days());
    }
    session.flash("api_token", &token.await?.token)?;
    Ok(Redirect::to("/settings/api-tokens"))
}

async fn revoke(user: Auth, Path(id): Path<i64>) -> Result<Redirect> {
    ApiToken::revoke(&user.id, id).await?;
    Ok(Redirect::to("/settings/api-tokens"))
}

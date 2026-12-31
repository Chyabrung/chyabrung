use crate::models::User;
use chyabrung::prelude::*;

pub async fn verified(req: Request, next: Next) -> Result<Response> {
    let id = req.extensions().get::<Identity>().map(|user| user.id.clone());
    let id = id.ok_or_else(|| Error::unauthorized("Log in first"))?;
    if User::find(id).await?.email_verified_at.is_none() {
        return Err(Error::forbidden("Confirm your email first").with_code("email_not_verified"));
    }
    Ok(next(req).await)
}

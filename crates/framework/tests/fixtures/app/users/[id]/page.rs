use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    let id: i64 = cx.params()?;
    Ok(view! { <p>"User #" {id}</p> })
}

pub fn static_params() -> Vec<Vec<(&'static str, String)>> {
    vec![vec![("id", "1".to_string())]]
}

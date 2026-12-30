use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/hello", hello);
}

async fn hello() -> Json<JsonValue> {
    Json(json!({ "message": "Hello from {{app_name}}" }))
}

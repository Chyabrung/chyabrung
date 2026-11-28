use chyabrung::prelude::*;
use chyabrung::ui::Pages;

mod app_pages {
    chyabrung::ui::file_routes!();
}

pub fn routes(route: &mut Route) {
    route.post("/posts", crate::create_post);
}

pub fn pages() -> Pages {
    app_pages::pages().document(Document::new().title("{{app_name}}").title_template("%s · {{app_name}}"))
}

pub fn static_paths() -> Vec<String> {
    app_pages::pages().static_paths()
}

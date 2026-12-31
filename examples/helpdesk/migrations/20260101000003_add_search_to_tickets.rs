use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.search_index("tickets", &["subject", "body"]);
}

pub fn down(schema: &mut Schema) {
    schema.drop_search_index("tickets");
}

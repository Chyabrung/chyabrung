use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("api_tokens", |table| {
        table.id();
        table.string("user_id").index();
        table.string("name");
        table.string("token_hash").unique();
        table.text("permissions").nullable();
        table.timestamp("last_used_at").nullable();
        table.timestamp("expires_at").nullable();
        table.timestamp("created_at");
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("api_tokens");
}

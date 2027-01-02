use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("notifications", |table| {
        table.id();
        table.string("user_type");
        table.string("user_id");
        table.string("kind");
        table.text("data");
        table.timestamp("read_at").nullable();
        table.timestamp("created_at");
        table.index_on(&["user_type", "user_id", "read_at"]);
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("notifications");
}

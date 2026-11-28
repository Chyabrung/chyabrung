use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("posts", |table| {
        table.id();
        table.string("slug").unique();
        table.string("title");
        table.text("body");
        table.timestamp("created_at").nullable();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("posts");
}

use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("posts", |table| {
        table.id();
        table.string("slug").unique();
        table.string("title");
        table.text("body");
        table.timestamps();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("posts");
}

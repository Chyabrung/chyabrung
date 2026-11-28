use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("posts", |table| {
        table.id();
        table.foreign_id("user_id").constrained().cascade_on_delete();
        table.string("title");
        table.boolean("published").default(false);
        table.timestamps();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("posts");
}

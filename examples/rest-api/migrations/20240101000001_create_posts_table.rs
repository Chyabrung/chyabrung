use chyabrung::db::Schema;

/// Run the migration: create the `posts` table.
pub fn up(schema: &mut Schema) {
    schema.create("posts", |table| {
        table.id();
        table.foreign_id("user_id").constrained().cascade_on_delete().index(); // users.id
        table.string("title");
        table.text("body");
        table.boolean("published").default(false);
        table.timestamps();
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("posts");
}

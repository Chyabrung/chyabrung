use chyabrung::db::Schema;

/// Run the migration: create the `todos` table.
pub fn up(schema: &mut Schema) {
    schema.create("todos", |table| {
        table.id();
        table.string("title");
        table.boolean("done").default(false);
        table.timestamps();
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("todos");
}

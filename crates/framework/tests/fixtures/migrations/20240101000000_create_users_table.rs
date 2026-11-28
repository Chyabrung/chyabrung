use chyabrung::db::Schema;

/// Run the migration.
pub fn up(schema: &mut Schema) {
    schema.create("users", |table| {
        table.id();
        table.string("name");
        table.string("email").unique();
        table.timestamps();
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("users");
}

use chyabrung::db::Schema;

/// Run the migration: create the `tenants` table.
pub fn up(schema: &mut Schema) {
    schema.create("tenants", |table| {
        table.id();
        table.string_len("slug", 63).unique();
        table.string("name");
        table.timestamps();
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("tenants");
}

use chyabrung::db::Schema;

/// Run the migration: create the `projects` table.
pub fn up(schema: &mut Schema) {
    schema.create("projects", |table| {
        table.id();
        table.string("tenant_id").index();
        table.string("name");
        table.timestamps();
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("projects");
}

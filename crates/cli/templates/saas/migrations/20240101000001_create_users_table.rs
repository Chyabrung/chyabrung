use chyabrung::db::Schema;

/// Run the migration: create the `users` table.
pub fn up(schema: &mut Schema) {
    schema.create("users", |table| {
        table.id();
        table.string("tenant_id").index();
        table.string("name");
        table.string("email");
        table.string("password_hash");
        table.string_len("role", 20).default("member");
        table.timestamps();
        table.unique_on(&["tenant_id", "email"]);
    });
}

/// Reverse the migration.
pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("users");
}

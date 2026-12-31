use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("users", |table| {
        table.id();
        table.string("name");
        table.string("email").unique();
        table.string("password_hash");
        table.string("role").default("customer");
        table.timestamp("email_verified_at").nullable();
        table.timestamps();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("users");
}

use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("passkeys", |table| {
        table.id();
        table.string("user_id").index();
        table.string("name");
        table.string("handle");
        table.string("credential_hash").unique();
        table.text("credential");
        table.timestamp("last_used_at").nullable();
        table.timestamp("created_at");
    });
    schema.create("passkey_challenges", |table| {
        table.id();
        table.string("challenge").unique();
        table.string("user_id").nullable();
        table.text("state");
        table.big_integer("expires_at").index();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("passkey_challenges");
    schema.drop_if_exists("passkeys");
}

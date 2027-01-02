use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("sessions", |table| {
        table.string_len("id", 64).unique();
        table.string("user_id").nullable().index();
        table.text("data");
        table.string_len("refresh_hash", 64).nullable();
        table.boolean("ended").default(false);
        table.big_integer("last_active_at");
        table.big_integer("expires_at").index();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("sessions");
}

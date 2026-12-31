use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("two_factor", |table| {
        table.id();
        table.string("user_id").unique();
        table.text("secret");
        table.boolean("enabled").default(false);
        table.text("recovery_codes");
        table.big_integer("last_step").default(0);
        table.big_integer("attempts").default(0);
        table.big_integer("attempts_until").default(0);
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("two_factor");
}

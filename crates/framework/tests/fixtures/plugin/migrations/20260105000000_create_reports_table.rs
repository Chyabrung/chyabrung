use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("reports", |table| {
        table.id();
        table.string("title");
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("reports");
}

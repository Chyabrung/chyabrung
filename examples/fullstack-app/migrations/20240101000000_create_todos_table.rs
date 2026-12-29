use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("todos", |table| {
        table.id();
        table.string("title");
        table.boolean("done").default(false);
        table.timestamps();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("todos");
}

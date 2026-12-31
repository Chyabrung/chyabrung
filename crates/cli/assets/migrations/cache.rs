use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("cache", |table| {
        table.string("cache_key").primary();
        table.text("value");
        table.big_integer("expires_at").index();
    });
    schema.create("cache_locks", |table| {
        table.string("lock_key").primary();
        table.string("owner");
        table.big_integer("expires_at").index();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("cache_locks");
    schema.drop_if_exists("cache");
}

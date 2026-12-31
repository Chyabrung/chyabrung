use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.create("tickets", |table| {
        table.id();
        table.string("subject");
        table.text("body");
        table.string("priority");
        table.string("status").index();
        table.foreign_id("user_id").constrained().cascade_on_delete();
        table.foreign_id("agent_id").nullable().constrained_to("users").null_on_delete();
        table.timestamps();
    });
    schema.create("comments", |table| {
        table.id();
        table.foreign_id("ticket_id").constrained().cascade_on_delete();
        table.foreign_id("user_id").constrained().cascade_on_delete();
        table.text("body");
        table.timestamps();
    });
}

pub fn down(schema: &mut Schema) {
    schema.drop_if_exists("comments");
    schema.drop_if_exists("tickets");
}

use crate::Todo;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/todos", index);
    route.put("/todos/{id}", update);
}

async fn index() -> Result<Json<Vec<Todo>>> {
    Ok(Json(Todo::query().order_by_desc("id").get().await?))
}

#[derive(Deserialize, Validate)]
struct UpdateTodo {
    done: bool,
}

async fn update(Path(id): Path<i64>, input: UpdateTodo) -> Result<Json<Todo>> {
    let mut todo = Todo::find(id).await?;
    todo.done = input.done;
    todo.save().await?;
    Ok(Json(todo))
}

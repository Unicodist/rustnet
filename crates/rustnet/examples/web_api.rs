//! A minimal web API: `cargo run --example web_api --features aspnetcore`,
//! then `curl http://localhost:5000/todos` and `curl http://localhost:5000/healthz`.

use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Serialize, Clone)]
struct Todo {
    id: u32,
    title: String,
    done: bool,
}

#[derive(Deserialize)]
struct NewTodo {
    title: String,
    #[serde(default)]
    done: bool,
}

trait ITodoStore: Send + Sync {
    fn all(&self, done: Option<bool>) -> Vec<Todo>;
    fn find(&self, id: u32) -> Option<Todo>;
    fn add(&self, todo: NewTodo) -> Todo;
    fn remove(&self, id: u32) -> bool;
}

#[derive(Injectable)]
#[injectable(implements(dyn ITodoStore))]
struct TodoStore {
    logger: Logger<TodoStore>,
    #[inject(default)]
    last_id: AtomicU32,
    #[inject(default)]
    todos: std::sync::RwLock<Vec<Todo>>,
}

impl ITodoStore for TodoStore {
    fn all(&self, done: Option<bool>) -> Vec<Todo> {
        let todos = self.todos.read().unwrap();
        todos.iter().filter(|todo| done.is_none_or(|done| todo.done == done)).cloned().collect()
    }

    fn find(&self, id: u32) -> Option<Todo> {
        self.todos.read().unwrap().iter().find(|todo| todo.id == id).cloned()
    }

    fn add(&self, todo: NewTodo) -> Todo {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let todo = Todo { id, title: todo.title, done: todo.done };
        self.todos.write().unwrap().push(todo.clone());
        log_information!(self.logger, "Added todo {Id}: {Title}", id, &todo.title);
        todo
    }

    fn remove(&self, id: u32) -> bool {
        let mut todos = self.todos.write().unwrap();
        let count = todos.len();
        todos.retain(|todo| todo.id != id);
        todos.len() < count
    }
}

fn main() -> Result<()> {
    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    builder.services.add_singleton::<dyn ITodoStore, TodoStore>();
    builder.services.add_health_checks();
    builder.services.add_problem_details();
    let app = builder.build()?;

    // Errors are JSON: failures, and responses such as an unknown todo's 404.
    app.use_exception_handler().use_status_code_pages();

    // Middleware: every response says how long it took.
    app.use_(|context, next| async move {
        let started = std::time::Instant::now();
        let response = context.response();
        context.response().on_starting(move || async move {
            response.headers().set("X-Elapsed-Us", &started.elapsed().as_micros().to_string())
        })?;
        next.invoke(context).await
    });

    app.map_get("/", || "Try /todos");
    app.map_health_checks("/healthz");

    let todos = app.map_group("/todos");
    todos.map_get("/", |FromQuery(query): FromQuery<TodoFilter>, store: Arc<dyn ITodoStore>| {
        Json(store.all(query.done))
    });
    todos.map_get("/{id:int}", async |FromRoute(id): FromRoute<u32>, store: Arc<dyn ITodoStore>| {
        match store.find(id) {
            Some(todo) => Results::ok(todo),
            None => Results::not_found(),
        }
    });
    todos.map_post("/", async |FromBody(todo): FromBody<NewTodo>, store: Arc<dyn ITodoStore>| {
        let todo = store.add(todo);
        Results::created(format!("/todos/{}", todo.id), todo)
    });
    todos.map_delete(
        "/{id:int}",
        async |FromRoute(id): FromRoute<u32>, store: Arc<dyn ITodoStore>| {
            if store.remove(id) { Results::no_content() } else { Results::not_found() }
        },
    );

    app.run()
}

#[derive(Deserialize)]
struct TodoFilter {
    done: Option<bool>,
}

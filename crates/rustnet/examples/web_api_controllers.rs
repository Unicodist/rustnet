//! A web API with controllers:
//! `cargo run --example web_api_controllers --features aspnetcore`, then
//! `curl http://localhost:5000/api/todos`.

use rustnet::microsoft::asp_net_core::http::HttpResult;
use rustnet::microsoft::asp_net_core::mvc::filters::*;
use rustnet::microsoft::asp_net_core::mvc::type_filter;
use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

#[derive(Serialize, Clone)]
struct Todo {
    id: u32,
    title: String,
    due: Option<DateOnly>,
}

#[derive(Deserialize)]
struct NewTodo {
    title: String,
    due: Option<DateOnly>,
}

trait ITodoStore: Send + Sync {
    fn all(&self) -> Vec<Todo>;
    fn add(&self, todo: NewTodo) -> Todo;
    fn remove(&self, id: u32) -> bool;
}

#[derive(Injectable)]
#[injectable(implements(dyn ITodoStore))]
struct TodoStore {
    #[inject(default)]
    last_id: AtomicU32,
    #[inject(default)]
    todos: RwLock<Vec<Todo>>,
}

impl ITodoStore for TodoStore {
    fn all(&self) -> Vec<Todo> {
        self.todos.read().unwrap().clone()
    }

    fn add(&self, todo: NewTodo) -> Todo {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let todo = Todo { id, title: todo.title, due: todo.due };
        self.todos.write().unwrap().push(todo.clone());
        todo
    }

    fn remove(&self, id: u32) -> bool {
        let mut todos = self.todos.write().unwrap();
        let count = todos.len();
        todos.retain(|todo| todo.id != id);
        todos.len() < count
    }
}

/// Refuses a todo without a title.
struct TitleIsRequired;

impl IActionFilter for TitleIsRequired {
    fn on_action_executing(&self, context: &mut ActionExecutingContext) -> Result<()> {
        if context.action_arguments.get::<NewTodo>("todo")?.title.trim().is_empty() {
            context.result = Some(Results::validation_problem([("title", ["The title field is required."])]));
        }
        Ok(())
    }
}

/// Says how long each action took, in the log.
#[derive(Injectable)]
struct Timing {
    logger: Logger<Timing>,
}

impl IAsyncActionFilter for Timing {
    async fn on_action_execution_async(
        &self,
        context: &mut ActionExecutingContext,
        next: ActionExecutionDelegate<'_>,
    ) -> Result<()> {
        let started = Instant::now();
        let executed = next.invoke(context).await?;
        let action = executed.action_descriptor.action_name;
        log_information!(self.logger, "{Action} took {Elapsed} us", action, started.elapsed().as_micros() as u64);
        Ok(())
    }
}

#[derive(Injectable)]
struct TodosController {
    store: Arc<dyn ITodoStore>,
    logger: Logger<TodosController>,
}

#[api_controller]
#[route("api/[controller]")]
impl TodosController {
    /// `GET api/todos?due_before=2027-01-01&search=milk`
    #[http_get]
    async fn get_all(&self, due_before: Option<DateOnly>, search: Option<String>) -> Vec<Todo> {
        let mut todos = self.store.all();
        todos.retain(|todo| {
            due_before.is_none_or(|before| todo.due.is_some_and(|due| due < before))
                && search.as_ref().is_none_or(|search| todo.title.contains(search))
        });
        todos
    }

    /// `GET api/todos/5`
    #[http_get("{id:int}")]
    async fn get(&self, id: u32) -> ActionResult<Todo> {
        match self.store.all().into_iter().find(|todo| todo.id == id) {
            Some(todo) => todo.into(),
            None => Results::not_found().into(),
        }
    }

    /// `POST api/todos` with `{"title": "Buy milk"}`
    #[http_post]
    #[filter(TitleIsRequired)]
    async fn create(&self, todo: NewTodo) -> HttpResult {
        let todo = self.store.add(todo);
        log_information!(self.logger, "Added todo {Id}: {Title}", todo.id, &todo.title);
        Results::created(format!("/api/todos/{}", todo.id), todo)
    }

    /// `DELETE api/todos/5`
    #[http_delete("{id:int}")]
    async fn delete(&self, id: u32) -> HttpResult {
        if self.store.remove(id) { Results::no_content() } else { Results::not_found() }
    }
}

fn main() -> Result<()> {
    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    builder.services.add_controllers_with(|options| {
        options.filters.add(type_filter!(Timing));
    });
    builder.services.add_singleton::<dyn ITodoStore, TodoStore>();
    let app = builder.build()?;

    app.map_controllers();

    app.run()
}

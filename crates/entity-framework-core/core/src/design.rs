//! `Microsoft.EntityFrameworkCore.Design`: how `rustnet ef` gets the contexts of
//! an application.
//!
//! The command builds the application with the feature `design` and starts it
//! with a request in an environment variable. Once the application has built its
//! service provider, or created a context without one, the request is answered
//! and the process ends. So the options of a context are those that the
//! application gives it.

use std::any::type_name;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread;

use rustnet_extensions_dependency_injection_abstractions::{
    __private::ProviderBuiltCallback, IServiceProvider, ServiceCollection, ServiceProviderExt,
};
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use serde_json::{Map, Value, json};

use crate::context::{DbContext, IDbContext};
use crate::errors::short_name;

/// The variable with the request.
const REQUEST: &str = "RUSTNET_EF_REQUEST";
/// Changes when an older command can't work with this crate any more.
const VERSION: u64 = 1;

/// A command for a context.
struct Request {
    command: String,
    /// `--context`
    context: Option<String>,
    /// What the database provider needs to know.
    arguments: Map<String, Value>,
    /// The file for the answer.
    response: PathBuf,
}

impl Request {
    fn parse(text: &str) -> Result<Self> {
        let invalid = || Exception::format(format!("The value of the variable '{REQUEST}' isn't a request."));
        let request: Value = serde_json::from_str(text).map_err(|_| invalid())?;
        let text = |name: &str| request[name].as_str().map(str::to_owned);
        if request["version"] != VERSION {
            return Err(Exception::not_supported(
                "This version of 'rustnet ef' doesn't match the version of rustnet that the application uses. Update \
                 the older one of them.",
            ));
        }
        Ok(Self {
            command: text("command").ok_or_else(invalid)?,
            context: text("context"),
            arguments: request["arguments"].as_object().cloned().unwrap_or_default(),
            response: text("response").ok_or_else(invalid)?.into(),
        })
    }

    /// Answers the request on a thread of its own, because this one can belong
    /// to a runtime, and ends the process.
    fn answer(&self, work: impl FnOnce() -> Result<Value> + Send) -> ! {
        let result = thread::scope(|scope| scope.spawn(work).join());
        let response = match result {
            Ok(Ok(result)) => json!({ "result": result }),
            Ok(Err(error)) => {
                let messages: Vec<_> = std::iter::successors(Some(&error), |e| e.inner_exception()).collect();
                let messages: Vec<_> = messages.iter().map(|e| e.message()).collect();
                json!({ "error": messages.join("\n"), "details": error.to_string() })
            }
            // The panic hook has printed the message.
            Err(_) => json!({ "error": "The application panicked while it created the context." }),
        };
        if let Err(error) = std::fs::write(&self.response, response.to_string()) {
            eprintln!("Could not write the file '{}': {error}", self.response.display());
            std::process::exit(1);
        }
        std::process::exit(0)
    }
}

/// `EF.IsDesignTime`
pub(crate) fn is_design_time() -> bool {
    static IS_DESIGN_TIME: LazyLock<bool> = LazyLock::new(|| std::env::var_os(REQUEST).is_some());
    *IS_DESIGN_TIME
}

/// The request, the first time that this is called.
fn take_request() -> Option<Request> {
    static IS_TAKEN: AtomicBool = AtomicBool::new(false);
    if !is_design_time() || IS_TAKEN.swap(true, Ordering::Relaxed) {
        return None;
    }
    match Request::parse(&std::env::var(REQUEST).unwrap_or_default()) {
        Ok(request) => Some(request),
        Err(error) => {
            eprintln!("{}", error.message());
            std::process::exit(1);
        }
    }
}

/// A context that is registered in a container.
struct Registration {
    type_name: &'static str,
    create: fn(&dyn IServiceProvider) -> Result<Arc<dyn AsContext>>,
}

/// Keeps a context of any type.
trait AsContext: Send + Sync {
    fn as_context(&self) -> &DbContext;
}

impl<TContext: IDbContext> AsContext for TContext {
    fn as_context(&self) -> &DbContext {
        self.context()
    }
}

/// Lets commands find the context.
pub(crate) fn register<TContext: IDbContext>(services: &mut ServiceCollection) {
    services.try_add_singleton_instance(Arc::new(ProviderBuiltCallback(on_provider_built)));
    services.add_singleton_instance(Arc::new(Registration {
        type_name: type_name::<TContext>(),
        create: |services| Ok(services.get_required_service::<TContext>()?),
    }));
}

fn on_provider_built(services: &dyn IServiceProvider) {
    let Some(request) = take_request() else { return };
    request.answer(|| {
        let mut registrations = services.get_services::<Registration>()?;
        registrations.sort_by_key(|r| r.type_name);
        registrations.dedup_by_key(|r| r.type_name);
        let names: Vec<_> = registrations.iter().map(|r| r.type_name).collect();
        if request.command == "dbcontext list" {
            return Ok(list(&names));
        }
        let registration = &registrations[find(&names, request.context.as_deref())?];
        let scope = services.create_scope()?;
        let context = (registration.create)(scope.service_provider())?;
        block_on(context.as_context(), registration.type_name, &request)
    })
}

/// For applications without a container: the first context that they create.
pub(crate) fn on_context_created<TContext>(context: &DbContext) {
    let Some(request) = take_request() else { return };
    let name = type_name::<TContext>();
    request.answer(|| {
        if request.command == "dbcontext list" {
            return Ok(list(&[name]));
        }
        if let Some(requested) = request.context.as_deref().filter(|requested| !is_name_of(requested, name)) {
            return Err(Exception::invalid_operation(format!(
                "No DbContext named '{requested}' was found. The first context that the application created is \
                 '{name}'. Contexts that are registered with 'add_db_context' are all found."
            )));
        }
        block_on(context, name, &request)
    })
}

fn block_on(context: &DbContext, type_name: &str, request: &Request) -> Result<Value> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut result = runtime.block_on(execute(context, &request.command, &request.arguments))?;
    if let Some(result) = result.as_object_mut() {
        result.insert("context".to_owned(), type_name.into());
    }
    Ok(result)
}

/// Runs a command for a context, such as `migrations list`.
pub async fn execute(context: &DbContext, command: &str, arguments: &Map<String, Value>) -> Result<Value> {
    let database = context.database();
    let _operation = database.begin_operation()?;
    context.inner.database.design_command(command, arguments, &CancellationToken::default()).await
}

/// `DbContextOperations.GetContextTypes()`
fn list(names: &[&str]) -> Value {
    let contexts = names.iter().map(|name| {
        // The short name, unless others have it too.
        let is_unique = names.iter().filter(|other| short_name(other) == short_name(name)).count() == 1;
        json!({ "fullName": name, "safeName": if is_unique { short_name(name) } else { name }, "name": short_name(name) })
    });
    contexts.collect()
}

/// Whether `--context` can mean a type: its name, or as much of its path as it
/// takes.
fn is_name_of(requested: &str, name: &str) -> bool {
    let (requested, name) = (requested.to_ascii_lowercase(), name.to_ascii_lowercase());
    name.strip_suffix(requested.as_str()).is_some_and(|path| path.is_empty() || path.ends_with("::"))
}

/// `DbContextOperations.FindContextType(name)`
fn find(names: &[&str], requested: Option<&str>) -> Result<usize> {
    let found: Vec<_> = (0..names.len()).filter(|i| requested.is_none_or(|r| is_name_of(r, names[*i]))).collect();
    // One that is written out isn't meant to be the end of another.
    let exact = requested.and_then(|r| names.iter().position(|name| name.eq_ignore_ascii_case(r)));
    let error = match (&found[..], requested) {
        ([found], _) => return Ok(*found),
        _ if exact.is_some() => return Ok(exact.unwrap_or_default()),
        // DesignStrings.NoContextWithName, MultipleContexts and
        // MultipleContextsWithName
        ([], requested) => format!("No DbContext named '{}' was found.", requested.unwrap_or_default()),
        (_, None) => {
            let names: Vec<_> = names.iter().map(|name| format!("'{name}'")).collect();
            format!(
                "More than one DbContext was found. Specify which one to use with the '--context' option: {}.",
                names.join(", ")
            )
        }
        (_, Some(requested)) => format!(
            "More than one DbContext named '{requested}' was found. Specify which one to use by providing its fully \
             qualified name."
        ),
    };
    Err(Exception::invalid_operation(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_are_found_by_name() {
        let names = ["app::BlogContext", "app::data::UserContext", "app::other::UserContext"];
        let find = |requested| find(&names, requested).map_err(|e| e.message().to_owned());
        assert_eq!(find(Some("blogcontext")), Ok(0));
        assert_eq!(find(Some("data::UserContext")), Ok(1));
        assert_eq!(find(Some("app::other::UserContext")), Ok(2));
        assert_eq!(find(Some("Context")).unwrap_err(), "No DbContext named 'Context' was found.");
        assert!(find(Some("UserContext")).unwrap_err().starts_with("More than one DbContext named 'UserContext'"));
        assert!(find(None).unwrap_err().contains("'--context' option: 'app::BlogContext', "));
        assert_eq!(super::find(&["UserContext", "app::UserContext"], Some("UserContext")).unwrap(), 0);

        let list = list(&names);
        assert_eq!(list[0], json!({ "fullName": names[0], "safeName": "BlogContext", "name": "BlogContext" }));
        assert_eq!(list[1]["safeName"], names[1]);
    }

    #[test]
    fn requests() {
        let request = r#"{"version": 1, "command": "dbcontext info", "context": null, "response": "a.json"}"#;
        let request = Request::parse(request).unwrap();
        assert_eq!((request.command.as_str(), request.context), ("dbcontext info", None));
        assert!(request.arguments.is_empty());
        let error = |text| Request::parse(text).err().unwrap();
        assert!(error(r#"{"version": 2}"#).message().contains("doesn't match the version"));
        assert!(error("").message().contains("isn't a request"));
    }
}

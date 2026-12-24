//! `AddDbContext`, `AddDbContextFactory` and logging.

use std::sync::{Arc, Mutex};

use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_in_memory::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_logging::*;
use rustnet_system::Result;

#[derive(Entity, Default)]
struct Blog {
    id: i32,
    url: String,
}

#[derive(DbContext)]
struct BloggingContext {
    context: DbContext,
    blogs: DbSet<Blog>,
}

#[derive(Injectable)]
struct BlogService {
    db: Arc<BloggingContext>,
}

impl BlogService {
    async fn add(&self, url: &str) -> Result<i32> {
        let blog = self.db.blogs.add(Blog { url: url.into(), ..Default::default() })?.entity();
        self.db.save_changes_async().await?;
        let id = blog.read().id;
        Ok(id)
    }
}

fn root() -> InMemoryDatabaseRoot {
    InMemoryDatabaseRoot::new()
}

#[tokio::test]
async fn contexts_are_scoped() -> Result<()> {
    let root = root();
    let mut services = ServiceCollection::new();
    services.add_scoped::<BlogService, BlogService>();
    services
        .add_db_context::<BloggingContext>(move |o| o.use_in_memory_database_with("blogs", |o| o.database_root(&root)));
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    let first = scope.service_provider().get_required_service::<BloggingContext>()?;
    let service = scope.service_provider().get_required_service::<BlogService>()?;
    assert!(Arc::ptr_eq(&first, &service.db));
    assert_eq!(service.add("a").await?, 1);

    let scope = provider.create_scope();
    let second = scope.service_provider().get_required_service::<BloggingContext>()?;
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(second.blogs.find_async(1).await?.unwrap().read().url, "a");
    Ok(())
}

#[tokio::test]
async fn factories_create_independent_contexts() -> Result<()> {
    let root = root();
    let mut services = ServiceCollection::new();
    services.add_singleton_instance(Arc::new("from the container".to_owned()));
    services.add_db_context_factory_with_services::<BloggingContext>(move |services, options| {
        let name = services.get_required_service::<String>()?;
        options.use_in_memory_database_with(name.as_str(), |o| o.database_root(&root));
        Ok(())
    });
    let provider = services.build_service_provider()?;
    let factory = provider.get_required_service::<dyn IDbContextFactory<BloggingContext>>()?;
    let (a, b) = (factory.create_db_context()?, factory.create_db_context()?);
    a.blogs.add(Blog::default())?;
    a.save_changes_async().await?;
    assert_eq!(b.blogs.to_list_async().await?.count(), 1);
    // The context itself is registered too.
    let scope = provider.create_scope();
    assert!(scope.service_provider().get_service::<BloggingContext>()?.is_some());
    Ok(())
}

#[derive(DbContext)]
struct ConfiguringContext {
    context: DbContext,
    blogs: DbSet<Blog>,
}

impl ConfiguringContext {
    fn on_configuring(options: &mut DbContextOptionsBuilder) -> Result<()> {
        if !options.is_configured() {
            options.use_in_memory_database("on_configuring").enable_sensitive_data_logging();
        }
        Ok(())
    }
}

#[tokio::test]
async fn on_configuring_can_choose_the_provider() -> Result<()> {
    let db = ConfiguringContext::new(DbContextOptions::default())?;
    assert!(db.options().is_sensitive_data_logging_enabled());
    db.blogs.add(Blog::default())?;
    assert_eq!(db.save_changes_async().await?, 1);
    let configured = DbContextOptionsBuilder::new().use_in_memory_database("elsewhere").options();
    assert!(!ConfiguringContext::new(configured)?.options().is_sensitive_data_logging_enabled());
    Ok(())
}

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<String>>>);

struct LinesLogger(Lines, String);

impl ILogger for LinesLogger {
    fn log(&self, level: LogLevel, _: EventId, state: &dyn LogState, _: Option<&rustnet_system::Exception>) {
        self.0.0.lock().unwrap().push(format!("{level:?} {} {state}", self.1));
    }

    fn is_enabled(&self, _: LogLevel) -> bool {
        true
    }

    fn begin_scope(&self, _: Arc<dyn LogState + Send + Sync>) -> LoggerScope {
        LoggerScope::none()
    }
}

impl ILoggerProvider for Lines {
    fn create_logger(&self, category: &str) -> Arc<dyn ILogger> {
        Arc::new(LinesLogger(self.clone(), category.to_owned()))
    }
}

#[tokio::test]
async fn contexts_log_to_the_application() -> Result<()> {
    let lines = Lines::default();
    let (root, provider) = (root(), lines.clone());
    let mut services = ServiceCollection::new();
    services
        .add_logging(move |l| l.add_provider_instance(Arc::new(provider.clone())).set_minimum_level(LogLevel::Debug));
    services
        .add_db_context::<BloggingContext>(move |o| o.use_in_memory_database_with("log", |o| o.database_root(&root)));
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    let db = scope.service_provider().get_required_service::<BloggingContext>()?;
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;
    db.blogs.add(Blog { id: 1, ..Default::default() }).unwrap_err();
    let lines = lines.0.lock().unwrap();
    assert!(lines[0].starts_with("Debug Microsoft.EntityFrameworkCore.Infrastructure Entity Framework Core"));
    assert_eq!(
        lines[1..],
        [
            "Debug Microsoft.EntityFrameworkCore.Update SaveChanges starting for 'BloggingContext'.",
            "Debug Microsoft.EntityFrameworkCore.Update SaveChanges completed for 'BloggingContext' with 1 entities \
             written to the database.",
        ]
    );
    Ok(())
}

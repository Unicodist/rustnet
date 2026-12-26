//! `EntityFrameworkServiceCollectionExtensions`

use std::fmt;
use std::sync::Arc;

use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceCollection, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::ILoggerFactory;
use rustnet_system::Result;

use crate::context::IDbContext;
use crate::options::{DbContextOptions, DbContextOptionsBuilder};

/// `IDbContextFactory<TContext>`: creates contexts for code that needs more
/// than one, or that has no scope, such as a background service. Register it
/// with [`add_db_context_factory`](EntityFrameworkServiceCollectionExtensions::add_db_context_factory).
pub trait IDbContextFactory<TContext>: Send + Sync {
    /// `CreateDbContext()`: a new context, which the caller owns.
    fn create_db_context(&self) -> Result<TContext>;
}

struct DbContextFactory<TContext>(Arc<DbContextOptions<TContext>>);

impl<TContext: IDbContext> IDbContextFactory<TContext> for DbContextFactory<TContext> {
    fn create_db_context(&self) -> Result<TContext> {
        TContext::from_options((*self.0).clone())
    }
}

impl<TContext> fmt::Debug for DbContextFactory<TContext> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DbContextFactory").field(&self.0).finish()
    }
}

/// `EntityFrameworkServiceCollectionExtensions`: registers contexts. Bring
/// the trait into scope to get the methods.
pub trait EntityFrameworkServiceCollectionExtensions {
    /// `AddDbContext<TContext>(options => ...)`: registers the context as a
    /// scoped service, so all services of a scope share one. The context logs
    /// to the application's `ILoggerFactory` if there is one.
    ///
    /// ```
    /// # use rustnet_entity_framework_core::*;
    /// # use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
    /// # #[derive(Entity)]
    /// # struct Blog { blog_id: i32, url: String }
    /// # #[derive(DbContext)]
    /// # struct BloggingContext { context: DbContext, blogs: DbSet<Blog> }
    /// let mut services = ServiceCollection::new();
    /// services.add_db_context::<BloggingContext>(|options| {
    ///     // options.use_in_memory_database("blogs")
    ///     options.enable_sensitive_data_logging()
    /// });
    /// ```
    fn add_db_context<TContext: IDbContext>(
        &mut self,
        configure: impl Fn(&mut DbContextOptionsBuilder) -> &mut DbContextOptionsBuilder + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_db_context_with_services::<TContext>(move |_, options| {
            configure(options);
            Ok(())
        })
    }

    /// `AddDbContext<TContext>((services, options) => ...)`: like
    /// [`add_db_context`](Self::add_db_context), with options that depend on
    /// other services, such as the configuration.
    fn add_db_context_with_services<TContext: IDbContext>(
        &mut self,
        configure: impl Fn(&dyn IServiceProvider, &mut DbContextOptionsBuilder) -> Result<()> + Send + Sync + 'static,
    ) -> &mut Self;

    /// `AddDbContextFactory<TContext>(options => ...)`: registers an
    /// [`IDbContextFactory<TContext>`](IDbContextFactory) as a singleton, and
    /// the context itself as a scoped service.
    fn add_db_context_factory<TContext: IDbContext>(
        &mut self,
        configure: impl Fn(&mut DbContextOptionsBuilder) -> &mut DbContextOptionsBuilder + Send + Sync + 'static,
    ) -> &mut Self {
        self.add_db_context_factory_with_services::<TContext>(move |_, options| {
            configure(options);
            Ok(())
        })
    }

    /// `AddDbContextFactory<TContext>((services, options) => ...)`. The
    /// services are those of the root provider, because the options are a
    /// singleton.
    fn add_db_context_factory_with_services<TContext: IDbContext>(
        &mut self,
        configure: impl Fn(&dyn IServiceProvider, &mut DbContextOptionsBuilder) -> Result<()> + Send + Sync + 'static,
    ) -> &mut Self;
}

fn create_options<TContext>(
    services: &dyn IServiceProvider,
    configure: impl Fn(&dyn IServiceProvider, &mut DbContextOptionsBuilder) -> Result<()>,
) -> Result<Arc<DbContextOptions<TContext>>> {
    let mut builder = DbContextOptionsBuilder::new();
    if let Some(factory) = services.get_service::<dyn ILoggerFactory>()? {
        builder.use_logger_factory(factory);
    }
    configure(services, &mut builder)?;
    Ok(Arc::new(builder.options()))
}

fn add_context<TContext: IDbContext>(services: &mut ServiceCollection) {
    #[cfg(feature = "design")]
    crate::design::register::<TContext>(services);
    services.try_add_scoped_factory::<TContext, _>(|services| {
        let options = services.get_required_service::<DbContextOptions<TContext>>()?;
        Ok(Arc::new(TContext::from_options((*options).clone())?))
    });
}

impl EntityFrameworkServiceCollectionExtensions for ServiceCollection {
    fn add_db_context_with_services<TContext: IDbContext>(
        &mut self,
        configure: impl Fn(&dyn IServiceProvider, &mut DbContextOptionsBuilder) -> Result<()> + Send + Sync + 'static,
    ) -> &mut Self {
        self.try_add_scoped_factory::<DbContextOptions<TContext>, _>(move |services| {
            create_options(services, &configure)
        });
        add_context::<TContext>(self);
        self
    }

    fn add_db_context_factory_with_services<TContext: IDbContext>(
        &mut self,
        configure: impl Fn(&dyn IServiceProvider, &mut DbContextOptionsBuilder) -> Result<()> + Send + Sync + 'static,
    ) -> &mut Self {
        self.try_add_singleton_factory::<DbContextOptions<TContext>, _>(move |services| {
            create_options(services, &configure)
        });
        self.try_add_singleton_factory::<dyn IDbContextFactory<TContext>, _>(|services| {
            Ok(Arc::new(DbContextFactory::<TContext>(services.get_required_service()?)))
        });
        add_context::<TContext>(self);
        self
    }
}

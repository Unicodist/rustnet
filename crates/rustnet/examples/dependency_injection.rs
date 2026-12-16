//! How rustnet packages plug into `ServiceCollection`, the .NET way.
//!
//! The two modules below stand in for separate crates (NuGet packages): a
//! logging package and an EF Core-style data package. Each one only depends
//! on the DI abstractions and adds an extension trait with an `add_*`
//! method. The app at the bottom composes them like a C# `Program.cs`:
//!
//! ```csharp
//! var services = new ServiceCollection();
//! services.AddLogging();
//! services.AddDbContext<ShopContext>(o => o.UseConnectionString("Data Source=shop.db"));
//! services.AddScoped<IOrderService, OrderService>();
//! using var provider = services.BuildServiceProvider(validateScopes: true);
//! using var scope = provider.CreateScope();
//! scope.ServiceProvider.GetRequiredService<IOrderService>().PlaceOrder("book");
//! ```
//!
//! Run with `cargo run --example dependency_injection`.

use rustnet::prelude::*;
use std::sync::{Arc, Mutex};

/// Stand-in for a `rustnet-extensions-logging` crate.
mod logging {
    use rustnet::microsoft::extensions::dependency_injection::abstractions::*;
    use std::sync::Arc;

    pub trait ILogger: Send + Sync {
        fn log(&self, message: &str);
    }

    struct ConsoleLogger;
    impl ILogger for ConsoleLogger {
        fn log(&self, message: &str) {
            println!("info: {message}");
        }
    }

    /// `LoggingServiceCollectionExtensions`
    pub trait LoggingServiceCollectionExtensions {
        /// `services.AddLogging()`: safe to call from several packages.
        fn add_logging(&mut self) -> &mut Self;
    }

    impl LoggingServiceCollectionExtensions for ServiceCollection {
        fn add_logging(&mut self) -> &mut Self {
            self.try_add_singleton_factory::<dyn ILogger, _>(|_| Ok(Arc::new(ConsoleLogger)))
        }
    }
}

/// Stand-in for a `rustnet-entity-framework-core` crate.
mod efcore {
    use rustnet::microsoft::extensions::dependency_injection::abstractions::*;
    use std::sync::Arc;

    /// `DbContextOptions<TContext>`
    pub struct DbContextOptions {
        pub connection_string: String,
    }

    /// `DbContextOptionsBuilder`
    #[derive(Default)]
    pub struct DbContextOptionsBuilder {
        connection_string: Option<String>,
    }

    impl DbContextOptionsBuilder {
        pub fn use_connection_string(&mut self, cs: &str) -> &mut Self {
            self.connection_string = Some(cs.to_owned());
            self
        }
    }

    /// Implemented by an app's `DbContext` subclass.
    pub trait DbContext: Send + Sync + Sized + 'static {
        fn new(options: Arc<DbContextOptions>, services: &dyn IServiceProvider) -> rustnet::system::Result<Self>;
    }

    /// `EntityFrameworkServiceCollectionExtensions`
    pub trait EntityFrameworkServiceCollectionExtensions {
        /// `services.AddDbContext<TContext>(options => ...)`: options are a
        /// singleton, the context is scoped (one unit of work per scope).
        fn add_db_context<TContext: DbContext>(
            &mut self,
            configure: impl FnOnce(&mut DbContextOptionsBuilder),
        ) -> &mut Self;
    }

    impl EntityFrameworkServiceCollectionExtensions for ServiceCollection {
        fn add_db_context<TContext: DbContext>(
            &mut self,
            configure: impl FnOnce(&mut DbContextOptionsBuilder),
        ) -> &mut Self {
            let mut builder = DbContextOptionsBuilder::default();
            configure(&mut builder);
            let options =
                Arc::new(DbContextOptions { connection_string: builder.connection_string.unwrap_or_default() });
            self.add_singleton_instance::<DbContextOptions>(options).add_scoped_factory::<TContext, _>(|sp| {
                let options = sp.get_required_service::<DbContextOptions>()?;
                Ok(Arc::new(TContext::new(options, sp)?))
            })
        }
    }
}

// ----- The application -----

use efcore::{DbContext, DbContextOptions, EntityFrameworkServiceCollectionExtensions};
use logging::{ILogger, LoggingServiceCollectionExtensions};

struct ShopContext {
    connection: String,
    orders: Mutex<Vec<String>>,
}

impl DbContext for ShopContext {
    fn new(options: Arc<DbContextOptions>, _: &dyn IServiceProvider) -> rustnet::system::Result<Self> {
        Ok(Self { connection: options.connection_string.clone(), orders: Mutex::new(Vec::new()) })
    }
}

trait IOrderService: Send + Sync {
    fn place_order(&self, item: &str) -> usize;
}

#[derive(Injectable)]
#[injectable(implements(dyn IOrderService))]
struct OrderService {
    db: Arc<ShopContext>,
    logger: Arc<dyn ILogger>,
}

impl IOrderService for OrderService {
    fn place_order(&self, item: &str) -> usize {
        let mut orders = self.db.orders.lock().unwrap();
        orders.push(item.to_owned());
        self.logger.log(&format!("ordered {item} via {}", self.db.connection));
        orders.len()
    }
}

fn main() -> rustnet::system::Result<()> {
    let mut services = ServiceCollection::new();
    services
        .add_logging()
        .add_db_context::<ShopContext>(|o| {
            o.use_connection_string("Data Source=shop.db");
        })
        .add_scoped::<dyn IOrderService, OrderService>();

    let provider = services.build_service_provider_with_options(ServiceProviderOptions::STRICT)?;

    {
        let scope = provider.create_scope();
        let orders = scope.get_required_service::<dyn IOrderService>()?;
        orders.place_order("book");
        // Same scope, same DbContext: the unit of work sees both orders.
        assert_eq!(scope.get_required_service::<dyn IOrderService>()?.place_order("pen"), 2);
    }

    // A new scope gets a fresh DbContext.
    let scope = provider.create_scope();
    assert_eq!(scope.get_required_service::<dyn IOrderService>()?.place_order("lamp"), 1);
    Ok(())
}

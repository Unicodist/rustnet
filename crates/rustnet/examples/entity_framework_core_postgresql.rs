//! Entity Framework Core with a PostgreSQL database: money as `Decimal`, a
//! query, two users who change the same row, and an error of the database.
//!
//! ```csharp
//! var services = new ServiceCollection();
//! services.AddDbContext<ShopContext>(options => options.UseNpgsql(connectionString));
//! ```
//!
//! Needs a server, for example
//! `docker run -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgres`. Then run
//! `cargo run --example entity_framework_core_postgresql --features efcore-postgresql,logging-console`.
//! Another server goes in the variable `CONNECTION_STRING`. The database is
//! created, and deleted at the end.

use rustnet::microsoft::entity_framework_core::{PostgresErrorCodes, PostgresExceptionExtensions};
use rustnet::prelude::*;
use rustnet::system::{Decimal, decimal};

/// `class Product { public int ProductId { get; set; } ... }`
#[derive(Debug, Entity, Default)]
struct Product {
    product_id: i32,
    #[max_length(20)]
    name: String,
    #[precision(18, 2)]
    price: Decimal,
    /// `[Timestamp]`: the version that PostgreSQL keeps of every row.
    #[timestamp]
    version: u32,
}

/// `class ShopContext : DbContext`
#[derive(DbContext)]
struct ShopContext {
    context: DbContext,
    products: DbSet<Product>,
}

fn product(name: &str, price: Decimal) -> Product {
    Product { name: name.into(), price, ..Default::default() }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let connection_string = std::env::var("CONNECTION_STRING")
        .unwrap_or_else(|_| "Host=localhost;Database=rustnet_shop;Username=postgres;Password=postgres".into());
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| logging.add_console().set_minimum_level(LogLevel::Information))
        .add_db_context::<ShopContext>(move |options| options.use_npgsql(connection_string.as_str()));
    let provider = services.build_service_provider()?;
    let scope = provider.create_scope();
    let db = scope.service_provider().get_required_service::<ShopContext>()?;
    if !db.database().ensure_created_async().await? {
        return Err(Exception::invalid_operation("The database exists already, and may be of somebody else."));
    }
    println!("{}", db.database().generate_create_script()?);

    db.products.add_range([
        product("Lamp", decimal!(19.99)),
        product("Chair", decimal!(49.50)),
        product("Pen", decimal!(0.10)),
    ])?;
    db.save_changes_async().await?; // one round trip

    // Exact, and calculated by the database.
    println!("All: {}", db.products.sum_async(|p| p.price).await?);
    let cheap = db.products.where_(|p| (p.price * 2).lt(50)).order_by(|p| p.name);
    for product in &cheap.to_list_async().await? {
        println!("{:?}", product.read());
    }

    // Two users change the same product; the second one is told.
    let other_scope = provider.create_scope();
    let other = other_scope.service_provider().get_required_service::<ShopContext>()?;
    let theirs = other.products.first_where_async(|p| p.name.eq("Lamp")).await?;
    let mine = db.products.first_where_async(|p| p.name.eq("Lamp")).await?;
    theirs.write().price = decimal!(17.99);
    other.save_changes_async().await?;
    mine.write().price = decimal!(21.99);
    if let Err(ex) = db.save_changes_async().await {
        println!("{}", ex.message());
    }

    other.products.add(product("A name that is too long", Decimal::ONE))?;
    if let Err(ex) = other.save_changes_async().await {
        let inner = ex.inner_exception().expect("the error of the database");
        assert_eq!(inner.sql_state(), Some(PostgresErrorCodes::STRING_DATA_RIGHT_TRUNCATION));
        println!("{}", inner.message());
    }

    db.database().ensure_deleted_async().await?;
    Ok(())
}

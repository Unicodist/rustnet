//! Entity Framework Core: a context from the container, change tracking, queries and a
//! concurrency conflict.
//!
//! ```csharp
//! var services = new ServiceCollection();
//! services.AddDbContext<ShopContext>(options => options.UseInMemoryDatabase("shop"));
//! ```
//!
//! Run with `cargo run --example entity_framework_core --features efcore-in-memory,logging-console`.

use rustnet::prelude::*;

/// `class Product { public int ProductId { get; set; } ... }`
#[derive(Debug, Entity, Default)]
struct Product {
    product_id: i32,
    #[max_length(100)]
    name: String,
    price: f64,
    #[concurrency_check]
    stock: i32,
}

/// `class ShopContext : DbContext`
#[derive(DbContext)]
struct ShopContext {
    context: DbContext,
    products: DbSet<Product>,
}

impl ShopContext {
    /// `protected override void OnModelCreating(ModelBuilder model)`
    fn on_model_creating(model: &mut ModelBuilder) -> Result<()> {
        model.entity_with::<Product>(|product| {
            product.to_table("catalog");
            product.property(|p| p.name).has_column_name("product_name");
        });
        Ok(())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut services = ServiceCollection::new();
    services
        .add_logging(|logging| logging.add_console().set_minimum_level(LogLevel::Debug))
        .add_db_context::<ShopContext>(|options| options.use_in_memory_database("shop"));
    let provider = services.build_service_provider()?;

    // One scope is one unit of work, such as a web request.
    let scope = provider.create_scope();
    let db = scope.service_provider().get_required_service::<ShopContext>()?;
    db.products.add_range([
        Product { name: "Lamp".into(), price: 30.0, stock: 4, ..Default::default() },
        Product { name: "Desk".into(), price: 250.0, stock: 1, ..Default::default() },
    ])?;
    println!("Saved {} products", db.save_changes_async().await?);

    // The context finds out what changed and writes only that.
    let lamp = db.products.find_async(1).await?.expect("saved above");
    lamp.write().price = 25.0;
    println!("{:?}", db.entry(&lamp)?);

    // Somebody else sells a lamp in the meantime.
    let other_scope = provider.create_scope();
    let other = other_scope.service_provider().get_required_service::<ShopContext>()?;
    let same_lamp = other.products.find_async(1).await?.expect("saved above");
    same_lamp.write().stock -= 1;
    other.save_changes_async().await?;

    match db.save_changes_async().await {
        Err(ex) if ex.is(&ExceptionKind::DbUpdateConcurrencyException) => {
            println!("Conflict: {}", ex.message());
            for entry in db.failed_entries(&ex).iter().filter_map(|e| e.downcast::<Product>()) {
                entry.reload_async().await?;
            }
            lamp.write().price = 25.0;
            db.save_changes_async().await?;
        }
        result => drop(result?),
    }

    // db.Products.AsNoTracking().Where(p => p.Price < 100 && p.Name.Contains("a")).OrderBy(p => p.Name)
    let cheap = db.products.as_no_tracking().where_(|p| p.price.lt(100.0).and(p.name.contains("a")));
    for product in &cheap.order_by(|p| p.name).to_list_async().await? {
        println!("{product:?}");
    }
    println!("{} in stock", db.products.sum_async(|p| p.stock).await?);
    Ok(())
}

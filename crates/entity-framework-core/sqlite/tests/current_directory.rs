//! In a process of its own, because the current directory belongs to all tests
//! of one.

mod common;

use common::TempDatabase;
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_sqlite::*;
use rustnet_system::Result;

#[derive(Entity, Default)]
struct Blog {
    blog_id: i32,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
}

#[tokio::test]
async fn a_relative_path_follows_the_current_directory() -> Result<()> {
    let original = std::env::current_dir().unwrap();
    let (first, second) = (TempDatabase::new(), TempDatabase::new());
    let options: DbContextOptions<Db> = DbContextOptionsBuilder::new().use_sqlite("Data Source=test.db").options();
    for database in [&first, &second] {
        std::env::set_current_dir(database.path().parent().unwrap()).unwrap();
        let db = Db::new(options.clone())?;
        assert!(db.database().ensure_created_async().await?);
        db.blogs.add(Blog::default())?;
        db.save_changes_async().await?;
        assert_eq!(database.count("blogs"), 1);
    }
    std::env::set_current_dir(original).unwrap();
    SqliteConnection::clear_all_pools_async().await;
    Ok(())
}

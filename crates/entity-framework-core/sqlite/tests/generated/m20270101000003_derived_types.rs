use crate::rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder};
use crate::rustnet::system::Result;

pub struct DerivedTypes;

impl Migration for DerivedTypes {
    fn id(&self) -> &str {
        "20270101000003_DerivedTypes"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.add_column::<Option<i32>>("score", "articles");
        migration.add_column::<Option<i32>>("about_id", "articles");
        migration.add_column::<Option<String>>("link", "articles").max_length(300);

        migration.add_column::<String>("discriminator", "articles")
            .max_length(8)
            .default_value("Article");

        migration.create_index("IX_articles_link", "articles", "link");
        migration.create_index("IX_articles_about_id", "articles", "about_id");
        migration.add_foreign_key("FK_articles_blogs_about_id", "articles", "about_id", "blogs", "blog_id");
        Ok(())
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_foreign_key("FK_articles_blogs_about_id", "articles");
        migration.drop_index("IX_articles_link", "articles");
        migration.drop_index("IX_articles_about_id", "articles");
        migration.drop_column("score", "articles");
        migration.drop_column("about_id", "articles");
        migration.drop_column("link", "articles");
        migration.drop_column("discriminator", "articles");
        Ok(())
    }
}

use crate::rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder, ReferentialAction};
use crate::rustnet::system::Result;

pub struct InitialCreate;

impl Migration for InitialCreate {
    fn id(&self) -> &str {
        "20270101000000_InitialCreate"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.create_table("blogs", |table| {
            table.column::<i32>("blog_id").identity();
            table.column::<String>("url").max_length(100);
            table.column::<Option<i32>>("rating");
            table.column::<Option<String>>("note");
            table.primary_key("PK_blogs", "blog_id");
        });

        migration.create_table("posts", |table| {
            table.column::<i32>("post_id").identity();
            table.column::<Option<String>>("title");
            table.column::<i32>("blog_id");
            table.primary_key("PK_posts", "post_id");
            table.foreign_key("FK_posts_blogs_blog_id", "blog_id", "blogs", "blog_id")
                .on_delete(ReferentialAction::Cascade);
        });

        migration.create_index("IX_blogs_url", "blogs", "url").unique();
        migration.create_index("IX_posts_blog_id", "posts", "blog_id");
        Ok(())
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_table("posts");
        migration.drop_table("blogs");
        Ok(())
    }
}

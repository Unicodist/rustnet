use crate::rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder, ReferentialAction, TableName};
use crate::rustnet::system::{DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, Guid, Result, TimeOnly, TimeSpan, decimal};

pub struct OtherTables;

impl Migration for OtherTables {
    fn id(&self) -> &str {
        "20270101000002_OtherTables"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.ensure_schema("words");
        migration.rename_table("posts", "articles");
        migration.rename_column("rating", "blogs", "stars");
        migration.drop_foreign_key("FK_posts_blogs_blog_id", "articles");
        migration.drop_table("everything");
        migration.drop_index("IX_blogs_address", "blogs");
        migration.drop_index("IX_best", "blogs");
        migration.drop_primary_key("PK_posts", "articles");
        migration.rename_index("IX_posts_blog_id", "articles", "IX_articles_blog_id");
        migration.add_column::<Option<i32>>("best_id", "blogs");
        migration.add_primary_key("PK_articles", "articles", "post_id");

        migration.create_table(TableName::with_schema("tags", "words"), |table| {
            table.column::<String>("language");
            table.column::<String>("name");
            table.column::<Option<String>>("parent_language");
            table.column::<Option<String>>("parent_name");
            table.primary_key("PK_tags", ["language", "name"]);
            table.foreign_key("FK_tags_tags_parent_language_parent_name", ["parent_language", "parent_name"], TableName::with_schema("tags", "words"), ["language", "name"])
                .on_delete(ReferentialAction::Restrict);
        });

        migration.create_index("IX_tags_parent_language_parent_name", TableName::with_schema("tags", "words"), ["parent_language", "parent_name"]);
        migration.create_index("IX_blogs_best_id", "blogs", "best_id");
        migration.add_foreign_key("FK_blogs_articles_best_id", "blogs", "best_id", "articles", "post_id");
        migration.add_foreign_key("FK_articles_blogs_blog_id", "articles", "blog_id", "blogs", "blog_id");
        Ok(())
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.rename_column("stars", "blogs", "rating");
        migration.rename_table("articles", "posts");
        migration.drop_foreign_key("FK_blogs_articles_best_id", "blogs");
        migration.drop_foreign_key("FK_articles_blogs_blog_id", "posts");
        migration.drop_table(TableName::with_schema("tags", "words"));
        migration.drop_index("IX_blogs_best_id", "blogs");
        migration.drop_primary_key("PK_articles", "posts");
        migration.drop_column("best_id", "blogs");
        migration.rename_index("IX_articles_blog_id", "posts", "IX_posts_blog_id");
        migration.add_primary_key("PK_posts", "posts", "post_id");

        let default_value = Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e")?;
        let default_value_2 = DateTime::new_hms(2026, 2, 3, 4, 5, 6)?.specify_kind(DateTimeKind::Utc);
        let default_value_3 = DateTime::from_ticks(639056883061234560, DateTimeKind::Utc)?;
        let default_value_4 = DateTimeOffset::new_with_offset(DateTime::new_hms(2026, 2, 3, 4, 5, 6)?, TimeSpan::ZERO)?;
        let default_value_5 = DateOnly::new(2026, 2, 3)?;
        let default_value_6 = TimeOnly::new_hms(4, 5, 6)?;
        let default_value_7 = TimeOnly::from_ticks(1234560)?;
        migration.create_table("everything", |table| {
            table.column::<Guid>("id");
            table.column::<bool>("boolean").default_value(true);
            table.column::<u8>("byte").default_value(255);
            table.column::<i8>("sbyte").default_value(-128);
            table.column::<i16>("int16").default_value(-300);
            table.column::<u16>("uint16").default_value(300);
            table.column::<i32>("int32").default_value(-70000);
            table.column::<u32>("uint32").default_value(70000);
            table.column::<i64>("int64").default_value(-5000000000);
            table.column::<Option<u64>>("uint64").default_value(5000000000);
            table.column::<f32>("single").default_value(1.5);
            table.column::<Option<f64>>("double").default_value(-1e300);
            table.column::<f64>("not_a_number").default_value(0.25);
            table.column::<Decimal>("decimal").default_value(decimal!(-12.50));
            table.column::<Option<String>>("text").default_value("it's \"é\"\n\\ {x}");
            table.column::<Vec<u8>>("binary").default_value(vec![1, 2, 255]);
            table.column::<Vec<u8>>("no_bytes").default_value(vec![]);
            table.column::<Option<Guid>>("guid").default_value(default_value);
            table.column::<DateTime>("date_time").default_value(default_value_2);
            table.column::<DateTime>("exact_time").default_value(default_value_3);
            table.column::<DateTimeOffset>("date_time_offset").default_value(default_value_4);
            table.column::<Option<DateOnly>>("date").default_value(default_value_5);
            table.column::<TimeOnly>("time").default_value(default_value_6);
            table.column::<TimeOnly>("exact").default_value(default_value_7);
            table.column::<TimeSpan>("time_span")
                .default_value(TimeSpan::from_dhms(-1, -2, -3, -4));
            table.column::<TimeSpan>("short_span").default_value(TimeSpan::from_ticks(-1234560));
            table.column::<DateTime>("computed_by").default_value_sql("CURRENT_TIMESTAMP");
            table.primary_key("PK_everything", "id");
        });

        migration.create_index("IX_blogs_address", "blogs", "address");
        migration.create_index("IX_best", "blogs", ["rating", "address"]).descending([true, false]);
        migration.add_foreign_key("FK_posts_blogs_blog_id", "posts", "blog_id", "blogs", "blog_id");
        Ok(())
    }
}

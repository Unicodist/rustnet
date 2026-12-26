use crate::rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder, ReferentialAction};
use crate::rustnet::system::{DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, Guid, Result, TimeOnly, TimeSpan, decimal};

pub struct AllChanges;

impl Migration for AllChanges {
    fn id(&self) -> &str {
        "20270101000001_AllChanges"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_foreign_key("FK_posts_blogs_blog_id", "posts");
        migration.drop_index("IX_blogs_url", "blogs");
        migration.drop_column("url", "blogs");
        migration.drop_column("note", "blogs");

        migration.add_column::<String>("address", "blogs")
            .max_length(200)
            .default_value("");

        migration.alter_column::<i32>("rating", "blogs").default_value(0);
        migration.add_column::<DateOnly>("created", "blogs").default_value(DateOnly::MIN_VALUE);
        migration.alter_column::<String>("title", "posts").default_value("");
        migration.alter_column::<Option<i32>>("blog_id", "posts");

        migration.add_column::<Decimal>("price", "posts")
            .precision_and_scale(9, 2)
            .default_value(decimal!(0));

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

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_foreign_key("FK_posts_blogs_blog_id", "posts");
        migration.drop_table("everything");
        migration.drop_index("IX_blogs_address", "blogs");
        migration.drop_index("IX_best", "blogs");
        migration.drop_column("address", "blogs");
        migration.drop_column("created", "blogs");
        migration.drop_column("price", "posts");

        migration.add_column::<String>("url", "blogs")
            .max_length(100)
            .default_value("");

        migration.alter_column::<Option<i32>>("rating", "blogs");
        migration.add_column::<Option<String>>("note", "blogs");
        migration.alter_column::<Option<String>>("title", "posts");
        migration.alter_column::<i32>("blog_id", "posts").default_value(0);
        migration.create_index("IX_blogs_url", "blogs", "url").unique();

        migration.add_foreign_key("FK_posts_blogs_blog_id", "posts", "blog_id", "blogs", "blog_id")
            .on_delete(ReferentialAction::Cascade);
        Ok(())
    }
}

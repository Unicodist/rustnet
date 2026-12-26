use crate::rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder, ReferentialAction, TableName};
use crate::rustnet::system::Result;

pub struct OwnedTypes;

impl Migration for OwnedTypes {
    fn id(&self) -> &str {
        "20270101000005_OwnedTypes"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.create_table(TableName::with_schema("tag_icons", "words"), |table| {
            table.column::<String>("tag_language");
            table.column::<String>("tag_name");
            table.column::<String>("link").max_length(300);
            table.column::<Option<String>>("origin_country").max_length(20);
            table.column::<Option<i32>>("origin_year");
            table.primary_key("PK_tag_icons", ["tag_language", "tag_name"]);
            table.foreign_key("FK_tag_icons_tags_tag_language_tag_name", ["tag_language", "tag_name"], TableName::with_schema("tags", "words"), ["language", "name"])
                .on_delete(ReferentialAction::Cascade);
        });

        migration.create_table(TableName::with_schema("tags_examples", "words"), |table| {
            table.column::<String>("tag_language");
            table.column::<String>("tag_name");
            table.column::<i32>("id").identity();
            table.column::<String>("text");
            table.column::<Option<i32>>("about_id");
            table.primary_key("PK_tags_examples", ["tag_language", "tag_name", "id"]);
            table.foreign_key("FK_tags_examples_tags_tag_language_tag_name", ["tag_language", "tag_name"], TableName::with_schema("tags", "words"), ["language", "name"])
                .on_delete(ReferentialAction::Cascade);
            table.foreign_key("FK_tags_examples_blogs_about_id", "about_id", "blogs", "blog_id");
        });

        migration.create_table(TableName::with_schema("tags_examples_pictures", "words"), |table| {
            table.column::<String>("example_tag_language");
            table.column::<String>("example_tag_name");
            table.column::<i32>("example_id");
            table.column::<i32>("id").identity();
            table.column::<String>("link").max_length(300);
            table.column::<Option<String>>("origin_country").max_length(20);
            table.column::<Option<i32>>("origin_year");
            table.primary_key("PK_tags_examples_pictures", ["example_tag_language", "example_tag_name", "example_id", "id"]);
            table.foreign_key("FK_pictures_examples", ["example_tag_language", "example_tag_name", "example_id"], TableName::with_schema("tags_examples", "words"), ["tag_language", "tag_name", "id"])
                .on_delete(ReferentialAction::Cascade);
        });

        migration.create_index("IX_tags_examples_text", TableName::with_schema("tags_examples", "words"), "text");
        migration.create_index("IX_tags_examples_about_id", TableName::with_schema("tags_examples", "words"), "about_id");
        Ok(())
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_table(TableName::with_schema("tag_icons", "words"));
        migration.drop_table(TableName::with_schema("tags_examples_pictures", "words"));
        migration.drop_table(TableName::with_schema("tags_examples", "words"));
        Ok(())
    }
}

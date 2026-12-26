use crate::rustnet::microsoft::entity_framework_core::migrations::{Migration, MigrationBuilder, TableName};
use crate::rustnet::system::Result;

pub struct ComplexTypes;

impl Migration for ComplexTypes {
    fn id(&self) -> &str {
        "20270101000004_ComplexTypes"
    }

    fn up(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.add_column::<String>("origin_country", TableName::with_schema("tags", "words"))
            .max_length(20)
            .default_value("");

        migration.add_column::<Option<i32>>("origin_year", TableName::with_schema("tags", "words"));

        migration.add_column::<Option<String>>("usage_country", TableName::with_schema("tags", "words"))
            .max_length(20);

        migration.add_column::<Option<i32>>("usage_year", TableName::with_schema("tags", "words"));
        migration.create_index("IX_tags_origin_country", TableName::with_schema("tags", "words"), "origin_country");
        Ok(())
    }

    fn down(&self, migration: &mut MigrationBuilder) -> Result<()> {
        migration.drop_index("IX_tags_origin_country", TableName::with_schema("tags", "words"));
        migration.drop_column("origin_country", TableName::with_schema("tags", "words"));
        migration.drop_column("origin_year", TableName::with_schema("tags", "words"));
        migration.drop_column("usage_country", TableName::with_schema("tags", "words"));
        migration.drop_column("usage_year", TableName::with_schema("tags", "words"));
        Ok(())
    }
}

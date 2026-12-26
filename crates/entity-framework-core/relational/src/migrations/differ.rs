//! `MigrationsModelDiffer`: the operations that turn the tables of the
//! migrations into those of the model, and back.

use rustnet_system::Result;

use crate::metadata::RelationalModel;
use crate::migrations::{
    DatabaseCheckConstraint, DatabaseColumn, DatabaseForeignKey, DatabaseIndex, DatabaseKey, DatabaseModel,
    DatabaseTable, MigrationOperation, MigrationsSqlGenerator, TableName,
};
use crate::storage::IRelationalProvider;

/// `IMigrationsModelDiffer`: finds what is different between the tables that
/// migrations have made and those of a model.
///
/// It works with the names in the database, because migrations don't know the
/// entity types. So a column that is gone and a new one with the same
/// definition are taken for one column with another name, as .NET does if the
/// name of the property has changed too. The same holds for tables with the
/// same columns.
pub struct MigrationsModelDiffer<'a> {
    provider: &'a dyn IRelationalProvider,
}

/// The operations of a new migration.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct MigrationDifferences {
    /// For `up`.
    pub up: Vec<MigrationOperation>,
    /// For `down`: they take back what those of [`up`](Self::up) do.
    pub down: Vec<MigrationOperation>,
}

impl<'a> MigrationsModelDiffer<'a> {
    /// For the types and names of a provider.
    pub fn new(provider: &'a dyn IRelationalProvider) -> Self {
        Self { provider }
    }

    /// `HasDifferences(source, target)`
    pub fn has_differences(&self, source: &DatabaseModel, target: &RelationalModel) -> Result<bool> {
        Ok(!self.up(source, target)?.operations.is_empty())
    }

    /// `GetDifferences(source, target)`: what a migration has to do so that a
    /// database with the tables of `source` has those of `target`.
    ///
    /// What a model can't describe stays as it is: check and unique constraints,
    /// computed columns, collations, and what a foreign key does on updates.
    pub fn get_differences(&self, source: &DatabaseModel, target: &RelationalModel) -> Result<MigrationDifferences> {
        down(self.provider, self.up(source, target)?, source)
    }

    fn up(&self, source: &DatabaseModel, target: &RelationalModel) -> Result<Differences<'a>> {
        let mut target = DatabaseModel::from_operations(&target.create_operations(self.provider));
        let mut up = Differences::new(self.provider, source.clone());
        up.keep_table_names(&mut target);
        up.ensure_schemas(&target);
        up.rename_tables(&target)?;
        up.rename_columns(&target)?;
        keep_unknown(&up.model, &mut target);
        up.change_into(&target)?;
        Ok(up)
    }
}

/// Adds the way back from `up` to `source`.
fn down(
    provider: &dyn IRelationalProvider,
    up: Differences<'_>,
    source: &DatabaseModel,
) -> Result<MigrationDifferences> {
    let mut down = Differences::new(provider, up.model);
    for operation in up.operations.iter().rev() {
        match operation.clone() {
            MigrationOperation::RenameTable { table, new_name } => {
                down.push(MigrationOperation::RenameTable { table: new_name, new_name: table });
            }
            MigrationOperation::RenameColumn { table, name, new_name } => {
                down.push(MigrationOperation::RenameColumn { table, name: new_name, new_name: name });
            }
            _ => {}
        }
    }
    down.change_into(source)?;
    Ok(MigrationDifferences { up: up.operations, down: down.operations })
}

/// Gives the tables of a model what it can't describe.
fn keep_unknown(source: &DatabaseModel, target: &mut DatabaseModel) {
    for table in &mut target.tables {
        let Some(old) = source.find_table(&table.name) else { continue };
        for column in &mut table.columns {
            if let Some(old) = old.find_column(&column.name) {
                column.collation.clone_from(&old.collation);
                column.computed_column_sql.clone_from(&old.computed_column_sql);
                column.is_stored = old.is_stored;
            }
        }
        for foreign_key in &mut table.foreign_keys {
            // Its name contains those of the table and the columns, which may be
            // new.
            let is_same = |f: &&DatabaseForeignKey| {
                (&f.columns, &f.principal_table, &f.principal_columns)
                    == (&foreign_key.columns, &foreign_key.principal_table, &foreign_key.principal_columns)
            };
            if let Some(old) = old.foreign_keys.iter().find(is_same) {
                foreign_key.on_update = old.on_update;
            }
        }
        // Those that contain a column which is dropped can't stay.
        let dropped = old.columns.iter().filter(|c| table.find_column(&c.name).is_none());
        let dropped: Vec<_> = dropped.map(|c| c.name.as_str()).collect();
        let checks = old.check_constraints.iter().filter(|c| !dropped.iter().any(|name| c.uses_column(name)));
        let uniques = old.unique_constraints.iter().filter(|c| !c.columns.iter().any(|c| dropped.contains(&&**c)));
        table.check_constraints = checks.cloned().collect();
        table.unique_constraints = uniques.cloned().collect();
    }
}

/// Collects operations, and has the tables as they are after them.
struct Differences<'a> {
    provider: &'a dyn IRelationalProvider,
    sql: MigrationsSqlGenerator<'a>,
    model: DatabaseModel,
    operations: Vec<MigrationOperation>,
}

/// Whether an old and a new part of the tables are the same one.
type PairRule<'a, T> = fn(&Differences<'a>, &T, &T) -> Result<bool>;

impl<'a> Differences<'a> {
    fn new(provider: &'a dyn IRelationalProvider, model: DatabaseModel) -> Self {
        Self { provider, sql: MigrationsSqlGenerator::new(provider), model, operations: Vec::new() }
    }

    fn push(&mut self, operation: MigrationOperation) {
        self.model.apply(&operation);
        self.operations.push(operation);
    }

    fn ensure_schemas(&mut self, target: &DatabaseModel) {
        for table in &target.tables {
            let Some(name) = &table.name.schema else { continue };
            let operation = MigrationOperation::EnsureSchema { name: name.clone() };
            let is_known = self.model.tables.iter().any(|t| t.name.schema.as_ref() == Some(name));
            if !is_known && !self.operations.contains(&operation) {
                self.push(operation);
            }
        }
    }

    /// Gives tables whose names only differ in what the database ignores the
    /// old name. They are the same ones, and it refuses to rename them.
    fn keep_table_names(&self, target: &mut DatabaseModel) {
        if self.provider.sql_generation_helper().are_identifiers_case_sensitive() {
            return;
        }
        let has_schemas = self.provider.create_schema_statement("dbo").is_some();
        for table in &self.model.tables {
            let is_same = |name: &TableName| {
                *name != table.name
                    && name.name.eq_ignore_ascii_case(&table.name.name)
                    && (name.schema == table.name.schema || !has_schemas)
            };
            for other in &mut target.tables {
                if is_same(&other.name) {
                    other.name.clone_from(&table.name);
                }
                for foreign_key in &mut other.foreign_keys {
                    if is_same(&foreign_key.principal_table) {
                        foreign_key.principal_table.clone_from(&table.name);
                    }
                }
            }
        }
    }

    /// The tables that have another name in `target`.
    fn rename_tables(&mut self, target: &DatabaseModel) -> Result<()> {
        let gone = self.model.tables.iter().filter(|t| target.find_table(&t.name).is_none());
        let mut gone: Vec<_> = gone.cloned().collect();
        let new = target.tables.iter().filter(|t| self.model.find_table(&t.name).is_none());
        let mut new: Vec<_> = new.cloned().collect();
        let rules: [PairRule<'_, DatabaseTable>; 3] = [
            |_, old, new| Ok(is_same_table(&old.name, &new.name)),
            // It has moved to another schema.
            |_, old, new| Ok(old.name.name == new.name.name),
            Self::has_same_columns,
        ];
        for (old, new) in self.pairs(&mut gone, &mut new, &rules)? {
            self.push(MigrationOperation::RenameTable { table: old.name, new_name: new.name });
        }
        Ok(())
    }

    fn rename_columns(&mut self, target: &DatabaseModel) -> Result<()> {
        for table in &target.tables {
            let Some(old) = self.model.find_table(&table.name) else { continue };
            let gone = old.columns.iter().filter(|c| table.find_column(&c.name).is_none());
            let mut gone: Vec<_> = gone.map(|c| (is_key(old, c), c.clone())).collect();
            let new = table.columns.iter().filter(|c| old.find_column(&c.name).is_none());
            let mut new: Vec<_> = new.map(|c| (is_key(table, c), c.clone())).collect();
            let rules: [PairRule<'_, (bool, DatabaseColumn)>; 2] = [
                |_, (_, old), (_, new)| Ok(old.name.eq_ignore_ascii_case(&new.name)),
                |this, (is_old_key, old), (is_new_key, new)| {
                    Ok(is_old_key == is_new_key && this.is_same_definition(old, new)?)
                },
            ];
            for ((_, old), (_, new)) in self.pairs(&mut gone, &mut new, &rules)? {
                let table = table.name.clone();
                self.push(MigrationOperation::RenameColumn { table, name: old.name, new_name: new.name });
            }
        }
        Ok(())
    }

    /// `DiffCollection`: takes the pairs that a rule finds out of the lists, in
    /// the order of the rules.
    fn pairs<T>(&self, old: &mut Vec<T>, new: &mut Vec<T>, rules: &[PairRule<'a, T>]) -> Result<Vec<(T, T)>> {
        let mut pairs = Vec::new();
        for is_pair in rules {
            let mut position = 0;
            'old: while position < old.len() {
                for candidate in 0..new.len() {
                    if is_pair(self, &old[position], &new[candidate])? {
                        pairs.push((old.remove(position), new.remove(candidate)));
                        continue 'old;
                    }
                }
                position += 1;
            }
        }
        Ok(pairs)
    }

    fn has_same_columns(&self, old: &DatabaseTable, new: &DatabaseTable) -> Result<bool> {
        if old.columns.len() != new.columns.len() {
            return Ok(false);
        }
        for column in &old.columns {
            match new.find_column(&column.name) {
                Some(other)
                    if is_key(old, column) == is_key(new, other) && self.is_same_definition(column, other)? => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// `ColumnStructureEquals`: whether one can be the other with a new name.
    fn is_same_definition(&self, old: &DatabaseColumn, new: &DatabaseColumn) -> Result<bool> {
        // A model doesn't say how the database computes a value.
        let new = &DatabaseColumn {
            collation: old.collation.clone(),
            computed_column_sql: old.computed_column_sql.clone(),
            is_stored: old.is_stored,
            ..new.clone()
        };
        Ok(old.db_type == new.db_type
            && (old.max_length, old.precision, old.scale) == (new.max_length, new.precision, new.scale)
            && self.is_same_column(old, new)?)
    }

    /// Whether nothing has to be done for a column.
    fn is_same_column(&self, old: &DatabaseColumn, new: &DatabaseColumn) -> Result<bool> {
        let is_same = self.is_same_type(old, new)
            && old.is_nullable == new.is_nullable
            && old.is_identity == new.is_identity
            && old.collation == new.collation
            && old.computed_column_sql == new.computed_column_sql
            && old.is_stored == new.is_stored;
        if !is_same {
            return Ok(false);
        }
        // The migration that added the column has given it this default for the
        // rows that there were.
        let is_filler = !old.is_nullable
            && old.default_value_sql.is_none()
            && new.default_value.is_none()
            && old
                .default_value
                .as_ref()
                .is_some_and(|value| value.is_default() || new.default_for_rows(self.provider).as_ref() == Some(value));
        let (old_default, new_default) = (self.sql.default_value(old)?, self.sql.default_value(new)?);
        Ok(old_default == new_default || (is_filler && new_default.is_none()))
    }

    fn is_same_type(&self, old: &DatabaseColumn, new: &DatabaseColumn) -> bool {
        self.sql.column_type(old).eq_ignore_ascii_case(&self.sql.column_type(new))
    }

    /// Changes everything that isn't as in `target`, after the renaming.
    fn change_into(&mut self, target: &DatabaseModel) -> Result<()> {
        self.drop_foreign_keys(target);
        self.drop_tables(target);
        self.drop_indexes_and_constraints(target);
        for (name, column) in self.each(|table| {
            let new = target.find_table(&table.name)?;
            let mut gone: Vec<_> = table.columns.iter().filter(|c| new.find_column(&c.name).is_none()).collect();
            // The database refuses to drop what a computed column needs.
            gone.sort_by_key(|c| c.computed_column_sql.is_none());
            Some(gone.into_iter().map(|c| c.name.clone()).collect())
        }) {
            self.push(MigrationOperation::DropColumn { table: name, name: column });
        }
        self.rename_indexes(target);

        let is_known: Vec<_> = target.tables.iter().map(|t| self.model.find_table(&t.name).is_some()).collect();
        let known = || target.tables.iter().zip(&is_known).filter(|(_, is_known)| **is_known).map(|(table, _)| table);
        for table in known() {
            self.change_columns(table)?;
        }
        for table in known() {
            self.add_constraints(table);
        }
        self.create_tables(target);
        for table in &target.tables {
            for index in &table.indexes {
                if !self.has(&table.name, |t| t.indexes.iter().any(|i| is_same_index(i, index))) {
                    let (table, index) = (table.name.clone(), index.clone());
                    self.push(MigrationOperation::CreateIndex { table, index });
                }
            }
        }
        for table in &target.tables {
            for foreign_key in &table.foreign_keys {
                if !self.has(&table.name, |t| t.foreign_keys.contains(foreign_key)) {
                    let (table, foreign_key) = (table.name.clone(), foreign_key.clone());
                    self.push(MigrationOperation::AddForeignKey { table, foreign_key });
                }
            }
        }
        Ok(())
    }

    fn has(&self, table: &TableName, condition: impl FnOnce(&DatabaseTable) -> bool) -> bool {
        self.model.find_table(table).is_some_and(condition)
    }

    /// What `find` returns for every table, with the name of the table.
    fn each<T>(&self, find: impl Fn(&DatabaseTable) -> Option<Vec<T>>) -> Vec<(TableName, T)> {
        let tables = self.model.tables.iter().filter_map(|t| Some((&t.name, find(t)?)));
        tables.flat_map(|(name, found)| found.into_iter().map(|item| (name.clone(), item))).collect()
    }

    /// First of all, because databases refuse to change what a foreign key
    /// needs.
    fn drop_foreign_keys(&mut self, target: &DatabaseModel) {
        let dropped = self.each(|table| {
            let new = target.find_table(&table.name)?;
            let stays = |foreign_key: &&DatabaseForeignKey| {
                new.foreign_keys.contains(foreign_key) && !self.is_affected(table, new, foreign_key, target)
            };
            Some(table.foreign_keys.iter().filter(|f| !stays(f)).map(|f| f.name.clone()).collect())
        });
        for (table, name) in dropped {
            self.push(MigrationOperation::DropForeignKey { table, name });
        }
    }

    /// Whether the key that a foreign key refers to is dropped, or the type of a
    /// column changes on either side.
    fn is_affected(
        &self,
        table: &DatabaseTable,
        new: &DatabaseTable,
        foreign_key: &DatabaseForeignKey,
        target: &DatabaseModel,
    ) -> bool {
        let principal = self.model.find_table(&foreign_key.principal_table);
        let new_principal = target.find_table(&foreign_key.principal_table);
        // It isn't one of the migrations.
        let (Some(principal), Some(new_principal)) = (principal, new_principal) else { return false };
        let has_other_type = |old: &DatabaseTable, new: &DatabaseTable, columns: &[String]| {
            columns.iter().any(|name| match (old.find_column(name), new.find_column(name)) {
                (Some(old), Some(new)) => !self.is_same_type(old, new),
                _ => true,
            })
        };
        // The database can use any of them.
        let is_key = |key: &&DatabaseKey| key.columns.iter().all(|c| foreign_key.principal_columns.contains(c));
        principal.primary_key.iter().filter(is_key).any(|key| new_principal.primary_key.as_ref() != Some(key))
            || principal.unique_constraints.iter().filter(is_key).any(|c| !new_principal.unique_constraints.contains(c))
            || has_other_type(table, new, &foreign_key.columns)
            || has_other_type(principal, new_principal, &foreign_key.principal_columns)
    }

    fn drop_indexes_and_constraints(&mut self, target: &DatabaseModel) {
        let indexes = self.each(|table| {
            let new = target.find_table(&table.name)?;
            let stays = |index: &&DatabaseIndex| {
                new.indexes.iter().any(|i| is_same_index(index, i)) || self.new_index_name(table, new, index).is_some()
            };
            Some(table.indexes.iter().filter(|i| !stays(i)).map(|i| i.name.clone()).collect())
        });
        for (table, name) in indexes {
            self.push(MigrationOperation::DropIndex { table, name });
        }
        let checks = self.each(|table| {
            let new = target.find_table(&table.name)?;
            let is_gone = |c: &&DatabaseCheckConstraint| !new.check_constraints.contains(c);
            Some(table.check_constraints.iter().filter(is_gone).map(|c| c.name.clone()).collect())
        });
        for (table, name) in checks {
            self.push(MigrationOperation::DropCheckConstraint { table, name });
        }
        let uniques = self.each(|table| {
            let new = target.find_table(&table.name)?;
            let is_gone = |c: &&DatabaseKey| !new.unique_constraints.contains(c);
            Some(table.unique_constraints.iter().filter(is_gone).map(|c| c.name.clone()).collect())
        });
        for (table, name) in uniques {
            self.push(MigrationOperation::DropUniqueConstraint { table, name });
        }
        let keys = self.each(|table| {
            let new = target.find_table(&table.name)?;
            let is_gone = |k: &&DatabaseKey| new.primary_key.as_ref() != Some(k);
            Some(table.primary_key.iter().filter(is_gone).map(|k| k.name.clone()).collect())
        });
        for (table, name) in keys {
            self.push(MigrationOperation::DropPrimaryKey { table, name });
        }
    }

    /// The name that an index has in `new`, if it is only that which is
    /// different and no other index has it now.
    fn new_index_name(&self, table: &DatabaseTable, new: &DatabaseTable, index: &DatabaseIndex) -> Option<String> {
        let is_free = |name: &str| {
            let mut names = self.model.tables.iter().flat_map(|t| &t.indexes).map(|i| &i.name);
            !names.any(|other| other.eq_ignore_ascii_case(name))
        };
        let is_pair = |a: &DatabaseIndex, b: &DatabaseIndex| is_same_index(&with_name(a, &b.name), b);
        // Several can have the same definition.
        let mut same =
            table.indexes.iter().filter(|i| is_pair(i, index) && !new.indexes.iter().any(|n| n.name == i.name));
        let position = same.position(|i| i.name == index.name)?;
        let mut candidates = new.indexes.iter().filter(|n| is_pair(index, n) && is_free(&n.name));
        candidates.nth(position).map(|n| n.name.clone())
    }

    fn rename_indexes(&mut self, target: &DatabaseModel) {
        let renamed = self.each(|table| {
            let new = target.find_table(&table.name)?;
            let is_known = |index: &&DatabaseIndex| new.indexes.iter().any(|i| is_same_index(index, i));
            let others = table.indexes.iter().filter(|i| !is_known(i));
            Some(others.filter_map(|i| Some((i.name.clone(), self.new_index_name(table, new, i)?))).collect())
        });
        for (table, (name, new_name)) in renamed {
            self.push(MigrationOperation::RenameIndex { table, name, new_name });
        }
    }

    /// Those whose rows refer to others come first.
    fn drop_tables(&mut self, target: &DatabaseModel) {
        let names = self.model.tables.iter().map(|t| t.name.clone());
        let mut names: Vec<_> = names.filter(|name| target.find_table(name).is_none()).collect();
        while !names.is_empty() {
            let references = |name: &TableName| {
                let others =
                    names.iter().filter(|other| *other != name).filter_map(|other| self.model.find_table(other));
                let foreign_keys = others.flat_map(|t| t.foreign_keys.iter().map(|f| (t.name.clone(), f)));
                let foreign_keys = foreign_keys.filter(|(_, f)| f.principal_table == *name);
                foreign_keys.map(|(table, f)| (table, f.name.clone())).collect::<Vec<_>>()
            };
            let position = names.iter().position(|name| references(name).is_empty()).unwrap_or(0);
            // They refer to each other.
            for (table, name) in references(&names[position]) {
                self.push(MigrationOperation::DropForeignKey { table, name });
            }
            let table = names.remove(position);
            self.push(MigrationOperation::DropTable { table });
        }
    }

    fn change_columns(&mut self, table: &DatabaseTable) -> Result<()> {
        // A computed column needs the others.
        let (computed, others): (Vec<_>, Vec<_>) = table.columns.iter().partition(|c| c.computed_column_sql.is_some());
        for column in others.into_iter().chain(computed) {
            let old = self.model.find_table(&table.name).and_then(|t| t.find_column(&column.name)).cloned();
            let mut column = column.clone();
            let table = table.name.clone();
            match old {
                None => {
                    self.set_filler(&mut column);
                    self.push(MigrationOperation::AddColumn { table, column });
                }
                Some(old) if !self.is_same_column(&old, &column)? => {
                    if old.is_nullable {
                        self.set_filler(&mut column);
                    }
                    self.push(MigrationOperation::AlterColumn { table, column });
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// Gives a column that can't be null a default for the rows that have no
    /// value.
    fn set_filler(&self, column: &mut DatabaseColumn) {
        let has_value = column.is_nullable
            || column.is_identity
            || column.default_value.is_some()
            || column.default_value_sql.is_some()
            || column.computed_column_sql.is_some();
        if has_value {
            return;
        }
        column.default_value = column.default_for_rows(self.provider);
    }

    fn add_constraints(&mut self, table: &DatabaseTable) {
        let name = || table.name.clone();
        if let Some(key) = table.primary_key.as_ref().filter(|_| !self.has(&table.name, |t| t.primary_key.is_some())) {
            self.push(MigrationOperation::AddPrimaryKey { table: name(), key: key.clone() });
        }
        for constraint in &table.unique_constraints {
            if !self.has(&table.name, |t| t.unique_constraints.contains(constraint)) {
                self.push(MigrationOperation::AddUniqueConstraint { table: name(), constraint: constraint.clone() });
            }
        }
        for constraint in &table.check_constraints {
            if !self.has(&table.name, |t| t.check_constraints.contains(constraint)) {
                self.push(MigrationOperation::AddCheckConstraint { table: name(), constraint: constraint.clone() });
            }
        }
    }

    /// The new tables, principals first. The foreign keys of tables that refer to
    /// each other are left for later, and so are all indexes.
    fn create_tables(&mut self, target: &DatabaseModel) {
        let mut waiting: Vec<_> = target.tables.iter().filter(|t| self.model.find_table(&t.name).is_none()).collect();
        while !waiting.is_empty() {
            let can_add = |table: &DatabaseTable, foreign_key: &DatabaseForeignKey| {
                let principal = &foreign_key.principal_table;
                *principal == table.name || !waiting.iter().any(|t| t.name == *principal)
            };
            let is_ready = |table: &&DatabaseTable| table.foreign_keys.iter().all(|f| can_add(table, f));
            let position = waiting.iter().position(is_ready).unwrap_or(0);
            let mut table = waiting[position].clone();
            table.foreign_keys = table.foreign_keys.iter().filter(|f| can_add(&table, f)).cloned().collect();
            table.indexes.clear();
            waiting.remove(position);
            self.push(MigrationOperation::CreateTable(table));
        }
    }
}

fn is_same_table(name: &TableName, other: &TableName) -> bool {
    name.name.eq_ignore_ascii_case(&other.name) && name.schema == other.schema
}

fn is_key(table: &DatabaseTable, column: &DatabaseColumn) -> bool {
    table.primary_key.as_ref().is_some_and(|k| k.columns.contains(&column.name))
}

fn is_same_index(index: &DatabaseIndex, other: &DatabaseIndex) -> bool {
    let is_descending = |index: &DatabaseIndex, column| index.is_descending.get(column) == Some(&true);
    (&index.name, &index.columns, index.is_unique, &index.filter)
        == (&other.name, &other.columns, other.is_unique, &other.filter)
        && (0..index.columns.len()).all(|column| is_descending(index, column) == is_descending(other, column))
}

fn with_name(index: &DatabaseIndex, name: &str) -> DatabaseIndex {
    DatabaseIndex { name: name.to_owned(), ..index.clone() }
}

#[cfg(test)]
mod tests {
    use rustnet_entity_framework_core::DbType;

    use super::*;
    use crate::metadata::tests::Provider;

    /// Numbers that are the same in every run.
    struct Numbers(u64);

    impl Numbers {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit as u64) as usize
        }

        fn some<'s>(&mut self, names: &[&'s str]) -> Vec<&'s str> {
            names.iter().copied().filter(|_| self.below(3) > 0).collect()
        }
    }

    fn random_model(numbers: &mut Numbers) -> DatabaseModel {
        let names = numbers.some(&["a", "b", "c", "d"]);
        let mut tables: Vec<DatabaseTable> = Vec::new();
        for name in &names {
            let mut table = DatabaseTable::new(match numbers.below(5) {
                0 => TableName::with_schema(*name, "other"),
                _ => TableName::new(*name),
            });
            let db_types = [DbType::Int32, DbType::String];
            table.columns.push(DatabaseColumn::new("id", DbType::Int32, false));
            for column in numbers.some(&["p", "q", "r", "s", "t"]) {
                let mut column = DatabaseColumn::new(column, db_types[numbers.below(2)], numbers.below(2) == 0);
                match numbers.below(6) {
                    0 => column.default_value_sql = Some("f()".into()),
                    1 => column.computed_column_sql = Some("g()".into()),
                    _ => {}
                }
                column.column_type = (numbers.below(4) == 0).then(|| "text".into());
                table.columns.push(column);
            }
            let columns: Vec<_> = table.columns.iter().map(|c| c.name.clone()).collect();
            let keys = [vec!["id".to_owned()], columns.clone()];
            let key = DatabaseKey { name: format!("PK_{name}"), columns: keys[numbers.below(2)].clone() };
            table.primary_key = (numbers.below(5) > 0).then_some(key);
            for number in 0..numbers.below(4) {
                let column = columns[numbers.below(columns.len())].clone();
                let suffix = if numbers.below(3) == 0 { String::new() } else { format!("_{column}") };
                let index = DatabaseIndex::new(format!("IX_{name}_{number}{suffix}"), vec![column.clone()]);
                table.indexes.push(DatabaseIndex { is_unique: numbers.below(4) == 0, ..index });
                match numbers.below(4) {
                    0 => table.check_constraints.push(DatabaseCheckConstraint {
                        name: format!("CK_{number}"),
                        sql: format!("{column} > {}", numbers.below(2)),
                    }),
                    1 => table
                        .unique_constraints
                        .push(DatabaseKey { name: format!("AK_{number}"), columns: vec![column] }),
                    _ => {}
                }
            }
            tables.push(table);
        }
        // Also in circles.
        for table in 0..tables.len() {
            for number in 0..numbers.below(3) {
                let principal = tables[numbers.below(tables.len())].name.clone();
                let columns = vec!["id".to_owned()];
                let foreign_key = DatabaseForeignKey::new(format!("FK_{number}"), columns.clone(), principal, columns);
                tables[table].foreign_keys.push(foreign_key);
            }
        }
        DatabaseModel { tables }
    }

    /// Without what has no meaning: the order, and defaults for the rows that
    /// there were.
    fn sorted(mut model: DatabaseModel, like: &DatabaseModel) -> DatabaseModel {
        for table in &mut model.tables {
            for column in &mut table.columns {
                let other = like.find_table(&table.name).and_then(|t| t.find_column(&column.name));
                let Some(other) = other else { continue };
                if other.default_value.is_none() {
                    column.default_value = None;
                }
                let sql = MigrationsSqlGenerator::new(&Provider);
                if sql.column_type(column) == sql.column_type(other) {
                    column.db_type = other.db_type;
                    column.column_type.clone_from(&other.column_type);
                }
            }
            table.columns.sort_by(|a, b| a.name.cmp(&b.name));
            table.indexes.sort_by(|a, b| a.name.cmp(&b.name));
            table.foreign_keys.sort_by(|a, b| a.name.cmp(&b.name));
            table.unique_constraints.sort_by(|a, b| a.name.cmp(&b.name));
            table.check_constraints.sort_by(|a, b| a.name.cmp(&b.name));
        }
        model.tables.sort_by(|a, b| (&a.name.name, &a.name.schema).cmp(&(&b.name.name, &b.name.schema)));
        model
    }

    /// Checks what a database would refuse.
    fn check(model: &DatabaseModel, operation: &MigrationOperation) {
        let table = |name: &TableName| model.find_table(name).unwrap_or_else(|| panic!("no table for {operation:?}"));
        let foreign_keys = || model.tables.iter().flat_map(|t| t.foreign_keys.iter().map(move |f| (&t.name, f)));
        let all_indexes = || model.tables.iter().flat_map(|t| &t.indexes);
        let check_principal = |foreign_key: &DatabaseForeignKey| {
            let principal = table(&foreign_key.principal_table);
            assert!(principal.columns.iter().any(|c| c.name == foreign_key.principal_columns[0]));
        };
        match operation {
            MigrationOperation::CreateTable(new) => {
                assert!(model.find_table(&new.name).is_none() && new.indexes.is_empty());
                new.foreign_keys.iter().filter(|f| f.principal_table != new.name).for_each(check_principal);
            }
            MigrationOperation::DropTable { table: name } => {
                table(name);
                assert!(foreign_keys().all(|(from, f)| from == name || f.principal_table != *name));
            }
            MigrationOperation::RenameTable { table: name, new_name } => {
                table(name);
                assert!(model.find_table(new_name).is_none());
            }
            MigrationOperation::AddColumn { table: name, column } => {
                assert!(table(name).find_column(&column.name).is_none());
                let is_filled = column.default_value.is_some() || column.default_value_sql.is_some();
                assert!(column.is_nullable || is_filled || column.computed_column_sql.is_some());
            }
            MigrationOperation::AlterColumn { table: name, column } => {
                assert_ne!(table(name).find_column(&column.name).unwrap(), column);
            }
            MigrationOperation::RenameColumn { table: name, name: old, new_name } => {
                assert!(table(name).find_column(old).is_some() && table(name).find_column(new_name).is_none());
            }
            MigrationOperation::DropColumn { table: name, name: column } => {
                let table = table(name);
                assert!(table.find_column(column).is_some());
                // They are dropped one by one, so that `down` has them.
                assert!(!table.indexes.iter().any(|i| i.uses_column(column)));
                assert!(!table.check_constraints.iter().any(|c| c.uses_column(column)));
                assert!(!table.primary_key.iter().chain(&table.unique_constraints).any(|k| k.columns.contains(column)));
                assert!(foreign_keys().all(|(_, f)| f.principal_table != *name || f.principal_columns[0] != *column));
            }
            MigrationOperation::DropPrimaryKey { table: name, .. } => {
                let key = table(name).primary_key.as_ref().unwrap();
                let uses_key =
                    |f: &DatabaseForeignKey| f.principal_table == *name && f.principal_columns == key.columns;
                assert!(!foreign_keys().any(|(_, f)| uses_key(f)));
            }
            MigrationOperation::AddPrimaryKey { table: name, .. } => assert!(table(name).primary_key.is_none()),
            MigrationOperation::CreateIndex { index, .. } => assert!(all_indexes().all(|i| i.name != index.name)),
            MigrationOperation::DropIndex { table: name, name: index } => {
                assert!(table(name).indexes.iter().any(|i| i.name == *index));
            }
            MigrationOperation::RenameIndex { table: name, name: index, new_name } => {
                assert!(table(name).indexes.iter().any(|i| i.name == *index));
                assert!(all_indexes().all(|i| i.name != *new_name));
            }
            MigrationOperation::AddForeignKey { table: name, foreign_key } => {
                assert!(table(name).foreign_keys.iter().all(|f| f.name != foreign_key.name));
                check_principal(foreign_key);
            }
            _ => {}
        }
    }

    fn apply(model: &DatabaseModel, operations: &[MigrationOperation]) -> DatabaseModel {
        let mut model = model.clone();
        for operation in operations {
            check(&model, operation);
            model.apply(operation);
        }
        model
    }

    #[test]
    fn a_renamed_foreign_key_keeps_its_action() -> Result<()> {
        use crate::migrations::ReferentialAction;

        let table = |column: &str| {
            let mut table = DatabaseTable::new("posts");
            table.columns.push(DatabaseColumn::new("id", DbType::Int32, false));
            table.columns.push(DatabaseColumn::new(column, DbType::Int32, false));
            table.primary_key = Some(DatabaseKey { name: "PK".into(), columns: vec!["id".into()] });
            let (columns, principal) = (vec![column.to_owned()], vec!["id".to_owned()]);
            table.foreign_keys.push(DatabaseForeignKey::new(
                format!("FK_{column}"),
                columns,
                "posts".into(),
                principal,
            ));
            table
        };
        let mut source = DatabaseModel { tables: vec![table("parent_id")] };
        source.tables[0].foreign_keys[0].on_update = ReferentialAction::Cascade;
        let mut target = DatabaseModel { tables: vec![table("above_id")] };
        let mut up = Differences::new(&Provider, source);
        up.rename_columns(&target)?;
        keep_unknown(&up.model, &mut target);
        up.change_into(&target)?;
        let foreign_key = &up.model.tables[0].foreign_keys[0];
        assert_eq!((foreign_key.name.as_str(), foreign_key.on_update), ("FK_above_id", ReferentialAction::Cascade));
        Ok(())
    }

    #[test]
    fn computed_columns_come_after_what_they_need() -> Result<()> {
        let table = |columns: &[&str]| {
            let mut table = DatabaseTable::new("t");
            for name in columns {
                let mut column = DatabaseColumn::new(*name, DbType::String, true);
                column.computed_column_sql = (*name == "full").then(|| "last || '!'".into());
                table.columns.push(column);
            }
            DatabaseModel { tables: vec![table] }
        };
        // The table of the down has them in this order.
        for source in [table(&["id", "full", "last"]), table(&["id", "last", "full"])] {
            let mut up = Differences::new(&Provider, source.clone());
            up.change_into(&table(&["id"]))?;
            let differences = down(&Provider, up, &source)?;
            let name = |operation: &MigrationOperation| match operation {
                MigrationOperation::DropColumn { name, .. } => format!("-{name}"),
                MigrationOperation::AddColumn { column, .. } => format!("+{}", column.name),
                other => panic!("{other:?}"),
            };
            assert_eq!(differences.up.iter().map(name).collect::<Vec<_>>(), ["-full", "-last"]);
            assert_eq!(differences.down.iter().map(name).collect::<Vec<_>>(), ["+last", "+full"]);
        }
        Ok(())
    }

    #[test]
    fn any_tables_can_become_any_others_and_back() -> Result<()> {
        let mut numbers = Numbers(0x2545_F491_4F6C_DD1D);
        let (mut renamed, mut altered) = (0, 0);
        for _ in 0..3000 {
            let (source, target) = (random_model(&mut numbers), random_model(&mut numbers));
            let mut up = Differences::new(&Provider, source.clone());
            up.ensure_schemas(&target);
            up.rename_tables(&target)?;
            up.rename_columns(&target)?;
            up.change_into(&target)?;
            let after = apply(&source, &up.operations);
            assert_eq!(after, up.model);
            assert_eq!(sorted(after.clone(), &target), sorted(target.clone(), &target), "{:#?}", up.operations);

            let differences = down(&Provider, up, &source)?;
            let before = apply(&after, &differences.down);
            assert_eq!(sorted(before, &source), sorted(source.clone(), &source), "{:#?}", differences.down);

            // Then there is nothing left to do.
            let mut again = Differences::new(&Provider, after);
            again.rename_tables(&target)?;
            again.rename_columns(&target)?;
            again.change_into(&target)?;
            assert_eq!(again.operations, []);

            let count = |is_kind: fn(&MigrationOperation) -> bool| differences.up.iter().filter(|o| is_kind(o)).count();
            renamed += count(|o| {
                matches!(o, MigrationOperation::RenameColumn { .. } | MigrationOperation::RenameTable { .. })
            });
            altered += count(|o| matches!(o, MigrationOperation::AlterColumn { .. }));
        }
        assert!(renamed > 500 && altered > 500, "{renamed} {altered}");
        Ok(())
    }
}

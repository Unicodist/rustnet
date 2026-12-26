//! Indexes: `IIndex`, its configuration and `ForeignKeyIndexConvention`.

use rustnet_system::{Exception, Result};

use crate::metadata::{EntityType, Property};

/// `IIndex`: an index of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    properties: Vec<usize>,
    is_unique: bool,
    database_name: Option<String>,
    filter: Option<String>,
    is_descending: Vec<bool>,
}

impl Index {
    /// `Properties`, as indexes of [`EntityType::properties`].
    pub fn properties(&self) -> &[usize] {
        &self.properties
    }

    /// `IsUnique`: whether no two rows can have the same values.
    pub fn is_unique(&self) -> bool {
        self.is_unique
    }

    /// `GetDatabaseName()`, if it was configured. Otherwise the provider makes a
    /// name of those of the table and the columns.
    pub fn database_name(&self) -> Option<&str> {
        self.database_name.as_deref()
    }

    /// `GetFilter()`: the condition for the rows that are in the index.
    pub fn filter(&self) -> Option<&str> {
        self.filter.as_deref()
    }

    /// `IsDescending`: for every property, whether it is sorted in descending
    /// order. Empty if none is.
    pub fn is_descending(&self) -> &[bool] {
        &self.is_descending
    }
}

/// The description of an index by the attribute `#[index(...)]`.
#[derive(Debug, Clone)]
pub struct IndexDefinition {
    properties: Vec<usize>,
    is_unique: Option<bool>,
    name: Option<&'static str>,
    is_descending: Option<Vec<bool>>,
}

impl IndexDefinition {
    /// `[Index(...)]` for the properties with these indexes.
    pub fn new(properties: Vec<usize>) -> Self {
        Self { properties, is_unique: None, name: None, is_descending: None }
    }

    /// `[Index(IsUnique = is_unique)]`
    pub fn is_unique(mut self, is_unique: bool) -> Self {
        self.is_unique = Some(is_unique);
        self
    }

    /// `[Index(Name = name)]`
    pub fn name(mut self, name: &'static str) -> Self {
        self.name = Some(name);
        self
    }

    /// `[Index(IsDescending = ...)]`, or `[Index(AllDescending = true)]` for an
    /// empty list.
    pub fn descending(mut self, is_descending: Vec<bool>) -> Self {
        self.is_descending = Some(is_descending);
        self
    }
}

/// An index while the model is built.
#[derive(Debug, Clone, Default)]
pub(super) struct IndexDraft {
    properties: Vec<usize>,
    /// The name in the model, which tells indexes for the same columns apart.
    name: Option<String>,
    is_unique: Option<bool>,
    database_name: Option<String>,
    filter: Option<String>,
    /// Empty for all.
    is_descending: Option<Vec<bool>>,
}

impl From<&IndexDefinition> for IndexDraft {
    fn from(definition: &IndexDefinition) -> Self {
        Self {
            properties: definition.properties.clone(),
            name: definition.name.map(str::to_owned),
            is_unique: definition.is_unique,
            is_descending: definition.is_descending.clone(),
            ..Self::default()
        }
    }
}

impl IndexDraft {
    /// Whether this is the index that the convention would add, with the
    /// uniqueness that it was given.
    pub(super) fn uniqueness(&self) -> IndexUniqueness {
        match self.is_unique {
            _ if self.name.is_some() => IndexUniqueness::Named,
            Some(_) => IndexUniqueness::Configured,
            None => IndexUniqueness::Open,
        }
    }

    pub(super) fn finish(self, entity: &str, properties: &[Property]) -> Result<Index> {
        let count = self.properties.len();
        let duplicate = self.properties.iter().enumerate().find(|(i, p)| self.properties[..*i].contains(p));
        if let Some((_, duplicate)) = duplicate {
            // CoreStrings.DuplicatePropertyInIndex
            let names: Vec<_> = self.properties.iter().map(|p| format!("'{}'", properties[*p].name)).collect();
            return Err(Exception::invalid_operation(format!(
                "The properties {{{}}} cannot be used for an index on entity type '{entity}', because they contain a \
                 duplicate: '{}'.",
                names.join(", "),
                properties[*duplicate].name
            )));
        }
        let is_descending = match self.is_descending {
            Some(values) if values.is_empty() => vec![true; count],
            Some(values) if values.len() != count => {
                // CoreStrings.InvalidNumberOfIndexSortOrderValues
                let names: Vec<_> = self.properties.iter().map(|p| format!("'{}'", properties[*p].name)).collect();
                return Err(Exception::argument(
                    "descending",
                    format!(
                        "Invalid number of index sort order values provided for {{{}}}: {} values were provided, but the \
                     index has {count} properties.",
                        names.join(", "),
                        values.len()
                    ),
                ));
            }
            Some(values) if values.contains(&true) => values,
            _ => Vec::new(),
        };
        Ok(Index {
            properties: self.properties,
            is_unique: self.is_unique.unwrap_or(false),
            database_name: self.database_name.or(self.name),
            filter: self.filter,
            is_descending,
        })
    }
}

/// What decides whether an index is unique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IndexUniqueness {
    /// The index has nothing to do with the one of a foreign key.
    Named,
    /// The configuration.
    Configured,
    /// The relationship, if the index is that of a foreign key.
    Open,
}

/// `IndexBuilder`: configures an index.
#[derive(Debug)]
pub struct IndexBuilder<'a> {
    draft: &'a mut IndexDraft,
}

impl<'a> IndexBuilder<'a> {
    pub(super) fn new(indexes: &'a mut Vec<IndexDraft>, properties: Vec<usize>, name: Option<String>) -> Self {
        let position = indexes.iter().position(|i| i.properties == properties && i.name == name);
        let position = position.unwrap_or_else(|| {
            indexes.push(IndexDraft { properties, name, ..IndexDraft::default() });
            indexes.len() - 1
        });
        Self { draft: &mut indexes[position] }
    }

    /// `IsUnique(unique)`: whether no two rows can have the same values.
    pub fn is_unique(&mut self, unique: bool) -> &mut Self {
        self.draft.is_unique = Some(unique);
        self
    }

    /// `HasDatabaseName(name)`. Without it, the name is `IX_`, the name of the
    /// table and those of the columns.
    pub fn has_database_name(&mut self, name: impl Into<String>) -> &mut Self {
        self.draft.database_name = Some(name.into());
        self
    }

    /// `HasFilter(sql)`: only the rows for which the condition is true are in the
    /// index, for example `url IS NOT NULL`. The text is part of the SQL, so it
    /// must never contain input of users.
    pub fn has_filter(&mut self, sql: impl Into<String>) -> &mut Self {
        self.draft.filter = Some(sql.into());
        self
    }

    /// `IsDescending(descending)`: for every column, whether it is sorted in
    /// descending order. An empty list, `[]`, means that all are.
    pub fn is_descending(&mut self, descending: impl IntoIterator<Item = bool>) -> &mut Self {
        self.draft.is_descending = Some(descending.into_iter().collect());
        self
    }
}

/// `ForeignKeyIndexConvention`: an index for every foreign key, unless the key
/// or another index can be used instead.
pub(super) fn add_foreign_key_indexes(entity_type: &mut EntityType, uniqueness: &[IndexUniqueness]) {
    let foreign_keys = entity_type.foreign_keys.iter();
    let foreign_keys: Vec<_> = foreign_keys.map(|fk| (fk.properties().to_vec(), fk.is_unique())).collect();
    // The index of a one-to-one relationship is unique, unless it was
    // configured not to be.
    for (index, uniqueness) in entity_type.indexes.iter_mut().zip(uniqueness) {
        if *uniqueness == IndexUniqueness::Open {
            index.is_unique = foreign_keys.iter().any(|(columns, unique)| *unique && *columns == index.properties);
        }
    }
    // Whether an index can be used instead of another one.
    let covers = |(index, is_unique): (&[usize], bool), (columns, must_be_unique): (&[usize], bool)| {
        index.starts_with(columns) && (!must_be_unique || is_unique && index.len() == columns.len())
    };
    let is_needed = |position: &usize| {
        let (columns, is_unique) = &foreign_keys[*position];
        let wanted = (&columns[..], *is_unique);
        let mut indexes = entity_type.indexes.iter().zip(uniqueness);
        let is_same = |i: &Index, u: &IndexUniqueness| *u != IndexUniqueness::Named && i.properties == *columns;
        if indexes.any(|(i, u)| is_same(i, u) || covers((&i.properties, i.is_unique), wanted))
            || covers((&entity_type.key, true), wanted)
        {
            return false;
        }
        !foreign_keys.iter().enumerate().any(|(other, (columns, is_unique))| {
            let candidate = (&columns[..], *is_unique);
            // Of two that are the same, the first one stays.
            other != *position && covers(candidate, wanted) && (other < *position || !covers(wanted, candidate))
        })
    };
    let needed: Vec<_> = (0..foreign_keys.len()).filter(is_needed).collect();
    entity_type.indexes.extend(needed.into_iter().map(|position| {
        let (properties, is_unique) = foreign_keys[position].clone();
        Index { properties, is_unique, database_name: None, filter: None, is_descending: Vec::new() }
    }));
}

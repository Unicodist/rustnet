//! # rustnet-entity-framework-core-relational
//!
//! `Microsoft.EntityFrameworkCore.Relational` for Rust: what the providers for
//! SQL databases have in common. Applications use a provider, such as
//! `rustnet-entity-framework-core-sqlite`, which re-exports what they need
//! from here.
//!
//! A provider implements [`IRelationalProvider`](storage::IRelationalProvider)
//! and [`DbConnection`](storage::DbConnection), and passes them to
//! [`RelationalDatabaseProvider`] in its `use_*` method. This crate then
//!
//! - maps entity types to tables ([`metadata`]) and creates them,
//! - changes the tables with [`migrations`],
//! - turns queries into `SELECT`, `UPDATE` and `DELETE` statements that treat
//!   null like C#, and runs SQL of the application,
//! - turns changes into `INSERT`, `UPDATE` and `DELETE` statements that check
//!   the concurrency tokens and read generated values with `RETURNING`,
//! - runs them in batches and in a transaction, or a savepoint if the
//!   application has started a transaction,
//! - opens the connection for as long as it is needed,
//! - logs like .NET: category `Microsoft.EntityFrameworkCore.Database.Command`
//!   shows the SQL at level `Information`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod connection;
mod connection_string;
mod database;
#[cfg(feature = "design")]
mod design;
mod facade;
pub mod metadata;
pub mod migrations;
mod query;
mod sql;
pub mod storage;
mod update;

pub use connection::transaction_completed;
pub use connection_string::{append_connection_string, parse_connection_string};
pub use database::{RelationalDatabaseProvider, RelationalOptions};
pub use facade::{RelationalDatabaseFacadeExtensions, RelationalQueryableExtensions};
pub use sql::{Precedence, SqlExpression};

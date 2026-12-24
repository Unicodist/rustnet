//! `RelationalDatabaseFacadeExtensions`

use std::future::Future;

use rustnet_entity_framework_core::DatabaseFacade;
use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;

use crate::database::RelationalDatabase;

/// `RelationalDatabaseFacadeExtensions`: what `context.database()` can also do
/// for a SQL database. With another provider, such as the in-memory one, the
/// methods fail.
pub trait RelationalDatabaseFacadeExtensions {
    /// `IsRelational()`: whether the context uses a SQL database.
    fn is_relational(&self) -> bool;

    /// `GetConnectionString()`
    fn get_connection_string(&self) -> Result<String>;

    /// `GenerateCreateScript()`: the SQL that `ensure_created_async` runs to
    /// create the tables.
    fn generate_create_script(&self) -> Result<String>;

    /// `OpenConnectionAsync()`: keeps the connection open until
    /// [`close_connection`](Self::close_connection) is called as often, or
    /// the context is dropped. Usually the context opens the connection when
    /// it needs it. A database in memory only lives while it is open.
    fn open_connection_async(&self) -> impl Future<Output = Result<()>> + Send;

    /// `CloseConnection()`: takes back one
    /// [`open_connection_async`](Self::open_connection_async).
    fn close_connection(&self) -> Result<()>;
}

fn services(facade: &DatabaseFacade) -> Result<&RelationalDatabase> {
    facade.provider_services::<RelationalDatabase>().ok_or_else(|| {
        // RelationalStrings.RelationalNotInUse
        Exception::invalid_operation(
            "Relational-specific methods can only be used when the context is using a relational database provider.",
        )
    })
}

impl RelationalDatabaseFacadeExtensions for DatabaseFacade {
    fn is_relational(&self) -> bool {
        services(self).is_ok()
    }

    fn get_connection_string(&self) -> Result<String> {
        Ok(services(self)?.connection.db.connection_string().to_owned())
    }

    fn generate_create_script(&self) -> Result<String> {
        let database = services(self)?;
        let statements = database.model.create_statements(&*database.connection.provider);
        Ok(statements.iter().map(|s| format!("{s}\n\n")).collect())
    }

    async fn open_connection_async(&self) -> Result<()> {
        let database = services(self)?;
        let _operation = self.begin_operation()?;
        database.connection.open_explicitly(&CancellationToken::default()).await
    }

    fn close_connection(&self) -> Result<()> {
        let database = services(self)?;
        let _operation = self.begin_operation()?;
        database.connection.close_explicitly();
        Ok(())
    }
}

//! `PoolingDataSource`: connections that are closed but kept open for the next
//! one with the same connection string, because opening one takes several
//! round trips and a new process of the server.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use parking_lot::Mutex;
use rustnet_system::{Exception, ExceptionKind, Result};
use rustnet_threading::CancellationToken;
use tokio::runtime::{Handle, Id};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::connection_string::NpgsqlConnectionStringBuilder;
use crate::connector::Target;
use crate::exception::{npgsql_exception, transient};
use crate::session::Session;

/// By connection string, with the password: whoever doesn't know it gets no
/// connection of those who do. And by runtime, because a connection waits for
/// the one that opened it.
static POOLS: LazyLock<Mutex<Pools>> = LazyLock::new(Mutex::default);

type Pools = HashMap<(String, Id), Arc<Pool>>;

#[derive(Default)]
struct Idle {
    /// The one that was used last is at the end.
    sessions: Vec<Session>,
    /// Counts how often the pool was cleared. A connection that is older
    /// doesn't come back.
    generation: u64,
    /// Has read the certificates, which can be replaced later.
    target: Option<Arc<Target>>,
}

pub(crate) struct Pool {
    settings: Arc<NpgsqlConnectionStringBuilder>,
    idle: Mutex<Idle>,
    /// One for each connection that is used.
    permits: Arc<Semaphore>,
}

/// A connection that is used now. Give it back with [`Lease::give_back`]; it
/// is closed otherwise.
pub(crate) struct Lease {
    pub(crate) session: Session,
    pool: Arc<Pool>,
    generation: u64,
    _permit: OwnedSemaphorePermit,
}

fn timed_out() -> Exception {
    transient(
        npgsql_exception("The operation has timed out")
            .with_inner(Exception::of_kind(ExceptionKind::TimeoutException, "The operation has timed out.")),
    )
}

impl Pool {
    fn new(settings: Arc<NpgsqlConnectionStringBuilder>) -> Self {
        let size = (settings.max_pool_size as usize).min(Semaphore::MAX_PERMITS);
        let permits = Arc::new(Semaphore::new(size));
        Self { settings, idle: Mutex::default(), permits }
    }

    /// The pool for a connection string. Without pooling, it is a new one that
    /// keeps nothing.
    fn get(settings: &Arc<NpgsqlConnectionStringBuilder>) -> Result<Arc<Self>> {
        let runtime = Handle::try_current().map_err(|_| {
            Exception::invalid_operation("A connection to PostgreSQL can only be opened in a Tokio runtime.")
        })?;
        if !settings.pooling {
            return Ok(Arc::new(Self::new(settings.clone())));
        }
        let mut pools = POOLS.lock();
        let key = (settings.to_string(), runtime.id());
        if let Some(pool) = pools.get(&key) {
            return Ok(pool.clone());
        }
        // Those of runtimes that have ended, for example.
        pools.retain(|_, pool| {
            pool.idle.lock().sessions.retain(Session::is_open);
            Arc::strong_count(pool) > 1 || !pool.idle.lock().sessions.is_empty()
        });
        Ok(pools.entry(key).or_insert_with(|| Arc::new(Self::new(settings.clone()))).clone())
    }

    /// `NpgsqlDataSource.OpenConnectionAsync()`: takes a connection from the
    /// pool or opens one.
    pub(crate) async fn rent(
        settings: &Arc<NpgsqlConnectionStringBuilder>,
        token: &CancellationToken,
    ) -> Result<Lease> {
        token.throw_if_cancellation_requested()?;
        let pool = Self::get(settings)?;
        let open = async {
            match settings.timeout {
                0 => pool.rent_or_open(None).await,
                seconds => {
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds.into());
                    pool.rent_or_open(Some(deadline)).await
                }
            }
        };
        if !token.can_be_canceled() {
            return open.await;
        }
        tokio::select! {
            result = open => result,
            _ = token.when_canceled() => Err(Exception::operation_canceled()),
        }
    }

    async fn rent_or_open(self: &Arc<Self>, deadline: Option<tokio::time::Instant>) -> Result<Lease> {
        let permit = self.permits.clone().acquire_owned();
        let permit = match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, permit).await.map_err(|_| {
                transient(npgsql_exception(format!(
                    "The connection pool has been exhausted, either raise 'Max Pool Size' (currently {}) or 'Timeout' \
                     (currently {} seconds) in your connection string.",
                    self.settings.max_pool_size, self.settings.timeout
                )))
            })?,
            None => permit.await,
        };
        let permit = permit.map_err(|e| Exception::invalid_operation(e.to_string()))?;
        let (generation, target) = {
            let mut idle = self.idle.lock();
            while let Some(session) = idle.sessions.pop() {
                if !self.is_too_old(&session) && session.unpark() {
                    let generation = idle.generation;
                    return Ok(Lease { session, pool: self.clone(), generation, _permit: permit });
                }
            }
            (idle.generation, idle.target.clone())
        };
        let open = async {
            let target = match target {
                Some(target) => target,
                None => {
                    let target = Target::new(self.settings.clone()).await?;
                    let mut idle = self.idle.lock();
                    if idle.generation == generation {
                        idle.target = Some(target.clone());
                    }
                    target
                }
            };
            let connector = target.open().await.inspect_err(|_| {
                // Perhaps a certificate has expired, and there is a new one.
                if self.settings.root_certificate.is_some() || self.settings.ssl_certificate.is_some() {
                    self.idle.lock().target = None;
                }
            })?;
            Ok::<_, Exception>((target, connector))
        };
        let (target, connector) = match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, open).await.map_err(|_| timed_out())?,
            None => open.await,
        }?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let session = Session::start(id, connector, target, Arc::downgrade(self));
        Ok(Lease { session, pool: self.clone(), generation, _permit: permit })
    }

    fn is_too_old(&self, session: &Session) -> bool {
        let lifetime = self.settings.connection_lifetime;
        lifetime > 0 && session.opened.elapsed() >= Duration::from_secs(lifetime.into())
    }

    /// Closes a connection that wasn't used for `Connection Idle Lifetime`,
    /// unless it is one of `Minimum Pool Size`.
    pub(crate) fn remove_idle(&self, id: u64) {
        let mut idle = self.idle.lock();
        if idle.sessions.len() > self.settings.min_pool_size as usize {
            idle.sessions.retain(|session| session.id != id);
        }
    }

    fn clear_idle(&self) {
        let mut idle = self.idle.lock();
        idle.generation += 1;
        idle.sessions.clear();
        idle.target = None;
    }

    /// `ClearPool`: closes the connections that aren't used. Those that are
    /// used close when they are given back.
    pub(crate) fn clear(settings: &NpgsqlConnectionStringBuilder) {
        let text = settings.to_string();
        let pools = POOLS.lock();
        pools.iter().filter(|((key, _), _)| *key == text).for_each(|(_, pool)| pool.clear_idle());
    }

    /// `ClearAllPools`
    pub(crate) fn clear_all() {
        POOLS.lock().values().for_each(|pool| pool.clear_idle());
    }
}

impl Lease {
    /// Keeps the connection for the next one, or closes it if it isn't pooled.
    pub(crate) fn give_back(self) {
        let Self { session, pool, generation, _permit } = self;
        if !pool.settings.pooling || pool.is_too_old(&session) {
            return;
        }
        // Under the lock, so that `unpark` comes later.
        let mut idle = pool.idle.lock();
        if idle.generation == generation && session.park() {
            idle.sessions.push(session);
        }
        // The next one finds it: the permit is dropped after this.
    }
}

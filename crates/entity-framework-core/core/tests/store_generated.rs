//! Behavior that needs a database which generates values when it saves, as
//! SQL databases do: a provider that records what it is asked to write.

use std::sync::Arc;
use std::sync::Mutex;

use rustnet_entity_framework_core::metadata::Model;
use rustnet_entity_framework_core::storage::*;
use rustnet_entity_framework_core::*;
use rustnet_system::{Exception, ExceptionKind, Guid, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use tokio::sync::Notify;

#[derive(Debug, Entity, Default)]
struct Order {
    id: i32,
    customer: String,
    #[database_generated(identity)]
    number: i64,
    #[timestamp]
    version: Vec<u8>,
}

#[derive(Entity, Default)]
struct Tag {
    id: Guid,
}

#[derive(Entity, Default)]
struct Country {
    #[key]
    #[database_generated(identity)]
    code: String,
}

#[derive(Entity, Default)]
struct Tiny {
    id: i8,
}

#[derive(Entity, Default)]
struct Setting {
    #[database_generated(identity)]
    id: Option<i32>,
    #[database_generated(identity)]
    enabled: Option<bool>,
}

#[derive(DbContext)]
struct TestContext {
    context: DbContext,
    settings: DbSet<Setting>,
    orders: DbSet<Order>,
    tags: DbSet<Tag>,
    countries: DbSet<Country>,
    tinies: DbSet<Tiny>,
}

/// One saved entry: state, key is temporary, modified property names.
type Saved = (EntityState, bool, Vec<String>);

#[derive(Default)]
struct Recorder {
    saved: Mutex<Vec<Saved>>,
    next_key: Mutex<i32>,
    /// What saving returns instead of the generated values.
    outcome: Mutex<Option<Result<SaveResult>>>,
    /// Saving waits for this if it is set.
    gate: Mutex<Option<Arc<Notify>>>,
}

impl IDatabaseProvider for Recorder {
    fn name(&self) -> &str {
        "recorder"
    }

    fn create_database(&self, _: &Arc<Model>, _: &CoreOptions) -> Result<Arc<dyn IDatabase>> {
        unreachable!("wrapped by Provider")
    }
}

struct Provider(Arc<Recorder>);

impl IDatabaseProvider for Provider {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn create_database(&self, _: &Arc<Model>, _: &CoreOptions) -> Result<Arc<dyn IDatabase>> {
        Ok(Arc::new(Database(self.0.clone())))
    }
}

struct Database(Arc<Recorder>);

impl IDatabase for Database {
    fn query<'a>(&'a self, _: &'a Query, _: &'a CancellationToken) -> DatabaseFuture<'a, Vec<Vec<DbValue>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn save_changes<'a>(
        &'a self,
        entries: &'a [UpdateEntry],
        _: &'a CancellationToken,
    ) -> DatabaseFuture<'a, SaveResult> {
        Box::pin(async move {
            let gate = self.0.gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.notified().await;
            }
            if let Some(outcome) = self.0.outcome.lock().unwrap().take() {
                return outcome;
            }
            let mut result = SaveResult { rows_affected: entries.len(), ..Default::default() };
            for (index, entry) in entries.iter().enumerate() {
                let entity_type = entry.entity_type();
                let key = entity_type.key_properties().next().unwrap();
                let modified = entity_type.properties().iter().filter(|p| entry.is_modified(p));
                self.0.saved.lock().unwrap().push((
                    entry.entity_state(),
                    entry.has_temporary_value(key),
                    modified.map(|p| p.name().to_owned()).collect(),
                ));
                let mut next = self.0.next_key.lock().unwrap();
                *next += 1;
                let values = entity_type.properties().iter().filter(|p| entry.is_store_generated(p));
                let values = values.map(|p| {
                    let value = match p.db_type() {
                        DbType::Binary => DbValue::Binary(vec![*next as u8]),
                        DbType::Boolean => DbValue::Boolean(true),
                        // Like SQLite, which has only one integer type.
                        _ => DbValue::Int64((*next).into()),
                    };
                    (p.index(), value)
                });
                result.generated_values.push(GeneratedValues { entry: index, values: values.collect() });
            }
            Ok(result)
        })
    }

    fn ensure_created<'a>(&'a self, _: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(async { Ok(true) })
    }

    fn ensure_deleted<'a>(&'a self, _: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(async { Ok(true) })
    }

    fn can_connect<'a>(&'a self, _: &'a CancellationToken) -> DatabaseFuture<'a, bool> {
        Box::pin(async { Ok(true) })
    }
}

fn context() -> (TestContext, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let options = DbContextOptionsBuilder::new().use_provider(Arc::new(Provider(recorder.clone()))).options();
    (TestContext::new(options).unwrap(), recorder)
}

fn order(customer: &str) -> Order {
    Order { customer: customer.into(), ..Default::default() }
}

#[tokio::test]
async fn added_entities_have_temporary_keys_until_they_are_saved() -> Result<()> {
    let (db, recorder) = context();
    let first = db.orders.add(order("Ann"))?;
    let second = db.orders.add(order("Bob"))?;

    // The entity doesn't show the temporary value, the entry does.
    assert_eq!(first.entity().read().id, 0);
    let (a, b) = (first.property(|o| o.id).current_value()?, second.property(|o| o.id).current_value()?);
    assert!(a < 0 && b < 0 && a != b);
    assert!(first.property(|o| o.id).is_temporary());

    assert_eq!(db.save_changes_async().await?, 2);
    assert_eq!(first.state(), EntityState::Unchanged);
    assert!(!first.property(|o| o.id).is_temporary());
    let entity = first.entity();
    assert_eq!((entity.read().id, entity.read().number), (1, 1));
    assert_eq!(entity.read().version, [1]);
    assert_eq!(second.entity().read().id, 2);
    assert!(recorder.saved.lock().unwrap().iter().all(|s| s.0 == EntityState::Added && s.1));

    // The new keys identify the entities, the temporary ones no longer do.
    assert!(Tracked::ptr_eq(&db.orders.find_async(2).await?.unwrap(), &second.entity()));
    assert!(db.orders.find_async(a).await?.is_none());
    assert!(!db.change_tracker().has_changes()?);
    Ok(())
}

#[tokio::test]
async fn updates_return_new_row_versions() -> Result<()> {
    let (db, recorder) = context();
    let entry = db.orders.attach(Order { id: 5, customer: "Ann".into(), number: 3, version: vec![9] })?;
    // Values that the database computes aren't written, even if they change.
    entry.entity().write().version = vec![1];
    assert!(!db.change_tracker().has_changes()?);
    entry.entity().write().customer = "Bob".into();
    db.save_changes_async().await?;
    assert_eq!(*recorder.saved.lock().unwrap(), [(EntityState::Modified, false, vec!["customer".to_owned()])]);
    assert_eq!(entry.entity().read().version, [1]);
    assert_eq!(entry.original_values()?.get(|o| o.version)?, [1]);
    Ok(())
}

#[tokio::test]
async fn an_explicit_key_replaces_the_temporary_one() -> Result<()> {
    let (db, recorder) = context();
    let entry = db.orders.add(order("Ann"))?;
    entry.entity().write().id = 42;
    db.change_tracker().detect_changes()?;
    assert!(!entry.property(|o| o.id).is_temporary());
    assert!(db.orders.find_async(42).await?.is_some());

    // Another entity can't take it now.
    let error = db.orders.attach(Order { id: 42, ..Default::default() }).unwrap_err();
    assert!(error.message().contains("another instance with the same key value for {'id'}"), "{error}");

    db.save_changes_async().await?;
    assert!(!recorder.saved.lock().unwrap()[0].1);
    assert_eq!(entry.entity().read().id, 42);
    assert_eq!(entry.state(), EntityState::Unchanged);
    Ok(())
}

#[test]
fn a_temporary_key_never_becomes_permanent() -> Result<()> {
    let (db, _) = context();
    let entry = db.orders.add(order("Ann"))?;
    for state in [EntityState::Unchanged, EntityState::Modified, EntityState::Deleted] {
        let error = entry.set_state(state).unwrap_err();
        assert!(error.message().contains("'Order.id' has a temporary value"), "{error}");
        assert_eq!(entry.state(), EntityState::Added);
    }
    assert!(db.change_tracker().accept_all_changes().is_err());
    // With a key of its own it can.
    entry.entity().write().id = 3;
    entry.set_state(EntityState::Unchanged)?;
    assert_eq!(entry.original_values()?.get(|o| o.id)?, 3);
    db.change_tracker().detect_changes()?;
    assert_eq!(entry.state(), EntityState::Unchanged);
    Ok(())
}

#[test]
fn guid_keys_are_generated_at_once() -> Result<()> {
    let (db, _) = context();
    let tag = db.tags.add(Tag::default())?;
    assert_eq!(tag.entity().read().id.version(), 7);
    assert!(!tag.property(|t| t.id).is_temporary());
    Ok(())
}

#[test]
fn a_generated_key_needs_a_generator() {
    let (db, _) = context();
    let error = db.countries.add(Country::default()).unwrap_err();
    assert!(error.is(&ExceptionKind::NotSupportedException));
    assert!(error.message().contains("no value generator is available for properties of type 'String'"), "{error}");
    assert!(db.countries.add(Country { code: "NO".into() }).is_ok());
    assert_eq!(db.change_tracker().entries().unwrap().count(), 1);
}

#[test]
fn temporary_keys_of_a_small_type_run_out() {
    let (db, _) = context();
    let added = (0..200).take_while(|_| db.tinies.add(Tiny::default()).is_ok()).count();
    assert_eq!(added, 127);
    let error = db.tinies.add(Tiny::default()).unwrap_err();
    assert!(error.is(&ExceptionKind::OverflowException), "{error}");
}

#[tokio::test]
async fn a_missing_generated_key_is_an_error() -> Result<()> {
    let (db, recorder) = context();
    db.orders.add(order("Ann"))?;
    *recorder.outcome.lock().unwrap() = Some(Ok(SaveResult::default()));
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.message().contains("didn't return the value it generated for the property 'Order.id'"), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_failed_save_can_be_repeated() -> Result<()> {
    let (db, recorder) = context();
    let entry = db.orders.add(order("Ann"))?;
    *recorder.outcome.lock().unwrap() = Some(Err(Exception::timeout()));
    assert!(db.save_changes_async().await.unwrap_err().is(&ExceptionKind::TimeoutException));
    assert_eq!(entry.state(), EntityState::Added);
    assert_eq!(db.save_changes_async().await?, 1);
    assert_eq!(entry.entity().read().id, 1);
    Ok(())
}

#[tokio::test]
async fn changes_can_be_accepted_later() -> Result<()> {
    let (db, _) = context();
    let entry = db.orders.add(order("Ann"))?;
    assert_eq!(db.save_changes_async_accepting(false).await?, 1);
    assert_eq!(entry.state(), EntityState::Added);
    assert_eq!(entry.entity().read().id, 1);
    db.change_tracker().accept_all_changes()?;
    assert_eq!(entry.state(), EntityState::Unchanged);
    assert!(!db.change_tracker().has_changes()?);
    Ok(())
}

#[tokio::test]
async fn one_operation_at_a_time() -> Result<()> {
    let (db, recorder) = context();
    let gate = Arc::new(Notify::new());
    *recorder.gate.lock().unwrap() = Some(gate.clone());
    let entry = db.orders.add(order("Ann"))?;

    let (saved, ()) = tokio::join!(db.save_changes_async(), async {
        let error = db.orders.to_list_async().await.unwrap_err();
        assert!(error.message().starts_with("A second operation was started on this context instance"), "{error}");
        assert!(db.database().can_connect_async().await.is_err());
        // Tracking is still possible, and a change made now isn't lost.
        entry.entity().write().customer = "Bob".into();
        gate.notify_one();
    });
    assert_eq!(saved?, 1);
    assert_eq!(entry.original_values()?.get(|o| o.customer)?, "Ann");
    assert!(entry.property(|o| o.customer).is_modified()?);

    // A save that is dropped doesn't block the context.
    {
        let save = db.save_changes_async();
        tokio::pin!(save);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(10), &mut save).await.is_err());
    }
    gate.notify_one();
    assert_eq!(db.save_changes_async().await?, 1);
    assert!(db.database().can_connect_async().await?);
    Ok(())
}

#[tokio::test]
async fn cancellation() -> Result<()> {
    let (db, recorder) = context();
    let entry = db.orders.add(order("Ann"))?;
    let source = CancellationTokenSource::new();
    source.cancel();
    let error = db.save_changes_async_with_token(&source.token()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException));
    assert!(db.orders.to_list_async_with_token(&source.token()).await.is_err());
    assert!(recorder.saved.lock().unwrap().is_empty());
    assert_eq!(entry.state(), EntityState::Added);
    Ok(())
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the mistake that this is about
async fn a_borrowed_entity_is_an_error_and_not_a_deadlock() -> Result<()> {
    let (db, recorder) = context();
    let blog = db.orders.add(order("Ann"))?.entity();
    let guard = blog.write();
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.message().contains("An instance of entity type 'Order' is still borrowed."), "{error}");
    assert!(recorder.saved.lock().unwrap().is_empty());
    drop(guard);
    db.save_changes_async().await?;

    // A row whose values can't be read back isn't inserted in the first place.
    let second = db.orders.add(order("Bob"))?.entity();
    let guard = second.read();
    assert!(db.save_changes_async().await.unwrap_err().message().contains("still borrowed"));
    assert_eq!(recorder.saved.lock().unwrap().len(), 1);
    drop(guard);
    assert_eq!(db.save_changes_async().await?, 1);

    // Reading while the context reads is fine.
    let guard = blog.read();
    assert!(!db.change_tracker().has_changes()?);
    drop(guard);
    Ok(())
}

#[test]
fn contexts_and_their_futures_are_send() {
    fn is_send<T: Send>(_: &T) {}
    let (db, _) = context();
    is_send(&db);
    is_send(&db.save_changes_async());
    is_send(&db.orders.find_async(1));
    is_send(&db.orders.to_list_async());
}

#[tokio::test]
async fn the_state_cannot_change_while_saving() -> Result<()> {
    let (db, recorder) = context();
    let gate = Arc::new(Notify::new());
    let stored = db.orders.attach(Order { id: 100, customer: "Ann".into(), ..Default::default() })?;
    let deleted = db.orders.attach(Order { id: 101, ..Default::default() })?;
    stored.entity().write().customer = "Bob".into();
    db.orders.remove(deleted.entity())?;
    let added = db.orders.add(order("Cat"))?;
    *recorder.gate.lock().unwrap() = Some(gate.clone());

    let (saved, result) = tokio::join!(db.save_changes_async(), async {
        let check = || -> Result<()> {
            for entry in [&stored, &deleted, &added] {
                for error in [
                    db.orders.remove(entry.entity()).unwrap_err(),
                    db.orders.update(entry.entity()).unwrap_err(),
                    entry.set_state(EntityState::Detached).unwrap_err(),
                    db.change_tracker().accept_all_changes().unwrap_err(),
                ] {
                    assert!(error.message().contains("can't change while it is being saved"), "{error}");
                }
            }
            // Nor can another instance claim one of the rows.
            assert!(db.orders.attach(Order { id: 101, ..Default::default() }).is_err());
            // The row gets the key that was there when the save started.
            assert!(added.property(|o| o.id).set_current_value(7).is_err());
            // Properties can change, also ones that aren't being written.
            stored.property(|o| o.number).set_current_value(5)?;
            // A replacement for the deleted entity can be added.
            db.orders.add(Order { id: 101, customer: "New".into(), ..Default::default() })?;
            Ok(())
        };
        let result = check();
        gate.notify_one();
        result
    });
    result?;
    assert_eq!(saved?, 3);
    assert_eq!((stored.state(), deleted.state()), (EntityState::Modified, EntityState::Detached));
    assert_eq!((added.state(), added.entity().read().id), (EntityState::Unchanged, 3));
    recorder.saved.lock().unwrap().clear();
    *recorder.gate.lock().unwrap() = None;
    assert_eq!(db.save_changes_async().await?, 2);
    let expected = [(EntityState::Modified, false, vec!["number".to_owned()]), (EntityState::Added, false, Vec::new())];
    assert_eq!(*recorder.saved.lock().unwrap(), expected);
    db.orders.remove(stored.entity())?;
    Ok(())
}

#[tokio::test]
async fn a_repeated_save_generates_values_again() -> Result<()> {
    let (db, recorder) = context();
    let (first, second) = (db.orders.add(order("Ann"))?, db.orders.add(order("Bob"))?);
    let third = db.orders.add(order("Cat"))?;
    db.save_changes_async_accepting(false).await?;
    assert_eq!((first.entity().read().id, second.entity().read().id), (1, 2));

    // As if a transaction was rolled back. The database hands out numbers
    // that the entities still have from the first attempt.
    *recorder.next_key.lock().unwrap() = 1;
    recorder.saved.lock().unwrap().clear();
    third.entity().write().id = 50;
    db.save_changes_async().await?;
    let saved: Vec<_> = recorder.saved.lock().unwrap().iter().map(|s| s.1).collect();
    assert_eq!(saved, [true, true, false]);
    for (entry, id) in [(&first, 2), (&second, 3), (&third, 50)] {
        assert_eq!((entry.entity().read().id, entry.state()), (id, EntityState::Unchanged));
        assert!(Tracked::ptr_eq(&db.orders.find_async(id).await?.unwrap(), &entry.entity()));
    }
    assert_eq!(first.entity().read().number, 2);
    assert!(db.orders.find_async(1).await?.is_none());
    assert_eq!(db.save_changes_async().await?, 0);
    Ok(())
}

#[tokio::test]
async fn only_none_is_unset_for_an_option() -> Result<()> {
    let (db, recorder) = context();
    let explicit = db.settings.add(Setting { id: Some(0), enabled: Some(false) })?;
    let unset = db.settings.add(Setting::default())?;
    assert_eq!(db.settings.attach(Setting { id: Some(-7), enabled: None })?.state(), EntityState::Unchanged);
    db.save_changes_async().await?;
    assert_eq!((explicit.entity().read().id, explicit.entity().read().enabled), (Some(0), Some(false)));
    assert_eq!((unset.entity().read().id, unset.entity().read().enabled), (Some(2), Some(true)));
    assert_eq!(recorder.saved.lock().unwrap().iter().map(|s| s.1).collect::<Vec<_>>(), [false, true]);
    Ok(())
}

#[tokio::test]
async fn computed_properties_are_never_modified() -> Result<()> {
    let (db, _) = context();
    let entry = db.orders.attach(Order { id: 1, ..Default::default() })?;
    entry.property(|o| o.version).set_is_modified(true)?;
    assert_eq!(entry.state(), EntityState::Unchanged);
    assert_eq!(db.save_changes_async().await?, 0);
    Ok(())
}

#[tokio::test]
async fn keys_without_automatic_detection() -> Result<()> {
    let (db, recorder) = context();
    db.change_tracker().set_auto_detect_changes_enabled(false);
    let entry = db.orders.add(order("Ann"))?;
    entry.entity().write().id = 42;
    assert_eq!(entry.property(|o| o.id).current_value()?, 42);
    db.save_changes_async().await?;
    assert!(!recorder.saved.lock().unwrap()[0].1);
    assert!(Tracked::ptr_eq(&db.orders.find_async(42).await?.unwrap(), &entry.entity()));

    let accepted = db.orders.add(order("Bob"))?;
    accepted.entity().write().id = 43;
    db.change_tracker().accept_all_changes()?;
    assert!(Tracked::ptr_eq(&db.orders.find_async(43).await?.unwrap(), &accepted.entity()));

    // The key of a stored entity still can't change.
    entry.property(|o| o.customer).set_current_value("Cat".into())?;
    entry.entity().write().id = 44;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.message().starts_with("The property 'Order.id' is part of a key"), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_rejected_key_is_not_set() -> Result<()> {
    let (db, _) = context();
    db.orders.add(Order { id: 1, ..order("Ann") })?;
    let second = db.orders.add(order("Bob"))?;
    assert!(second.property(|o| o.id).set_current_value(1).is_err());
    let mut values = second.current_values()?;
    values.set(|o| o.id, 1).set(|o| o.customer, "Cat".into());
    assert!(second.set_current_values(&values).is_err());
    assert_eq!((second.entity().read().id, second.entity().read().customer.as_str()), (0, "Bob"));
    second.property(|o| o.id).set_current_value(2)?;
    assert_eq!(db.save_changes_async().await?, 2);
    Ok(())
}

/// Runs `during` while the context saves.
async fn while_saving<T>(db: &TestContext, recorder: &Recorder, during: impl FnOnce() -> T) -> (Result<usize>, T) {
    let gate = Arc::new(Notify::new());
    *recorder.gate.lock().unwrap() = Some(gate.clone());
    let result = tokio::join!(db.save_changes_async(), async {
        let result = during();
        gate.notify_one();
        result
    });
    *recorder.gate.lock().unwrap() = None;
    result
}

#[tokio::test]
async fn accepting_changes_checks_the_key() -> Result<()> {
    let (db, _) = context();
    db.change_tracker().set_auto_detect_changes_enabled(false);
    let entry = db.orders.attach(Order { id: 5, ..Default::default() })?;
    entry.property(|o| o.customer).set_current_value("Ann".into())?;
    entry.entity().write().id = 6;
    for error in [
        db.orders.attach(entry.entity()).unwrap_err(),
        db.change_tracker().accept_all_changes().unwrap_err(),
        db.save_changes_async().await.unwrap_err(),
    ] {
        assert!(error.message().starts_with("The property 'Order.id' is part of a key"), "{error}");
    }
    entry.entity().write().id = 5;
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn a_generated_key_that_another_entity_has() -> Result<()> {
    let (db, recorder) = context();
    let first = db.orders.add(order("Ann"))?;
    let (saved, other) =
        while_saving(&db, &recorder, || db.orders.add(Order { id: 1, customer: "Bob".into(), ..Default::default() }))
            .await;
    let (error, other) = (saved.unwrap_err(), other?);
    assert!(error.message().contains("is no longer tracked, because the database generated a key"), "{error}");
    assert!(error.inner_exception().unwrap().message().contains("already being tracked"));
    assert_eq!((first.state(), other.state()), (EntityState::Detached, EntityState::Added));
    assert_eq!(first.entity().read().id, 1);
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn a_generated_key_of_a_deleted_entity() -> Result<()> {
    let (db, recorder) = context();
    let old = db.orders.attach(Order { id: 1, ..Default::default() })?;
    db.orders.remove(old.entity())?;
    let new = db.orders.add(order("Ann"))?;
    // The database reuses the key.
    db.save_changes_async_accepting(false).await?;
    let id = new.entity().read().id;
    assert_eq!(id, 2);
    let old = db.orders.attach(Order { id: 3, ..Default::default() })?;
    db.orders.remove(old.entity())?;
    // Two deletions come first.
    *recorder.next_key.lock().unwrap() = 0;
    db.save_changes_async_accepting(false).await?;
    assert_eq!(new.entity().read().id, 3);
    // After a rollback, it generates another one.
    *recorder.next_key.lock().unwrap() = 9;
    db.save_changes_async().await?;
    assert_eq!(new.state(), EntityState::Unchanged);
    assert_eq!(db.change_tracker().entries()?.count(), 1);
    assert_eq!(db.save_changes_async().await?, 0);
    Ok(())
}

#[tokio::test]
async fn deletions_are_protected_while_saving() -> Result<()> {
    let (db, recorder) = context();
    // Replaced before the save.
    let first = db.orders.attach(Order { id: 101, ..Default::default() })?;
    db.orders.remove(first.entity())?;
    db.orders.add(Order { id: 101, ..Default::default() })?;
    // Replaced during the save.
    let second = db.orders.attach(Order { id: 102, ..Default::default() })?;
    db.orders.remove(second.entity())?;
    let (saved, result) = while_saving(&db, &recorder, || -> Result<_> {
        assert!(first.set_state(EntityState::Detached).unwrap_err().message().contains("while it is being saved"));
        let new = db.orders.add(Order { id: 102, ..Default::default() })?;
        for state in [EntityState::Unchanged, EntityState::Modified, EntityState::Deleted] {
            assert!(new.set_state(state).unwrap_err().message().contains("while it is being saved"));
        }
        Ok(new)
    })
    .await;
    assert_eq!(saved?, 2);
    assert_eq!(result?.state(), EntityState::Added);
    assert_eq!((first.state(), second.state()), (EntityState::Detached, EntityState::Detached));
    assert_eq!(db.save_changes_async().await?, 1);
    Ok(())
}

#[tokio::test]
async fn generated_values_in_several_parts() -> Result<()> {
    let (db, recorder) = context();
    let entry = db.orders.add(order("Ann"))?;
    let part = |index, value| GeneratedValues { entry: 0, values: vec![(index, value)] };
    let result = SaveResult {
        rows_affected: 1,
        generated_values: vec![part(0, DbValue::Int32(8)), part(3, DbValue::Binary(vec![1]))],
    };
    *recorder.outcome.lock().unwrap() = Some(Ok(result.clone()));
    db.save_changes_async_accepting(false).await?;
    *recorder.outcome.lock().unwrap() = Some(Ok(result));
    db.save_changes_async().await?;
    assert_eq!((entry.entity().read().id, entry.entity().read().version.clone()), (8, vec![1]));
    assert_eq!(entry.state(), EntityState::Unchanged);

    // A value that isn't valid is reported, and doesn't spoil the context.
    let bad = db.orders.add(order("Bob"))?;
    let result = SaveResult { rows_affected: 1, generated_values: vec![part(0, DbValue::Null)] };
    *recorder.outcome.lock().unwrap() = Some(Ok(result));
    assert!(db.save_changes_async().await.is_err());
    assert_eq!(bad.state(), EntityState::Detached);
    assert_eq!(db.change_tracker().entries()?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn values_set_while_saving_without_detection() -> Result<()> {
    let (db, recorder) = context();
    db.change_tracker().set_auto_detect_changes_enabled(false);
    let stored = db.orders.attach(Order { id: 50, ..Default::default() })?;
    stored.property(|o| o.customer).set_current_value("Bob".into())?;
    let added = db.orders.add(order("Ann"))?;
    let (saved, result) = while_saving(&db, &recorder, || -> Result<()> {
        stored.property(|o| o.customer).set_current_value("Cat".into())?;
        added.property(|o| o.customer).set_current_value("Dan".into())
    })
    .await;
    result?;
    assert_eq!(saved?, 2);
    assert_eq!((stored.state(), added.state()), (EntityState::Modified, EntityState::Modified));
    recorder.saved.lock().unwrap().clear();
    assert_eq!(db.save_changes_async().await?, 2);
    assert!(recorder.saved.lock().unwrap().iter().all(|s| s.2 == ["customer"]));
    // Setting the value that was saved is no change.
    stored.property(|o| o.customer).set_current_value("Eve".into())?;
    let (saved, result) =
        while_saving(&db, &recorder, || stored.property(|o| o.customer).set_current_value("Eve".into())).await;
    result?;
    assert_eq!((saved?, stored.state()), (1, EntityState::Unchanged));
    Ok(())
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the mistake that this is about
async fn an_entity_that_misses_its_generated_values() -> Result<()> {
    let (db, recorder) = context();
    let entry = db.orders.add(order("Ann"))?;
    let entity = entry.entity();
    let gate = Arc::new(Notify::new());
    *recorder.gate.lock().unwrap() = Some(gate.clone());
    let (saved, guard) = tokio::join!(db.save_changes_async(), async {
        let guard = entity.read();
        gate.notify_one();
        guard
    });
    let error = saved.unwrap_err();
    assert!(error.message().starts_with("The changes were saved, but the values"), "{error}");
    assert!(error.inner_exception().unwrap().message().contains("still borrowed"));
    drop(guard);
    // The entity doesn't have the key of its row, so it isn't tracked.
    assert_eq!((entry.state(), entity.read().id), (EntityState::Detached, 0));
    assert_eq!(db.save_changes_async().await?, 0);
    Ok(())
}

#[tokio::test]
async fn changes_found_while_saving_without_detection() -> Result<()> {
    let (db, recorder) = context();
    db.change_tracker().set_auto_detect_changes_enabled(false);
    let stored = db.orders.attach(Order { id: 50, customer: "Ann".into(), number: 1, ..Default::default() })?;
    stored.property(|o| o.customer).set_current_value("Bob".into())?;
    let added = db.orders.add(order("Ann"))?;
    let (saved, result) = while_saving(&db, &recorder, || -> Result<()> {
        // Back to the value before the save, and a generated property.
        stored.entity().write().customer = "Ann".into();
        added.property(|o| o.number).set_current_value(500)?;
        db.change_tracker().detect_changes()
    })
    .await;
    result?;
    assert_eq!(saved?, 2);
    assert_eq!((stored.state(), added.state()), (EntityState::Modified, EntityState::Modified));
    assert_eq!((added.entity().read().number, added.original_values()?.get(|o| o.number)?), (500, 2));
    recorder.saved.lock().unwrap().clear();
    assert_eq!(db.save_changes_async().await?, 2);
    let modified: Vec<_> = recorder.saved.lock().unwrap().iter().map(|s| s.2.join(",")).collect();
    // In the order of their keys.
    assert_eq!(modified, ["number", "customer"]);
    Ok(())
}

#[tokio::test]
async fn a_key_that_is_taken_back_is_generated() -> Result<()> {
    let (db, _) = context();
    let entry = db.orders.add(Order { id: 42, ..Default::default() })?;
    entry.entity().write().id = 0;
    db.save_changes_async().await?;
    assert_eq!(entry.entity().read().id, 1);
    assert!(Tracked::ptr_eq(&db.orders.find_async(1).await?.unwrap(), &entry.entity()));
    Ok(())
}

#[tokio::test]
async fn the_entity_never_gets_a_temporary_value() -> Result<()> {
    let (db, _) = context();
    let entry = db.orders.add(order("Ann"))?;
    let mut values = entry.current_values()?;
    values.set(|o| o.customer, "Bob".into());
    entry.set_current_values(&values)?;
    let id = entry.property(|o| o.id);
    id.set_current_value(id.current_value()?)?;
    assert!(id.is_temporary());
    assert_eq!((entry.entity().read().id, entry.entity().read().customer.as_str()), (0, "Bob"));
    db.save_changes_async().await?;
    assert_eq!(entry.entity().read().id, 1);
    Ok(())
}

#[test]
fn temporary_values_are_counted_by_property() -> Result<()> {
    let (db, _) = context();
    for _ in 0..200 {
        db.orders.add(order("Ann"))?;
    }
    assert!(db.tinies.add(Tiny::default())?.property(|t| t.id).is_temporary());
    Ok(())
}

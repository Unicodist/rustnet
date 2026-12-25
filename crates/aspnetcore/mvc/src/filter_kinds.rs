//! How `filter!` and its like find out which kinds of filter a type is.
//!
//! Each kind has a method on `Probe<F>` for an `F` of that kind, and one of
//! the same name on `&Probe<F>` that does nothing. A call finds the first one
//! before the second.

#![allow(missing_docs)]

use crate::filters::*;
use std::sync::Arc;

/// Asks which kinds of filter `F` is.
#[allow(missing_debug_implementations)]
pub struct Probe<F>(Arc<F>);

impl<F> Probe<F> {
    pub fn new(filter: Arc<F>) -> Self {
        Self(filter)
    }

    pub fn instance(&self) -> FilterInstance {
        FilterInstance::empty(std::any::type_name::<F>())
    }
}

macro_rules! kinds {
    ($($filter:ident $marker:ident $is:ident $is_not:ident $method:ident |$object:ident, $instance:ident| $set:expr;)*) => {
        $(
            /// Marks a type that is this kind of filter.
            #[derive(Debug)]
            pub struct $marker;

            impl<F: $filter> IntoFilter<$marker> for F {
                fn into_filter(self) -> Filter {
                    let probe = Probe::new(Arc::new(self));
                    let mut instance = probe.instance();
                    probe.$method(&mut instance);
                    Filter::from_instance(instance)
                }
            }

            pub trait $is {
                fn $method(&self, instance: &mut FilterInstance);
            }
            impl<F: $filter> $is for Probe<F> {
                fn $method(&self, $instance: &mut FilterInstance) {
                    let $object = &self.0;
                    $set
                }
            }

            pub trait $is_not {
                fn $method(&self, _: &mut FilterInstance) {}
            }
            impl<F> $is_not for &Probe<F> {}
        )*
    };
}

// In .NET, an object that is both sync and async is only async, so the async
// kinds come later. One that always runs is also a result filter, so that
// `add` finds two kinds and doesn't compile, instead of forgetting one.
kinds! {
    IActionFilter ActionKind IsAction IsNoAction action |filter, instance|
        instance.action = Some(ActionFilter::Sync(filter.clone()));
    IAsyncActionFilter AsyncActionKind IsAsyncAction IsNoAsyncAction async_action |filter, instance|
        instance.action = Some(ActionFilter::Async(filter.clone()));
    IExceptionFilter ExceptionKind IsException IsNoException exception |filter, instance|
        instance.exception = Some(ExceptionFilter::Sync(filter.clone()));
    IAsyncExceptionFilter AsyncExceptionKind IsAsyncException IsNoAsyncException async_exception |filter, instance|
        instance.exception = Some(ExceptionFilter::Async(filter.clone()));
    IResultFilter ResultKind IsResult IsNoResult result |filter, instance|
        instance.result = Some(ResultFilter::Sync(filter.clone()));
    IAsyncResultFilter AsyncResultKind IsAsyncResult IsNoAsyncResult async_result |filter, instance|
        instance.result = Some(ResultFilter::Async(filter.clone()));
    IAlwaysRunResultFilter AlwaysRunKind IsAlwaysRun IsNoAlwaysRun always_run |_filter, instance|
        instance.always_runs = true;
    IAsyncAlwaysRunResultFilter AsyncAlwaysRunKind IsAsyncAlwaysRun IsNoAsyncAlwaysRun async_always_run |_filter, instance|
        instance.always_runs = true;
}

macro_rules! check {
    ($($check:ident $filter:ident [$($by:tt)*];)*) => {
        $(
            pub trait $check {
                fn check(&self) {}
            }
            impl<F: $filter> $check for $($by)* Probe<F> {}
        )*
    };
}
check! {
    ChecksAction IActionFilter [&&&&&&];
    ChecksAsyncAction IAsyncActionFilter [&&&&&];
    ChecksException IExceptionFilter [&&&&];
    ChecksAsyncException IAsyncExceptionFilter [&&&];
    ChecksResult IResultFilter [&&];
    ChecksAsyncResult IAsyncResultFilter [&];
}

/// `check` of a type that is no filter, which doesn't compile.
pub trait ChecksNothing<F> {
    fn check(&self)
    where
        F: IFilterMetadata,
    {
    }
}
impl<F> ChecksNothing<F> for Probe<F> {}

/// Nothing implements this. It is for the message.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a filter",
    label = "not a filter",
    note = "implement `IActionFilter`, `IExceptionFilter`, `IResultFilter` or one of their async versions"
)]
pub trait IFilterMetadata {}

/// `new X()` as a filter: `#[filter(X)]` on a controller or an action, and
/// for objects that are more than one kind of filter,
/// [`FilterCollection::add`]`(filter!(X))`. One instance serves every
/// request.
///
/// `filter!(X, order = 1)` sets the [order](Filter::with_order).
#[macro_export]
macro_rules! filter {
    ($filter:expr, order = $order:expr $(,)?) => {
        $crate::filter!($filter).with_order($order)
    };
    ($filter:expr $(,)?) => {
        $crate::__mvc::Filter::from_instance($crate::__filter_instance!(::std::sync::Arc::new($filter)))
    };
}

/// `[TypeFilter(typeof(X))]`: a filter that is created for each request, with
/// its dependencies injected; `X` derives `Injectable`. As
/// `#[type_filter(X)]` on a controller or an action, or for
/// [`FilterCollection::add`].
///
/// `type_filter!(X, order = 1)` sets the [order](Filter::with_order).
#[macro_export]
macro_rules! type_filter {
    ($filter:ty, order = $order:expr $(,)?) => {
        $crate::type_filter!($filter).with_order($order)
    };
    ($filter:ty $(,)?) => {
        $crate::__mvc::Filter::from_factory(|services| {
            let filter = <$filter as $crate::__mvc::Injectable>::create(services)?;
            ::core::result::Result::Ok($crate::__filter_instance!(::std::sync::Arc::new(filter)))
        })
    };
}

/// `[ServiceFilter(typeof(X))]`: a filter from the container, where it must
/// be registered, such as with `services.add_scoped::<X, X>()`. As
/// `#[service_filter(X)]` on a controller or an action, or for
/// [`FilterCollection::add`].
///
/// `service_filter!(X, order = 1)` sets the [order](Filter::with_order).
#[macro_export]
macro_rules! service_filter {
    ($filter:ty, order = $order:expr $(,)?) => {
        $crate::service_filter!($filter).with_order($order)
    };
    ($filter:ty $(,)?) => {
        $crate::__mvc::Filter::from_factory(|services| {
            let filter = $crate::__mvc::required_service::<$filter>(services)?;
            ::core::result::Result::Ok($crate::__filter_instance!(filter))
        })
    };
}

/// The filter in an `Arc`, as each kind that it is.
#[doc(hidden)]
#[macro_export]
macro_rules! __filter_instance {
    ($filter:expr) => {{
        #[allow(unused_imports)]
        use $crate::__mvc::filter_kinds::*;
        let probe = $crate::__mvc::filter_kinds::Probe::new($filter);
        (&&&&&&&probe).check();
        let mut instance = probe.instance();
        (&probe).action(&mut instance);
        (&probe).async_action(&mut instance);
        (&probe).exception(&mut instance);
        (&probe).async_exception(&mut instance);
        (&probe).result(&mut instance);
        (&probe).async_result(&mut instance);
        (&probe).always_run(&mut instance);
        (&probe).async_always_run(&mut instance);
        instance
    }};
}

//! What the crates of schemes need for their events: functions of the
//! application that are called with a context.

use crate::{AuthenticationFuture, AuthenticationHandlerContext};
use rustnet_aspnetcore_http::HttpContext;
use rustnet_system::Result;
use std::sync::Arc;

pub type Event<C> = Option<Arc<dyn Fn(C) -> AuthenticationFuture<'static, ()> + Send + Sync>>;

pub async fn raise<C>(event: &Event<C>, context: C) -> Result<()> {
    match event {
        Some(event) => event(context).await,
        None => Ok(()),
    }
}

/// `BaseContext<TOptions>`
#[derive(Debug)]
pub struct BaseContext<O> {
    pub http_context: HttpContext,
    pub options: Arc<O>,
    pub scheme: Arc<str>,
}

impl<O> BaseContext<O> {
    pub fn new(context: &AuthenticationHandlerContext<O>) -> Self {
        Self {
            http_context: context.http_context().clone(),
            options: context.options().clone(),
            scheme: context.scheme().name().into(),
        }
    }
}

impl<O> Clone for BaseContext<O> {
    fn clone(&self) -> Self {
        Self { http_context: self.http_context.clone(), options: self.options.clone(), scheme: self.scheme.clone() }
    }
}

/// Implements a struct with one `Event` for each method.
#[macro_export]
#[doc(hidden)]
macro_rules! __authentication_events {
    ($events:ident { $($(#[$doc:meta])* $name:ident => $field:ident($context:ty);)* }) => {
        impl $events {
            $($(#[$doc])*
            pub fn $name<F, Fut>(&mut self, event: F) -> &mut Self
            where
                F: Fn($context) -> Fut + Send + Sync + 'static,
                Fut: ::std::future::Future<Output = ::rustnet_system::Result<()>> + Send + 'static,
            {
                self.$field = Some(::std::sync::Arc::new(move |context| Box::pin(event(context))));
                self
            })*
        }

        impl ::std::fmt::Debug for $events {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.debug_struct(stringify!($events))$(.field(stringify!($field), &self.$field.is_some()))*.finish()
            }
        }
    };
}

/// The members that every context has, from its field `base`.
#[macro_export]
#[doc(hidden)]
macro_rules! __authentication_context {
    ($context:ident, $options:ty) => {
        impl $context {
            /// `HttpContext`
            pub fn http_context(&self) -> &::rustnet_aspnetcore_http::HttpContext {
                &self.base.http_context
            }

            /// `Options`
            pub fn options(&self) -> &$options {
                &self.base.options
            }

            /// `Scheme.Name`
            pub fn scheme_name(&self) -> &str {
                &self.base.scheme
            }
        }

        impl ::std::fmt::Debug for $context {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.debug_struct(stringify!($context)).field("scheme", &self.base.scheme).finish_non_exhaustive()
            }
        }
    };
}

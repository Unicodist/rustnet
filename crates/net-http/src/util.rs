//! Small helpers.

use std::future::Future;
use std::net::Ipv6Addr;
use std::pin::pin;
use std::task::Poll;

use rustnet_system::{Exception, Result};
use rustnet_threading::CancellationToken;
use rustnet_uri::{Uri, UriComponents, UriFormat};

/// Runs `future` until it completes or `token` is canceled, in which case
/// the future is dropped and `OperationCanceledException` is returned (the
/// exception .NET throws for a caller's token).
pub(crate) async fn cancellable<T>(future: impl Future<Output = Result<T>>, token: &CancellationToken) -> Result<T> {
    if !token.can_be_canceled() {
        return future.await;
    }
    if token.is_cancellation_requested() {
        return Err(Exception::task_canceled());
    }
    let mut future = pin!(future);
    let mut canceled = pin!(token.when_canceled());
    std::future::poll_fn(|cx| {
        if let Poll::Ready(r) = future.as_mut().poll(cx) {
            return Poll::Ready(r);
        }
        match canceled.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(Exception::task_canceled())),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

/// A URI for `Debug` output: without the `user:password` part.
pub(crate) fn without_user_info(uri: &Uri) -> String {
    if !uri.is_absolute_uri() {
        return uri.to_string();
    }
    let shown = UriComponents::SCHEME
        | UriComponents::HOST
        | UriComponents::PORT
        | UriComponents::PATH
        | UriComponents::QUERY
        | UriComponents::FRAGMENT;
    uri.get_components(shown, UriFormat::UriEscaped).unwrap_or_else(|_| "(invalid)".to_owned())
}

/// Splits the zone off an IPv6 host without brackets: `fe80::1%eth0`, or
/// `fe80::1%25eth0` as RFC 6874 writes it in a URI (.NET only takes the
/// first form). Only link-local addresses need one; others, for which
/// resolvers may refuse it, lose theirs.
pub(crate) fn split_zone(host: &str) -> (&str, Option<&str>) {
    match host.split_once('%') {
        Some((address, _)) if !address.parse().is_ok_and(|ip: Ipv6Addr| ip.is_unicast_link_local()) => (address, None),
        Some((address, zone)) => {
            (address, Some(zone.strip_prefix("25").filter(|decoded| !decoded.is_empty()).unwrap_or(zone)))
        }
        None => (host, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones() {
        assert_eq!(split_zone("fe80::1"), ("fe80::1", None));
        assert_eq!(split_zone("fe80::1%eth0"), ("fe80::1", Some("eth0")));
        assert_eq!(split_zone("fe80::1%25eth0"), ("fe80::1", Some("eth0")));
        assert_eq!(split_zone("fe80::1%254"), ("fe80::1", Some("4")));
        assert_eq!(split_zone("fe80::1%25"), ("fe80::1", Some("25")));
        assert_eq!(split_zone("::1%lo"), ("::1", None));
    }

    #[test]
    fn user_info_is_left_out() {
        let shown = |uri| without_user_info(&Uri::with_kind(uri, rustnet_uri::UriKind::RelativeOrAbsolute).unwrap());
        assert_eq!(shown("http://user:pass@example.com:8080/a?b=c#d"), "http://example.com:8080/a?b=c#d");
        assert_eq!(shown("https://example.com/"), "https://example.com/");
        assert_eq!(shown("a/b?c"), "a/b?c");
    }
}

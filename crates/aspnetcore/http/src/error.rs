//! `BadHttpRequestException`.

use crate::StatusCodes;
use rustnet_system::{Exception, ExceptionKind};

const TYPE_NAME: &str = "Microsoft.AspNetCore.Http.BadHttpRequestException";
const STATUS_CODE_KEY: &str = "StatusCode";

/// `new BadHttpRequestException(message, statusCode)`: the client sent a
/// request the application can't process. Unhandled, it becomes a response
/// with `status_code` rather than a 500.
///
/// ```
/// use rustnet_aspnetcore_http::{BadHttpRequestExceptionExt, bad_http_request_exception};
///
/// let ex = bad_http_request_exception("Too big.", 413);
/// assert_eq!(ex.bad_request_status_code(), Some(413));
/// ```
pub fn bad_http_request_exception(message: impl Into<String>, status_code: u16) -> Exception {
    Exception::of_kind(ExceptionKind::Custom(TYPE_NAME.to_owned()), message)
        .with_data(STATUS_CODE_KEY, status_code.to_string())
}

/// `BadHttpRequestException.StatusCode`, on any [`Exception`].
pub trait BadHttpRequestExceptionExt {
    /// `ex is BadHttpRequestException bad ? bad.StatusCode : null`
    fn bad_request_status_code(&self) -> Option<u16>;
}

impl BadHttpRequestExceptionExt for Exception {
    fn bad_request_status_code(&self) -> Option<u16> {
        matches!(self.kind(), ExceptionKind::Custom(name) if name == TYPE_NAME).then(|| {
            self.data()
                .iter()
                .find(|(key, _)| key == STATUS_CODE_KEY)
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(StatusCodes::STATUS_400_BAD_REQUEST)
        })
    }
}

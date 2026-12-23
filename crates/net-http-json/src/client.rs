//! `HttpClientJsonExtensions`.

use std::future::Future;

use rustnet_net_http::{HttpClient, HttpCompletionOption, HttpResponseMessage, IntoRequestUri};
use rustnet_system::Result;
use rustnet_threading::CancellationToken;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::content::{content_encoding, read};
use crate::{JsonAsyncEnumerable, JsonContent};

mod sealed {
    pub trait Sealed {}
    impl Sealed for rustnet_net_http::HttpClient {}
}

/// `HttpClientJsonExtensions`: requests with JSON bodies.
///
/// The `get` and `delete` methods fail with `HttpRequestException` unless the
/// response is 2xx, and with `JsonException` (see
/// [`JsonExceptionExt`](crate::JsonExceptionExt)) if its body is not valid
/// JSON or not a `T`. The client's timeout, cancellation and
/// `max_response_content_buffer_size` cover reading the body too.
pub trait HttpClientJsonExtensions: sealed::Sealed {
    /// `GetFromJsonAsync<T>(requestUri)`
    ///
    /// ```no_run
    /// # use rustnet_net_http::HttpClient;
    /// use rustnet_net_http_json::HttpClientJsonExtensions;
    ///
    /// # async fn run(client: HttpClient) -> rustnet_system::Result<()> {
    /// let names = client.get_from_json_async::<Vec<String>>("https://example.com/names").await?;
    /// # Ok(()) }
    /// ```
    fn get_from_json_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
    ) -> impl Future<Output = Result<T>> + Send;

    /// `GetFromJsonAsync<T>(requestUri, cancellationToken)`
    fn get_from_json_with_token_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<T>> + Send;

    /// `DeleteFromJsonAsync<T>(requestUri)`: sends a `DELETE` and reads the
    /// JSON it returns.
    fn delete_from_json_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
    ) -> impl Future<Output = Result<T>> + Send;

    /// `DeleteFromJsonAsync<T>(requestUri, cancellationToken)`
    fn delete_from_json_with_token_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<T>> + Send;

    /// `PostAsJsonAsync(requestUri, value)`: fails like
    /// [`JsonContent::create`] if `value` has no JSON form.
    fn post_as_json_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send;

    /// `PostAsJsonAsync(requestUri, value, cancellationToken)`
    fn post_as_json_with_token_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send;

    /// `PutAsJsonAsync(requestUri, value)`
    fn put_as_json_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send;

    /// `PutAsJsonAsync(requestUri, value, cancellationToken)`
    fn put_as_json_with_token_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send;

    /// `PatchAsJsonAsync(requestUri, value)`
    fn patch_as_json_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send;

    /// `PatchAsJsonAsync(requestUri, value, cancellationToken)`
    fn patch_as_json_with_token_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send;

    /// `GetFromJsonAsAsyncEnumerable<T>(requestUri)`: the elements of a JSON
    /// array, each as soon as it has arrived. The request is sent when the
    /// first one is asked for; the client's timeout only covers waiting for
    /// the response headers, and `max_response_content_buffer_size` applies
    /// to each element, so the array itself can be endless.
    ///
    /// ```no_run
    /// # use rustnet_net_http::HttpClient;
    /// use rustnet_net_http_json::HttpClientJsonExtensions;
    ///
    /// # async fn run(client: HttpClient) -> rustnet_system::Result<()> {
    /// let mut prices = client.get_from_json_as_async_enumerable::<f64>("https://example.com/prices");
    /// while let Some(price) = prices.move_next_async().await? {
    ///     println!("{price}");
    /// }
    /// # Ok(()) }
    /// ```
    fn get_from_json_as_async_enumerable<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
    ) -> JsonAsyncEnumerable<'_, T>;

    /// `GetFromJsonAsAsyncEnumerable<T>(requestUri, cancellationToken)`
    fn get_from_json_as_async_enumerable_with_token<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> JsonAsyncEnumerable<'_, T>;
}

async fn read_success<T: DeserializeOwned>(mut response: HttpResponseMessage) -> Result<T> {
    response.ensure_success_status_code()?;
    read(&mut response.content).await
}

/// The URI and body are made before the future, so neither has to be `Send`.
macro_rules! send_json {
    ($client:ident.$send:ident($uri:ident, $value:ident $(, $token:ident)?)) => {{
        let parts = $uri.into_request_uri().and_then(|uri| Ok((uri, JsonContent::create($value)?)));
        async move {
            let (uri, content) = parts?;
            $client.$send(uri, content $(, $token)?).await
        }
    }};
}

impl HttpClientJsonExtensions for HttpClient {
    fn get_from_json_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
    ) -> impl Future<Output = Result<T>> + Send {
        let uri = request_uri.into_request_uri();
        async move { read_success(self.get_async(uri?).await?).await }
    }

    fn get_from_json_with_token_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<T>> + Send {
        let uri = request_uri.into_request_uri();
        async move { read_success(self.get_with_token_async(uri?, cancellation_token).await?).await }
    }

    fn delete_from_json_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
    ) -> impl Future<Output = Result<T>> + Send {
        let uri = request_uri.into_request_uri();
        async move { read_success(self.delete_async(uri?).await?).await }
    }

    fn delete_from_json_with_token_async<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<T>> + Send {
        let uri = request_uri.into_request_uri();
        async move { read_success(self.delete_with_token_async(uri?, cancellation_token).await?).await }
    }

    fn post_as_json_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send {
        send_json!(self.post_async(request_uri, value))
    }

    fn post_as_json_with_token_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send {
        send_json!(self.post_with_token_async(request_uri, value, cancellation_token))
    }

    fn put_as_json_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send {
        send_json!(self.put_async(request_uri, value))
    }

    fn put_as_json_with_token_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send {
        send_json!(self.put_with_token_async(request_uri, value, cancellation_token))
    }

    fn patch_as_json_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send {
        send_json!(self.patch_async(request_uri, value))
    }

    fn patch_as_json_with_token_async<T: Serialize + ?Sized>(
        &self,
        request_uri: impl IntoRequestUri,
        value: &T,
        cancellation_token: &CancellationToken,
    ) -> impl Future<Output = Result<HttpResponseMessage>> + Send {
        send_json!(self.patch_with_token_async(request_uri, value, cancellation_token))
    }

    fn get_from_json_as_async_enumerable<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
    ) -> JsonAsyncEnumerable<'_, T> {
        self.get_from_json_as_async_enumerable_with_token(request_uri, &CancellationToken::none())
    }

    fn get_from_json_as_async_enumerable_with_token<T: DeserializeOwned>(
        &self,
        request_uri: impl IntoRequestUri,
        cancellation_token: &CancellationToken,
    ) -> JsonAsyncEnumerable<'_, T> {
        let uri = request_uri.into_request_uri();
        let token = cancellation_token.clone();
        JsonAsyncEnumerable::new(
            async move {
                let option = HttpCompletionOption::ResponseHeadersRead;
                let mut response = self.get_with_option_and_token_async(uri?, option, &token).await?;
                response.ensure_success_status_code()?;
                let limit = self.max_response_content_buffer_size();
                if response.content.headers.content_length().is_some_and(|l| l as u64 > limit as u64) {
                    // The error for a body over the limit.
                    response.content.load_into_buffer_with_max_async(limit).await?;
                }
                let encoding = content_encoding(&response.content)?;
                Ok((response.content.read_as_stream_async().await?, encoding))
            },
            self.max_response_content_buffer_size(),
            cancellation_token,
        )
    }
}

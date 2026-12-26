//! # rustnet
//!
//! A .NET-style base class library for Rust. Modules mirror .NET namespaces,
//! type names match .NET, and methods use the .NET names in `snake_case`.
//!
//! Like .NET's NuGet packages, each namespace is a separate crate. This
//! umbrella crate re-exports them behind Cargo features (`collections`, `immutable`,
//! `concurrent`, `linq`, `linq-async`, `io`, `uri`, `numerics`, `regex`, `dependency-injection`, `options`, `configuration` with its JSON,
//! environment-variable and command-line providers, `options-configuration`, `logging`,
//! `logging-configuration` and `text-json` are on by default; `threading` adds `Task`, `CancellationToken` and
//! friends, `http` adds `System.Net.Http`, `http-json` adds `System.Net.Http.Json`, `http-client-factory` adds `IHttpClientFactory`, `efcore` adds the object-relational mapper (with `efcore-sqlite`, `efcore-postgresql`, or `efcore-in-memory` for tests), `logging-console`, `logging-debug` and `logging-log` add log providers, `hosting` adds
//! the generic host, `file-providers` and `health-checks` add those extensions, `aspnetcore` adds
//! `WebApplication`, minimal APIs and static files, with `x509-certificates` (and `aspnetcore-mvc-testing` for tests), and
//! `desktop` adds windows with a web user interface), so an
//! app compiles only what it uses. See `ROADMAP.md` in the repository for what is coming next.
//!
#![cfg_attr(feature = "linq", doc = include_str!("../docs/overview.md"))]

/// The `System` namespace.
pub mod system {
    pub use rustnet_system::{
        AdjustmentRule, Base64FormattingOptions, CompositeFormat, Convert, ConvertToBase, DateOnly, DateTime,
        DateTimeKind, DateTimeOffset, DayOfWeek, Decimal, DecimalOperand, DisposeAsyncFuture, DisposedFlag,
        Environment, EnvironmentVariableTarget, Exception, ExceptionKind, FormatArg, Guid, IAsyncDisposable,
        IConvertible, ICustomFormatter, IDisposable, IFormattable, INumberBase, IParsable, Lazy, Math, MathAbs,
        MathBigMul, MathDivRem, MathF, MathFloat, MathMinMax, MathRound, MathSign, MidpointRounding, OperatingSystem,
        PlatformID, ProcessCpuUsage, Random, RandomFloat, RandomInteger, Result, SharedRandom, SpecialFolder,
        SpecialFolderOption, StringExtensions, TimeOnly, TimeSpan, TimeZoneInfo, TransitionTime, TypeCode, Using,
        Version, ZonedTime, append_format, decimal, string, string_format, string_format_with_provider, throw,
        throw_if_null, using, using_async,
    };
    #[cfg(feature = "uri")]
    pub use rustnet_uri::{
        Uri, UriBuilder, UriComponents, UriCreationOptions, UriFormat, UriHostNameType, UriKind, UriPartial,
    };

    /// `System.Globalization`
    pub mod globalization {
        pub use rustnet_system::globalization::{
            DateTimeStyles, IFormatProvider, NumberFormatInfo, NumberStyles, TimeSpanStyles,
        };
    }

    /// `System.Numerics`
    pub mod numerics {
        pub use rustnet_system::INumberBase;

        #[cfg(feature = "numerics")]
        pub use rustnet_runtime_numerics::{BigInteger, BigIntegerOperand};
    }

    /// `System.Text`
    pub mod text {
        pub use rustnet_system::{CompositeFormat, Decoder, Encoding, StringBuilder};

        /// `System.Text.RegularExpressions`
        #[cfg(feature = "regex")]
        pub mod regular_expressions {
            pub use rustnet_text_regular_expressions::*;
        }

        /// `System.Text.Json`: `JsonSerializer`, `JsonDocument`,
        /// `Utf8JsonReader` and `Utf8JsonWriter`.
        #[cfg(feature = "text-json")]
        pub mod json {
            #[cfg(feature = "threading")]
            pub use rustnet_text_json::DeserializeAsyncEnumerable;
            pub use rustnet_text_json::{
                ArrayEnumerator, JsonCommentHandling, JsonDocument, JsonDocumentOptions, JsonElement, JsonEncodedText,
                JsonExceptionExt, JsonIgnoreCondition, JsonNamingPolicy, JsonNumberHandling, JsonNumberValue,
                JsonProperty, JsonPropertyName, JsonReaderOptions, JsonReaderState, JsonSerializer,
                JsonSerializerOptions, JsonStringValue, JsonTokenType, JsonUnmappedMemberHandling, JsonValueKind,
                JsonWriterOptions, ObjectEnumerator, Utf8JsonReader, Utf8JsonWriter,
            };
        }

        /// `System.Text.Encodings`
        #[cfg(feature = "text-json")]
        pub mod encodings {
            /// `System.Text.Encodings.Web`
            pub mod web {
                pub use rustnet_text_json::JavaScriptEncoder;
            }
        }
    }

    /// `System.Collections`
    #[cfg(any(feature = "collections", feature = "immutable", feature = "concurrent"))]
    pub mod collections {
        /// `System.Collections.Generic`
        #[cfg(feature = "collections")]
        pub mod generic {
            pub use rustnet_collections::{
                DefaultComparer, Dictionary, HashSet, IComparer, LinkedList, LinkedListNode, List, PriorityQueue,
                Queue, SortedDictionary, SortedList, SortedSet, Stack, dict, list,
            };
        }

        /// `System.Collections.ObjectModel`
        #[cfg(feature = "collections")]
        pub mod object_model {
            pub use rustnet_collections::{ObservableCollection, ReadOnlyCollection, ReadOnlyDictionary};
        }

        /// `System.Collections.Concurrent`
        #[cfg(feature = "concurrent")]
        pub mod concurrent {
            pub use rustnet_collections_concurrent::*;
        }

        /// `System.Collections.Immutable`
        #[cfg(feature = "immutable")]
        pub mod immutable {
            pub use rustnet_collections_immutable::*;
        }

        /// `System.Collections.Specialized`
        #[cfg(feature = "collections")]
        pub mod specialized {
            pub use rustnet_collections::{
                EventToken, INotifyCollectionChanged, NotifyCollectionChangedAction, NotifyCollectionChangedEventArgs,
            };
        }
    }

    /// `System.ComponentModel`
    #[cfg(feature = "collections")]
    pub mod component_model {
        pub use rustnet_collections::{EventToken, INotifyPropertyChanged, PropertyChangedEventArgs};
    }

    /// `System.Threading`
    #[cfg(feature = "threading")]
    pub mod threading {
        pub use rustnet_threading::{
            CancellationToken, CancellationTokenRegistration, CancellationTokenSource, PeriodicTimer, SemaphoreSlim,
            SemaphoreWaitAsync, Timeout, Timer, WhenCanceled,
        };

        /// `System.Threading.Channels`
        pub mod channels {
            pub use rustnet_threading::{
                BoundedChannelFullMode, BoundedChannelOptions, Channel, ChannelReader, ChannelWriter, ReadAllAsync,
                ReadAsync, UnboundedChannelOptions, WaitToReadAsync, WaitToWriteAsync, WriteAsync,
            };
        }

        /// `System.Threading.Tasks`
        pub mod tasks {
            pub use rustnet_threading::{Task, TaskCompletionSource, TaskStatus, ValueTask, WhenAny, YieldAwaitable};
        }
    }

    /// `System.Security`
    #[cfg(feature = "x509-certificates")]
    pub mod security {
        /// `System.Security.Claims`: users and what is known about them.
        #[cfg(feature = "aspnetcore")]
        pub mod claims {
            pub use rustnet_aspnetcore::{Claim, ClaimTypes, ClaimValueTypes, ClaimsIdentity, ClaimsPrincipal};
        }

        /// `System.Security.Cryptography`
        pub mod cryptography {
            /// `System.Security.Cryptography.X509Certificates`
            pub mod x509_certificates {
                pub use rustnet_x509_certificates::{X509Certificate2, X509CertificateLoader};
            }
        }

        /// `System.Security.Authentication`
        #[cfg(feature = "aspnetcore")]
        pub mod authentication {
            pub use rustnet_aspnetcore::SslProtocols;
        }
    }

    /// `System.Net`
    #[cfg(feature = "http")]
    pub mod net {
        pub use rustnet_net_http::{
            Cookie, CookieCollection, CookieContainer, DecompressionMethods, HttpStatusCode, HttpVersion, IWebProxy,
            NetworkCredential, WebProxy,
        };

        /// `System.Net.Security`
        pub mod security {
            pub use rustnet_net_http::{
                RemoteCertificate, RemoteCertificateValidationCallback, SslClientAuthenticationOptions, SslPolicyErrors,
            };
        }

        /// `System.Net.Http`, with `System.Net.Http.Headers` as
        /// [`headers`](http::headers).
        pub mod http {
            pub use rustnet_net_http::*;

            /// The factory interfaces, which .NET puts in this namespace
            /// too. See [`microsoft::extensions::http`](crate::microsoft::extensions::http).
            #[cfg(feature = "http-client-factory")]
            pub use rustnet_extensions_http::{
                HttpClientFactoryExtensions, HttpMessageHandlerFactoryExtensions, IHttpClientFactory,
                IHttpMessageHandlerFactory,
            };

            /// `System.Net.Http.Json`
            #[cfg(feature = "http-json")]
            pub mod json {
                pub use rustnet_net_http_json::*;
            }
        }
    }

    /// `System.IO`
    #[cfg(feature = "io")]
    pub mod io {
        pub use rustnet_io::*;
    }

    /// `System.Linq`
    #[cfg(feature = "linq")]
    pub mod linq {
        pub use rustnet_linq::{
            Averageable, DefaultIfEmpty, Enumerable, Grouping, IEnumerable, Lookup, OrderedEnumerable, RangeIterator,
        };
        #[cfg(feature = "linq-async")]
        pub use rustnet_linq_async::{
            AsyncEnumerable, IAsyncEnumerable, OrderedAsyncEnumerable, ToAsyncEnumerable, Yielder, async_enumerable,
            try_async_enumerable,
        };

        /// The stream types returned by the `IAsyncEnumerable` operators, plus
        /// `Stream` itself for implementing async sequences by hand.
        #[cfg(feature = "linq-async")]
        pub mod async_streams {
            pub use rustnet_linq_async::adapters::*;
            pub use rustnet_linq_async::{AsyncIterator, NextAsync, Stream, TryAsyncIterator, YieldReturn};
        }
    }
}

/// Desktop applications with a web user interface, as in Electron.
/// .NET has no namespace for this.
///
/// ```no_run
/// use rustnet::prelude::*;
///
/// fn main() -> Result<()> {
///     let app = DesktopApplication::create_builder().build()?;
///     app.handle("greet", |_event, name: String| async move { Ok(format!("Hello, {name}!")) })?;
///     app.create_window(BrowserWindowOptions { title: "My app".into(), ..Default::default() })?;
///     app.run()
/// }
/// ```
#[cfg(feature = "desktop")]
pub mod desktop {
    pub use rustnet_desktop::{
        BrowserWindow, BrowserWindowOptions, ContentFuture, ContentRange, ContentRangeFuture, DesktopApplication,
        DesktopApplicationBuilder, DesktopApplicationOptions, DesktopOptions, DirectoryContent, EmbeddedContent,
        IContentProvider, IWindowManager, IpcInvokeEvent, PartialContent, WebPermission, WindowManagerExtensions,
        embedded_content,
    };
}

/// The `Microsoft` namespace: `Microsoft.Extensions.*`,
/// `Microsoft.EntityFrameworkCore` and, later, `Microsoft.AspNetCore`.
pub mod microsoft {
    /// `Microsoft.IdentityModel`
    #[cfg(feature = "aspnetcore-jwt-bearer")]
    pub mod identity_model {
        /// `Microsoft.IdentityModel.Tokens`: keys, and what tokens must
        /// satisfy.
        pub mod tokens {
            pub use rustnet_aspnetcore_authentication_jwt_bearer::{
                ECDsaSecurityKey, JsonWebKey, JsonWebKeySet, RsaSecurityKey, SecurityAlgorithms, SecurityKey,
                SecurityTokenDescriptor, SecurityTokenError, SecurityTokenExceptionExt, SigningCredentials,
                SymmetricSecurityKey, TokenValidationParameters, TokenValidationResult,
            };
        }

        /// `Microsoft.IdentityModel.JsonWebTokens`
        pub mod json_web_tokens {
            pub use rustnet_aspnetcore_authentication_jwt_bearer::{JsonWebToken, JsonWebTokenHandler};
        }
    }

    /// `Microsoft.AspNetCore`: `WebApplication`, middleware, routing and
    /// minimal APIs.
    ///
    /// ```no_run
    /// use rustnet::prelude::*;
    ///
    /// fn main() -> Result<()> {
    ///     let builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    ///     let app = builder.build()?;
    ///     app.map_get("/hello/{name}", |FromRoute(name): FromRoute<String>| format!("Hello {name}!"));
    ///     app.run()
    /// }
    /// ```
    #[cfg(feature = "aspnetcore")]
    pub mod asp_net_core {
        /// `Microsoft.AspNetCore.Builder`
        pub mod builder {
            pub use rustnet_aspnetcore::{
                ApplicationBuilder, AuthAppBuilderExtensions, AuthorizationAppBuilderExtensions,
                AuthorizationEndpointConventionBuilderExtensions, ConfigureWebHostBuilder,
                ControllerActionEndpointConventionBuilder, ControllerEndpointRouteBuilderExtensions,
                CookiePolicyAppBuilderExtensions, CookiePolicyOptions, CorsEndpointConventionBuilderExtensions,
                CorsMiddlewareExtensions, DefaultFilesOptions, DeveloperExceptionPageExtensions,
                EndpointConventionBuilderExtensions, EndpointFilterExtensions,
                EndpointRoutingApplicationBuilderExtensions, ExceptionHandlerExtensions, ExceptionHandlerOptions,
                FileServerOptions, HealthCheckApplicationBuilderExtensions, HealthCheckEndpointRouteBuilderExtensions,
                IApplicationBuilder, IEndpointConventionBuilder, IEndpointRouteBuilder, RouteGroupBuilder,
                RouteHandlerBuilder, ServerAddresses, StaticFileOptions, StaticFilesApplicationBuilderExtensions,
                StaticFilesEndpointRouteBuilderExtensions, StatusCodePagesExtensions, StatusCodePagesOptions,
                WebApplication, WebApplicationBuilder, WebApplicationOptions,
            };
        }

        /// `Microsoft.AspNetCore.Http`
        pub mod http {
            pub use rustnet_aspnetcore::{
                BadHttpRequestExceptionExt, ConnectionInfo, CookieBuilder, CookieOptions, CookieSecurePolicy, Endpoint,
                EndpointArguments, EndpointFilterDelegate, EndpointFilterFactoryContext,
                EndpointFilterInvocationContext, EndpointFilterTask, EndpointMetadataCollection, EndpointParameter,
                FeatureCollection, HeaderDictionary, HostString, HttpContext, HttpRequest, HttpResponse, HttpResult,
                HttpTask, HttpValidationProblemDetails, HttpsCompressionMode, IBindableFromHttpContext,
                IEndpointFilter, IMiddleware, IProblemDetailsService, IProblemDetailsWriter, IResult, ItemsDictionary,
                Json, Method, ParameterBinder, PathString, ProblemDetails, ProblemDetailsContext,
                ProblemDetailsExtensions, ProblemDetailsOptions, ProblemDetailsServiceCollectionExtensions,
                ProblemDetailsTask, QueryCollection, QueryString, ReasonPhrases, RequestBody, RequestCookieCollection,
                RequestDelegate, ResponseBodyFilter, ResponseCookies, Results, SameSiteMode,
                SendFileResponseExtensions, StatusCodes, TrackingConsentExtensions, TrackingConsentFeature,
                bad_http_request_exception,
            };
        }

        /// `Microsoft.AspNetCore.Diagnostics`: the exception handler, status
        /// code pages and the developer exception page.
        pub mod diagnostics {
            pub use rustnet_aspnetcore::{
                ExceptionHandledType, ExceptionHandlerFeature, ExceptionHandlerServiceCollectionExtensions,
                ExceptionHandlerSuppressDiagnosticsContext, IExceptionHandler, SkipStatusCodePages, StatusCodeContext,
                StatusCodePagesFeature, StatusCodePagesHandler, StatusCodeReExecuteFeature, StatusCodeSelector,
                SuppressDiagnosticsCallback,
            };

            /// `Microsoft.AspNetCore.Diagnostics.HealthChecks`:
            /// `app.map_health_checks("/healthz")`. The checks themselves are in
            /// [`microsoft::extensions`](crate::microsoft::extensions::diagnostics::health_checks).
            pub mod health_checks {
                pub use rustnet_aspnetcore::{
                    HealthCheckApplicationBuilderExtensions, HealthCheckEndpointRouteBuilderExtensions,
                    HealthCheckOptions, HealthCheckResponseWriter, ResultStatusCodes,
                };
            }
        }

        /// `Microsoft.AspNetCore.Routing`
        pub mod routing {
            pub use rustnet_aspnetcore::{
                EndpointDataSource, EndpointNameMetadata, EndpointRoutes, HttpMethodMetadata, IEndpointRouteBuilder,
                IRouteConstraint, IRouteHandler, RouteGroupBuilder, RouteHandlerOptions, RouteOptions, RoutePattern,
                RouteValueDictionary, TagsMetadata,
            };
        }

        /// `Microsoft.AspNetCore.Authentication`: finds out who sent a
        /// request, and signs users in and out. JWT bearer tokens need the
        /// feature `aspnetcore-jwt-bearer`.
        pub mod authentication {
            pub use rustnet_aspnetcore::{
                AuthenticateResult, AuthenticationBuilder, AuthenticationFeature, AuthenticationFuture,
                AuthenticationHandler, AuthenticationHandlerContext, AuthenticationHttpContextExtensions,
                AuthenticationOptions, AuthenticationProperties, AuthenticationResultsExtensions, AuthenticationScheme,
                AuthenticationSchemeOptions, AuthenticationSchemeProvider, AuthenticationService,
                AuthenticationServiceCollectionExtensions, AuthenticationTicket, IClaimsTransformation,
                ISecureDataFormat, PolicySchemeHandler, PolicySchemeOptions, TicketDataFormat, TicketSerializer,
            };

            /// `Microsoft.AspNetCore.Authentication.Cookies`: keeps users
            /// signed in with an encrypted cookie.
            pub mod cookies {
                pub use rustnet_aspnetcore::{
                    ChunkingCookieManager, CookieAuthenticationDefaults, CookieAuthenticationEvents,
                    CookieAuthenticationHandler, CookieAuthenticationOptions, CookieExtensions, CookieSignedInContext,
                    CookieSigningInContext, CookieSigningOutContext, CookieSlidingExpirationContext,
                    CookieValidatePrincipalContext, ICookieManager, ITicketStore, RedirectContext,
                };
            }

            /// `Microsoft.AspNetCore.Authentication.JwtBearer`
            #[cfg(feature = "aspnetcore-jwt-bearer")]
            pub mod jwt_bearer {
                pub use rustnet_aspnetcore_authentication_jwt_bearer::{
                    AuthenticationFailedContext, ForbiddenContext, JwtBearerChallengeContext, JwtBearerDefaults,
                    JwtBearerEvents, JwtBearerExtensions, JwtBearerHandler, JwtBearerOptions, MessageReceivedContext,
                    TokenValidatedContext,
                };
            }
        }

        /// `Microsoft.AspNetCore.DataProtection`: encrypts data that leaves
        /// the application and comes back, such as cookies.
        pub mod data_protection {
            pub use rustnet_aspnetcore_data_protection::*;
        }

        /// `Microsoft.AspNetCore.CookiePolicy`: rules for every cookie that
        /// the application sets, and consent to cookies.
        pub mod cookie_policy {
            pub use rustnet_aspnetcore::{
                AppendCookieContext, CookiePolicyAppBuilderExtensions, CookiePolicyOptions,
                CookiePolicyServiceCollectionExtensions, DeleteCookieContext, HttpOnlyPolicy,
            };
        }

        /// `Microsoft.AspNetCore.Authorization`: decides what a user may do.
        pub mod authorization {
            pub use rustnet_aspnetcore::{
                AllowAnonymousAttribute, AssertionRequirement, AuthorizationFailure, AuthorizationFuture,
                AuthorizationHandler, AuthorizationHandlerContext, AuthorizationOptions, AuthorizationPolicy,
                AuthorizationPolicyBuilder, AuthorizationRequirement, AuthorizationResult, AuthorizationService,
                AuthorizationServiceCollectionExtensions, AuthorizeAttribute, ClaimsAuthorizationRequirement,
                DefaultAuthorizationPolicyProvider, DenyAnonymousAuthorizationRequirement, IAuthorizationHandler,
                IAuthorizationPolicyProvider, IAuthorizationRequirement, NameAuthorizationRequirement,
                OperationAuthorizationRequirement, RolesAuthorizationRequirement,
            };
        }

        /// `Microsoft.AspNetCore.Cors`: which websites of other origins may
        /// use the application.
        pub mod cors {
            pub use rustnet_aspnetcore::{
                CorsConstants, CorsOptions, CorsPolicy, CorsPolicyBuilder, CorsPolicyFuture, CorsResult, CorsService,
                CorsServiceCollectionExtensions, DefaultCorsPolicyProvider, DisableCorsAttribute, EnableCorsAttribute,
                ICorsPolicyProvider, ICorsService,
            };
        }

        /// `Microsoft.AspNetCore.Mvc`: controllers
        /// ([`#[api_controller]`](mvc::api_controller)), and where the
        /// parameters of minimal APIs come from.
        pub mod mvc {
            #[doc(hidden)]
            pub use rustnet_aspnetcore::__mvc;
            pub use rustnet_aspnetcore::{
                ActionDescriptor, ActionResult, ApiBehaviorOptions, BindingSource, FromBody, FromHeader, FromQuery,
                FromRoute, FromServices, IController, IMvcBuilder, MvcOptions, MvcServiceCollectionExtensions,
                ParameterDescriptor, api_controller, filter, service_filter, type_filter,
            };

            /// `Microsoft.AspNetCore.Mvc.Testing`: tests of a whole
            /// application, in memory. Needs the feature
            /// `aspnetcore-mvc-testing`.
            #[cfg(feature = "aspnetcore-mvc-testing")]
            pub mod testing {
                pub use rustnet_aspnetcore_mvc_testing::{
                    EntryPoint, EntryPointResult, WebApplicationFactory, WebApplicationFactoryClientOptions,
                    WebHostBuilder, handlers,
                };
            }

            /// `Microsoft.AspNetCore.Mvc.Filters`
            pub mod filters {
                pub use rustnet_aspnetcore::{
                    ActionArguments, ActionExecutedContext, ActionExecutingContext, ActionExecutionDelegate,
                    ExceptionContext, Filter, FilterCollection, IActionFilter, IAlwaysRunResultFilter,
                    IAsyncActionFilter, IAsyncAlwaysRunResultFilter, IAsyncExceptionFilter, IAsyncResultFilter,
                    IExceptionFilter, IResultFilter, IntoFilter, ResultExecutedContext, ResultExecutingContext,
                    ResultExecutionDelegate,
                };
            }
        }

        /// `Microsoft.AspNetCore.StaticFiles`: `app.use_static_files()` and
        /// its options.
        pub mod static_files {
            pub use rustnet_aspnetcore::{
                DefaultFilesOptions, FileExtensionContentTypeProvider, FileServerOptions, IContentTypeProvider,
                PrepareResponse, PrepareResponseAsync, StaticFileOptions, StaticFileResponseContext,
                StaticFilesApplicationBuilderExtensions, StaticFilesEndpointRouteBuilderExtensions,
            };
        }

        /// `Microsoft.AspNetCore.ResponseCompression`:
        /// `app.use_response_compression()`. Requires the feature
        /// `aspnetcore-response-compression`.
        #[cfg(feature = "aspnetcore-response-compression")]
        pub mod response_compression {
            pub use rustnet_aspnetcore_response_compression::{
                BrotliCompressionProvider, BrotliCompressionProviderOptions, CompressionLevel, CompressionOutput,
                CompressionProviderCollection, CompressionStream, GzipCompressionProvider,
                GzipCompressionProviderOptions, HttpsCompressionMode, ICompressionProvider,
                IResponseCompressionProvider, ResponseCompressionBuilderExtensions, ResponseCompressionDefaults,
                ResponseCompressionOptions, ResponseCompressionProvider, ResponseCompressionServicesExtensions,
                ZstandardCompressionOptions, ZstandardCompressionProvider, ZstandardCompressionProviderOptions,
            };
        }

        /// `Microsoft.AspNetCore.TestHost`: a server in memory, for tests.
        /// Needs the feature `aspnetcore-test-host`.
        #[cfg(feature = "aspnetcore-test-host")]
        pub mod test_host {
            pub use rustnet_aspnetcore_test_host::{
                ClientHandler, HostBuilderTestServerExtensions, RequestBuilder, TestServer, TestServerOptions,
                WebHostBuilderExtensions,
            };
        }

        /// `Microsoft.AspNetCore.Hosting`: `IWebHostEnvironment`, and what
        /// writing a server takes (`Microsoft.AspNetCore.Hosting.Server`).
        pub mod hosting {
            pub use rustnet_aspnetcore::{
                HostingApplication, IServer, IWebHostEnvironment, ProcessRequest, ResponseAborted, ResponseBody,
            };
        }

        /// `Microsoft.AspNetCore.Server.Kestrel`
        pub mod server {
            pub use rustnet_aspnetcore::{
                Http2Limits, HttpProtocols, HttpsConnectionAdapterOptions, KestrelServer, KestrelServerLimits,
                KestrelServerOptions, ListenOptions, ServerCertificateSelector,
            };
        }
    }

    /// `Microsoft.EntityFrameworkCore`: `DbContext`, `DbSet`,
    /// `#[derive(Entity)]`, LINQ queries, change tracking and
    /// `services.add_db_context::<T>(...)`. Database providers are features,
    /// `efcore-sqlite`, `efcore-postgresql` and `efcore-in-memory`; their
    /// `use_*` methods are re-exported here, as .NET puts
    /// `UseInMemoryDatabase` in this namespace. With a SQL database, there is
    /// also the module `migrations`, `Microsoft.EntityFrameworkCore.Migrations`.
    /// The feature `efcore-design` is for `rustnet ef`, which turns it on itself.
    #[cfg(feature = "efcore")]
    pub mod entity_framework_core {
        pub use rustnet_entity_framework_core::*;
        #[cfg(feature = "efcore-in-memory")]
        pub use rustnet_entity_framework_core_in_memory::*;
        #[cfg(feature = "efcore-postgresql")]
        pub use rustnet_entity_framework_core_postgresql::*;
        #[cfg(feature = "efcore-sqlite")]
        pub use rustnet_entity_framework_core_sqlite::*;
    }

    /// `Microsoft.Extensions`
    pub mod extensions {
        /// `Microsoft.Extensions.DependencyInjection`: the container, plus
        /// [`abstractions`](dependency_injection::abstractions) for library
        /// authors.
        #[cfg(feature = "dependency-injection")]
        pub mod dependency_injection {
            pub use rustnet_extensions_dependency_injection::*;
        }

        /// `Microsoft.Extensions.Primitives`: change tokens.
        #[cfg(feature = "primitives")]
        pub mod primitives {
            pub use rustnet_extensions_primitives::*;
        }

        /// `Microsoft.Extensions.Options`: `IOptions<T>`,
        /// `IOptionsSnapshot<T>`, `IOptionsMonitor<T>` and the
        /// `services.configure::<T>(...)` extensions.
        #[cfg(feature = "options")]
        pub mod options {
            pub use rustnet_extensions_options::*;
            /// `Microsoft.Extensions.Options.ConfigurationExtensions`
            /// (feature `options-configuration`).
            #[cfg(feature = "options-configuration")]
            pub use rustnet_extensions_options_configuration_extensions::{
                ConfigurationChangeTokenSource, NamedConfigureFromConfigurationOptions,
                OptionsBuilderConfigurationExtensions, OptionsConfigurationServiceCollectionExtensions,
            };
        }

        /// `Microsoft.Extensions.Configuration`: `ConfigurationBuilder`,
        /// `ConfigurationManager`, `IConfiguration`, the binder, and the
        /// enabled providers (`add_json_file`, `add_environment_variables`,
        /// `add_command_line`, `add_in_memory_collection`). Like .NET, every
        /// provider package adds to this one namespace.
        #[cfg(feature = "configuration")]
        pub mod configuration {
            pub use rustnet_extensions_configuration::*;
            pub use rustnet_extensions_configuration_binder::{BinderOptions, ConfigurationBinder};
            #[cfg(feature = "configuration-command-line")]
            pub use rustnet_extensions_configuration_command_line::*;
            #[cfg(feature = "configuration-environment-variables")]
            pub use rustnet_extensions_configuration_environment_variables::*;
            #[cfg(feature = "configuration-json")]
            pub use rustnet_extensions_configuration_file_extensions::*;
            #[cfg(feature = "configuration-json")]
            pub use rustnet_extensions_configuration_json::*;
        }

        /// `Microsoft.Extensions.Logging`: `ILogger`, `Logger<T>`,
        /// `LoggerFactory`, filter rules, the log macros and
        /// `services.add_logging(...)`. Providers are features:
        /// `logging-console`, `logging-debug`, `logging-log`; their
        /// `add_*` builder methods are re-exported here, as .NET puts
        /// `AddConsole` in this namespace.
        #[cfg(feature = "logging")]
        pub mod logging {
            pub use rustnet_extensions_logging::*;
            #[cfg(feature = "logging-configuration")]
            pub use rustnet_extensions_logging_configuration::LoggingBuilderConfigurationExtensions;
            #[cfg(feature = "logging-console")]
            pub use rustnet_extensions_logging_console::ConsoleLoggerExtensions;
            #[cfg(feature = "logging-debug")]
            pub use rustnet_extensions_logging_debug::DebugLoggerExtensions;
            #[cfg(feature = "logging-log")]
            pub use rustnet_extensions_logging_log::LogCrateLoggerExtensions;

            /// `Microsoft.Extensions.Logging.Configuration` (feature
            /// `logging-configuration`).
            #[cfg(feature = "logging-configuration")]
            pub mod configuration {
                pub use rustnet_extensions_logging_configuration::*;
            }

            /// `Microsoft.Extensions.Logging.Console`
            #[cfg(feature = "logging-console")]
            pub mod console {
                pub use rustnet_extensions_logging_console::*;
            }

            /// `Microsoft.Extensions.Logging.Debug`
            #[cfg(feature = "logging-debug")]
            pub mod debug {
                pub use rustnet_extensions_logging_debug::*;
            }

            /// The bridge to and from the `log` crate.
            #[cfg(feature = "logging-log")]
            pub mod log_bridge {
                pub use rustnet_extensions_logging_log::*;
            }
        }

        /// `Microsoft.Extensions.Http`: `IHttpClientFactory` and the
        /// `services.add_http_client_named(...)` extensions, with typed
        /// clients, handler lifetimes and request logging.
        #[cfg(feature = "http-client-factory")]
        pub mod http {
            pub use rustnet_extensions_http::*;
        }

        /// `Microsoft.Extensions.FileProviders`: `IFileProvider`,
        /// `PhysicalFileProvider`, `CompositeFileProvider`.
        #[cfg(feature = "file-providers")]
        pub mod file_providers {
            pub use rustnet_extensions_file_providers::*;
        }

        /// `Microsoft.Extensions.Diagnostics`
        #[cfg(feature = "health-checks")]
        pub mod diagnostics {
            /// `Microsoft.Extensions.Diagnostics.HealthChecks`:
            /// `services.add_health_checks()`, `IHealthCheck` and publishers.
            pub mod health_checks {
                pub use rustnet_extensions_diagnostics_health_checks::*;
            }
        }

        /// `Microsoft.Extensions.Hosting`: the generic host
        /// (`Host::create_application_builder`), plus
        /// [`abstractions`](hosting::abstractions) (`IHostedService`,
        /// `BackgroundService`, ...) for library authors.
        #[cfg(feature = "hosting")]
        pub mod hosting {
            pub use rustnet_extensions_hosting::{
                ApplicationLifetime, BackgroundServiceExceptionBehavior, ConsoleLifetime, ConsoleLifetimeOptions, Host,
                HostApplicationBuilder, HostApplicationBuilderSettings, HostBuilder, HostBuilderContext, HostDefaults,
                HostOptions, HostingEnvironment,
            };
            pub use rustnet_extensions_hosting_abstractions::*;

            /// `Microsoft.Extensions.Hosting.Abstractions`
            pub mod abstractions {
                pub use rustnet_extensions_hosting_abstractions::*;
            }
        }
    }
}

/// The equivalent of the implicit global usings of a .NET project
/// (`System`, `System.Collections.Generic`, `System.IO`, `System.Linq`,
/// `System.Text`, `System.Threading`, `System.Threading.Tasks`), for the
/// enabled features.
///
/// `System.IO` brings `File`, `Path` and `Directory`, which share names
/// with `std::fs::File` and `std::path::Path`; an explicit `use` of the std
/// type takes precedence over the prelude's glob import.
pub mod prelude {
    #[cfg(feature = "desktop")]
    pub use crate::desktop::{
        BrowserWindow, BrowserWindowOptions, DesktopApplication, DesktopOptions, IWindowManager, IpcInvokeEvent,
        WindowManagerExtensions, embedded_content,
    };
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::authentication::cookies::{CookieAuthenticationDefaults, CookieExtensions};
    #[cfg(feature = "aspnetcore-jwt-bearer")]
    pub use crate::microsoft::asp_net_core::authentication::jwt_bearer::JwtBearerExtensions;
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::authentication::{
        AuthenticationHttpContextExtensions, AuthenticationProperties, AuthenticationResultsExtensions,
        AuthenticationServiceCollectionExtensions,
    };
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::authorization::{
        AuthorizationService, AuthorizationServiceCollectionExtensions,
    };
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::builder::{
        AuthAppBuilderExtensions, AuthorizationAppBuilderExtensions, AuthorizationEndpointConventionBuilderExtensions,
        ControllerEndpointRouteBuilderExtensions, CookiePolicyAppBuilderExtensions,
        CorsEndpointConventionBuilderExtensions, CorsMiddlewareExtensions, DeveloperExceptionPageExtensions,
        EndpointConventionBuilderExtensions, EndpointFilterExtensions, EndpointRoutingApplicationBuilderExtensions,
        ExceptionHandlerExtensions, ExceptionHandlerOptions, HealthCheckApplicationBuilderExtensions,
        HealthCheckEndpointRouteBuilderExtensions, IApplicationBuilder, IEndpointRouteBuilder,
        StaticFilesApplicationBuilderExtensions, StaticFilesEndpointRouteBuilderExtensions, StatusCodePagesExtensions,
        WebApplication, WebApplicationBuilder,
    };
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::cookie_policy::CookiePolicyServiceCollectionExtensions;
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::cors::{CorsServiceCollectionExtensions, DisableCorsAttribute};
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::data_protection::{
        DataProtectionServiceCollectionExtensions, DataProtectorExtensions, IDataProtectionProvider, IDataProtector,
    };
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::diagnostics::{
        ExceptionHandlerFeature, ExceptionHandlerServiceCollectionExtensions, IExceptionHandler,
    };
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::hosting::IWebHostEnvironment;
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::http::{
        CookieOptions, HttpContext, IMiddleware, IResult, Json, ProblemDetails,
        ProblemDetailsServiceCollectionExtensions, RequestDelegate, Results, SameSiteMode, SendFileResponseExtensions,
        StatusCodes, TrackingConsentExtensions,
    };
    #[cfg(feature = "aspnetcore-mvc-testing")]
    pub use crate::microsoft::asp_net_core::mvc::testing::{WebApplicationFactory, WebApplicationFactoryClientOptions};
    #[cfg(feature = "aspnetcore")]
    pub use crate::microsoft::asp_net_core::mvc::{
        ActionResult, FromBody, FromHeader, FromQuery, FromRoute, FromServices, MvcServiceCollectionExtensions,
        api_controller,
    };
    #[cfg(feature = "aspnetcore-response-compression")]
    pub use crate::microsoft::asp_net_core::response_compression::{
        ResponseCompressionBuilderExtensions, ResponseCompressionServicesExtensions,
    };
    #[cfg(feature = "aspnetcore-test-host")]
    pub use crate::microsoft::asp_net_core::test_host::{
        HostBuilderTestServerExtensions, TestServer, WebHostBuilderExtensions,
    };
    #[cfg(feature = "efcore-in-memory")]
    pub use crate::microsoft::entity_framework_core::InMemoryDbContextOptionsExtensions;
    #[cfg(feature = "efcore")]
    pub use crate::microsoft::entity_framework_core::{
        Collection, ContextProperty, DbContext, DbContextOptions, DbContextOptionsBuilder, DbSet, Entity,
        EntityFrameworkServiceCollectionExtensions, EntityState, Expression, IDbContext, IDbContextFactory,
        ModelBuilder, NoTracking, Projection, PropertyValue, Queryable, Reference, Tracked, sql,
    };
    #[cfg(feature = "efcore-postgresql")]
    pub use crate::microsoft::entity_framework_core::{
        NpgsqlDbContextOptionsExtensions, NpgsqlMigrationBuilderExtensions, NpgsqlServiceCollectionExtensions,
    };
    #[cfg(any(feature = "efcore-sqlite", feature = "efcore-postgresql"))]
    pub use crate::microsoft::entity_framework_core::{
        RelationalDatabaseFacadeExtensions, RelationalQueryableExtensions,
    };
    #[cfg(feature = "efcore-sqlite")]
    pub use crate::microsoft::entity_framework_core::{
        SqliteDbContextOptionsExtensions, SqliteMigrationBuilderExtensions, SqliteServiceCollectionExtensions,
    };
    #[cfg(feature = "configuration-command-line")]
    pub use crate::microsoft::extensions::configuration::CommandLineConfigurationExtensions;
    #[cfg(feature = "configuration-environment-variables")]
    pub use crate::microsoft::extensions::configuration::EnvironmentVariablesExtensions;
    #[cfg(feature = "configuration")]
    pub use crate::microsoft::extensions::configuration::{
        ChainedBuilderExtensions, ConfigurationBinder, ConfigurationBuilder, ConfigurationExtensions,
        ConfigurationManager, ConfigurationRootExtensions, IConfiguration, IConfigurationBuilder, IConfigurationRoot,
        IConfigurationSection, MemoryConfigurationBuilderExtensions,
    };
    #[cfg(feature = "configuration-json")]
    pub use crate::microsoft::extensions::configuration::{FileConfigurationExtensions, JsonConfigurationExtensions};
    #[cfg(feature = "dependency-injection")]
    pub use crate::microsoft::extensions::dependency_injection::{
        FromServiceProvider, IServiceProvider, IServiceScope, IServiceScopeFactory, Injectable, ServiceCollection,
        ServiceCollectionContainerBuilderExtensions, ServiceDescriptor, ServiceLifetime, ServiceProvider,
        ServiceProviderExt, ServiceProviderOptions, ServiceScope,
    };
    #[cfg(feature = "health-checks")]
    pub use crate::microsoft::extensions::diagnostics::health_checks::{
        HealthCheckContext, HealthCheckResult, HealthCheckServiceCollectionExtensions, HealthStatus, IHealthCheck,
    };
    #[cfg(feature = "hosting")]
    pub use crate::microsoft::extensions::hosting::{
        BackgroundService, BackgroundServiceBase, Host, HostEnvironmentEnvExtensions,
        HostingAbstractionsHostExtensions, IHost, IHostApplicationLifetime, IHostEnvironment, IHostedService,
        ServiceCollectionHostedServiceExtensions,
    };
    #[cfg(feature = "http-client-factory")]
    pub use crate::microsoft::extensions::http::{
        HttpClientFactoryExtensions, HttpClientFactoryServiceCollectionExtensions, IHttpClientFactory,
    };
    #[cfg(feature = "logging-console")]
    pub use crate::microsoft::extensions::logging::ConsoleLoggerExtensions;
    #[cfg(feature = "logging-configuration")]
    pub use crate::microsoft::extensions::logging::LoggingBuilderConfigurationExtensions;
    #[cfg(feature = "logging")]
    pub use crate::microsoft::extensions::logging::{
        EventId, ILogger, ILoggerFactory, LogLevel, Logger, LoggerFactory, LoggingBuilderExtensions,
        LoggingServiceCollectionExtensions, begin_scope, log_critical, log_debug, log_error, log_information,
        log_trace, log_warning,
    };
    #[cfg(feature = "options")]
    pub use crate::microsoft::extensions::options::{
        IOptions, IOptionsMonitor, IOptionsSnapshot, OptionsServiceCollectionExtensions,
    };
    #[cfg(feature = "options-configuration")]
    pub use crate::microsoft::extensions::options::{
        OptionsBuilderConfigurationExtensions, OptionsConfigurationServiceCollectionExtensions,
    };
    #[cfg(feature = "collections")]
    pub use crate::system::collections::generic::*;
    #[cfg(feature = "io")]
    pub use crate::system::io::*;
    #[cfg(feature = "linq")]
    pub use crate::system::linq::*;
    #[cfg(feature = "aspnetcore")]
    pub use crate::system::security::claims::{Claim, ClaimTypes, ClaimsIdentity, ClaimsPrincipal};
    pub use crate::system::text::*;
    #[cfg(feature = "threading")]
    pub use crate::system::threading::tasks::*;
    #[cfg(feature = "threading")]
    pub use crate::system::threading::*;
    pub use crate::system::*;
}

/// Compiles and runs the examples in `README.md` as doctests.
#[cfg(all(doctest, feature = "linq"))]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;

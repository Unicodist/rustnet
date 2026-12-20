//! `System.Net.HttpStatusCode`.

use std::fmt;

/// `HttpStatusCode`: a response status code. Like the .NET enum it can hold
/// any value, named or not (`HttpStatusCode::from(299)`).
///
/// ```
/// use rustnet_net_http::HttpStatusCode;
///
/// let code = HttpStatusCode::NOT_FOUND;
/// assert_eq!(code.value(), 404);
/// assert_eq!(code.to_string(), "NotFound");
/// assert_eq!(HttpStatusCode::from(299).to_string(), "299");
/// assert!(HttpStatusCode::from(204).is_success());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HttpStatusCode(u16);

impl HttpStatusCode {
    /// `Continue` (100)
    pub const CONTINUE: HttpStatusCode = HttpStatusCode(100);
    /// `SwitchingProtocols` (101)
    pub const SWITCHING_PROTOCOLS: HttpStatusCode = HttpStatusCode(101);
    /// `Processing` (102)
    pub const PROCESSING: HttpStatusCode = HttpStatusCode(102);
    /// `EarlyHints` (103)
    pub const EARLY_HINTS: HttpStatusCode = HttpStatusCode(103);
    /// `OK` (200)
    pub const OK: HttpStatusCode = HttpStatusCode(200);
    /// `Created` (201)
    pub const CREATED: HttpStatusCode = HttpStatusCode(201);
    /// `Accepted` (202)
    pub const ACCEPTED: HttpStatusCode = HttpStatusCode(202);
    /// `NonAuthoritativeInformation` (203)
    pub const NON_AUTHORITATIVE_INFORMATION: HttpStatusCode = HttpStatusCode(203);
    /// `NoContent` (204)
    pub const NO_CONTENT: HttpStatusCode = HttpStatusCode(204);
    /// `ResetContent` (205)
    pub const RESET_CONTENT: HttpStatusCode = HttpStatusCode(205);
    /// `PartialContent` (206)
    pub const PARTIAL_CONTENT: HttpStatusCode = HttpStatusCode(206);
    /// `MultiStatus` (207)
    pub const MULTI_STATUS: HttpStatusCode = HttpStatusCode(207);
    /// `AlreadyReported` (208)
    pub const ALREADY_REPORTED: HttpStatusCode = HttpStatusCode(208);
    /// `IMUsed` (226)
    pub const IM_USED: HttpStatusCode = HttpStatusCode(226);
    /// `MultipleChoices` (300)
    pub const MULTIPLE_CHOICES: HttpStatusCode = HttpStatusCode(300);
    /// `MovedPermanently` (301)
    pub const MOVED_PERMANENTLY: HttpStatusCode = HttpStatusCode(301);
    /// `Found` (302)
    pub const FOUND: HttpStatusCode = HttpStatusCode(302);
    /// `SeeOther` (303)
    pub const SEE_OTHER: HttpStatusCode = HttpStatusCode(303);
    /// `NotModified` (304)
    pub const NOT_MODIFIED: HttpStatusCode = HttpStatusCode(304);
    /// `UseProxy` (305)
    pub const USE_PROXY: HttpStatusCode = HttpStatusCode(305);
    /// `Unused` (306)
    pub const UNUSED: HttpStatusCode = HttpStatusCode(306);
    /// `TemporaryRedirect` (307)
    pub const TEMPORARY_REDIRECT: HttpStatusCode = HttpStatusCode(307);
    /// `PermanentRedirect` (308)
    pub const PERMANENT_REDIRECT: HttpStatusCode = HttpStatusCode(308);
    /// `BadRequest` (400)
    pub const BAD_REQUEST: HttpStatusCode = HttpStatusCode(400);
    /// `Unauthorized` (401)
    pub const UNAUTHORIZED: HttpStatusCode = HttpStatusCode(401);
    /// `PaymentRequired` (402)
    pub const PAYMENT_REQUIRED: HttpStatusCode = HttpStatusCode(402);
    /// `Forbidden` (403)
    pub const FORBIDDEN: HttpStatusCode = HttpStatusCode(403);
    /// `NotFound` (404)
    pub const NOT_FOUND: HttpStatusCode = HttpStatusCode(404);
    /// `MethodNotAllowed` (405)
    pub const METHOD_NOT_ALLOWED: HttpStatusCode = HttpStatusCode(405);
    /// `NotAcceptable` (406)
    pub const NOT_ACCEPTABLE: HttpStatusCode = HttpStatusCode(406);
    /// `ProxyAuthenticationRequired` (407)
    pub const PROXY_AUTHENTICATION_REQUIRED: HttpStatusCode = HttpStatusCode(407);
    /// `RequestTimeout` (408)
    pub const REQUEST_TIMEOUT: HttpStatusCode = HttpStatusCode(408);
    /// `Conflict` (409)
    pub const CONFLICT: HttpStatusCode = HttpStatusCode(409);
    /// `Gone` (410)
    pub const GONE: HttpStatusCode = HttpStatusCode(410);
    /// `LengthRequired` (411)
    pub const LENGTH_REQUIRED: HttpStatusCode = HttpStatusCode(411);
    /// `PreconditionFailed` (412)
    pub const PRECONDITION_FAILED: HttpStatusCode = HttpStatusCode(412);
    /// `RequestEntityTooLarge` (413)
    pub const REQUEST_ENTITY_TOO_LARGE: HttpStatusCode = HttpStatusCode(413);
    /// `RequestUriTooLong` (414)
    pub const REQUEST_URI_TOO_LONG: HttpStatusCode = HttpStatusCode(414);
    /// `UnsupportedMediaType` (415)
    pub const UNSUPPORTED_MEDIA_TYPE: HttpStatusCode = HttpStatusCode(415);
    /// `RequestedRangeNotSatisfiable` (416)
    pub const REQUESTED_RANGE_NOT_SATISFIABLE: HttpStatusCode = HttpStatusCode(416);
    /// `ExpectationFailed` (417)
    pub const EXPECTATION_FAILED: HttpStatusCode = HttpStatusCode(417);
    /// `MisdirectedRequest` (421)
    pub const MISDIRECTED_REQUEST: HttpStatusCode = HttpStatusCode(421);
    /// `UnprocessableContent` (422)
    pub const UNPROCESSABLE_CONTENT: HttpStatusCode = HttpStatusCode(422);
    /// `Locked` (423)
    pub const LOCKED: HttpStatusCode = HttpStatusCode(423);
    /// `FailedDependency` (424)
    pub const FAILED_DEPENDENCY: HttpStatusCode = HttpStatusCode(424);
    /// `UpgradeRequired` (426)
    pub const UPGRADE_REQUIRED: HttpStatusCode = HttpStatusCode(426);
    /// `PreconditionRequired` (428)
    pub const PRECONDITION_REQUIRED: HttpStatusCode = HttpStatusCode(428);
    /// `TooManyRequests` (429)
    pub const TOO_MANY_REQUESTS: HttpStatusCode = HttpStatusCode(429);
    /// `RequestHeaderFieldsTooLarge` (431)
    pub const REQUEST_HEADER_FIELDS_TOO_LARGE: HttpStatusCode = HttpStatusCode(431);
    /// `UnavailableForLegalReasons` (451)
    pub const UNAVAILABLE_FOR_LEGAL_REASONS: HttpStatusCode = HttpStatusCode(451);
    /// `InternalServerError` (500)
    pub const INTERNAL_SERVER_ERROR: HttpStatusCode = HttpStatusCode(500);
    /// `NotImplemented` (501)
    pub const NOT_IMPLEMENTED: HttpStatusCode = HttpStatusCode(501);
    /// `BadGateway` (502)
    pub const BAD_GATEWAY: HttpStatusCode = HttpStatusCode(502);
    /// `ServiceUnavailable` (503)
    pub const SERVICE_UNAVAILABLE: HttpStatusCode = HttpStatusCode(503);
    /// `GatewayTimeout` (504)
    pub const GATEWAY_TIMEOUT: HttpStatusCode = HttpStatusCode(504);
    /// `HttpVersionNotSupported` (505)
    pub const HTTP_VERSION_NOT_SUPPORTED: HttpStatusCode = HttpStatusCode(505);
    /// `VariantAlsoNegotiates` (506)
    pub const VARIANT_ALSO_NEGOTIATES: HttpStatusCode = HttpStatusCode(506);
    /// `InsufficientStorage` (507)
    pub const INSUFFICIENT_STORAGE: HttpStatusCode = HttpStatusCode(507);
    /// `LoopDetected` (508)
    pub const LOOP_DETECTED: HttpStatusCode = HttpStatusCode(508);
    /// `NotExtended` (510)
    pub const NOT_EXTENDED: HttpStatusCode = HttpStatusCode(510);
    /// `NetworkAuthenticationRequired` (511)
    pub const NETWORK_AUTHENTICATION_REQUIRED: HttpStatusCode = HttpStatusCode(511);
    /// `Ambiguous` (300), an alias of [`MULTIPLE_CHOICES`](Self::MULTIPLE_CHOICES).
    pub const AMBIGUOUS: HttpStatusCode = HttpStatusCode(300);
    /// `Moved` (301), an alias of [`MOVED_PERMANENTLY`](Self::MOVED_PERMANENTLY).
    pub const MOVED: HttpStatusCode = HttpStatusCode(301);
    /// `Redirect` (302), an alias of [`FOUND`](Self::FOUND).
    pub const REDIRECT: HttpStatusCode = HttpStatusCode(302);
    /// `RedirectMethod` (303), an alias of [`SEE_OTHER`](Self::SEE_OTHER).
    pub const REDIRECT_METHOD: HttpStatusCode = HttpStatusCode(303);
    /// `RedirectKeepVerb` (307), an alias of [`TEMPORARY_REDIRECT`](Self::TEMPORARY_REDIRECT).
    pub const REDIRECT_KEEP_VERB: HttpStatusCode = HttpStatusCode(307);
    /// `UnprocessableEntity` (422), the older name of [`UNPROCESSABLE_CONTENT`](Self::UNPROCESSABLE_CONTENT).
    pub const UNPROCESSABLE_ENTITY: HttpStatusCode = HttpStatusCode(422);

    /// The numeric value, `(int)statusCode`.
    pub const fn value(self) -> u16 {
        self.0
    }

    /// Whether the code is in `200..=299` (`IsSuccessStatusCode`).
    pub const fn is_success(self) -> bool {
        self.0 >= 200 && self.0 <= 299
    }

    /// The .NET enum member name, if the code has one.
    pub fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            100 => "Continue",
            101 => "SwitchingProtocols",
            102 => "Processing",
            103 => "EarlyHints",
            200 => "OK",
            201 => "Created",
            202 => "Accepted",
            203 => "NonAuthoritativeInformation",
            204 => "NoContent",
            205 => "ResetContent",
            206 => "PartialContent",
            207 => "MultiStatus",
            208 => "AlreadyReported",
            226 => "IMUsed",
            300 => "MultipleChoices",
            301 => "MovedPermanently",
            302 => "Found",
            303 => "SeeOther",
            304 => "NotModified",
            305 => "UseProxy",
            306 => "Unused",
            307 => "TemporaryRedirect",
            308 => "PermanentRedirect",
            400 => "BadRequest",
            401 => "Unauthorized",
            402 => "PaymentRequired",
            403 => "Forbidden",
            404 => "NotFound",
            405 => "MethodNotAllowed",
            406 => "NotAcceptable",
            407 => "ProxyAuthenticationRequired",
            408 => "RequestTimeout",
            409 => "Conflict",
            410 => "Gone",
            411 => "LengthRequired",
            412 => "PreconditionFailed",
            413 => "RequestEntityTooLarge",
            414 => "RequestUriTooLong",
            415 => "UnsupportedMediaType",
            416 => "RequestedRangeNotSatisfiable",
            417 => "ExpectationFailed",
            421 => "MisdirectedRequest",
            422 => "UnprocessableContent",
            423 => "Locked",
            424 => "FailedDependency",
            426 => "UpgradeRequired",
            428 => "PreconditionRequired",
            429 => "TooManyRequests",
            431 => "RequestHeaderFieldsTooLarge",
            451 => "UnavailableForLegalReasons",
            500 => "InternalServerError",
            501 => "NotImplemented",
            502 => "BadGateway",
            503 => "ServiceUnavailable",
            504 => "GatewayTimeout",
            505 => "HttpVersionNotSupported",
            506 => "VariantAlsoNegotiates",
            507 => "InsufficientStorage",
            508 => "LoopDetected",
            510 => "NotExtended",
            511 => "NetworkAuthenticationRequired",
            _ => return None,
        })
    }

    /// The standard reason phrase (`Not Found`), what .NET's
    /// `HttpResponseMessage.ReasonPhrase` defaults to.
    pub fn reason_phrase(self) -> Option<&'static str> {
        Some(match self.0 {
            100 => "Continue",
            101 => "Switching Protocols",
            102 => "Processing",
            103 => "Early Hints",
            200 => "OK",
            201 => "Created",
            202 => "Accepted",
            203 => "Non-Authoritative Information",
            204 => "No Content",
            205 => "Reset Content",
            206 => "Partial Content",
            207 => "Multi-Status",
            208 => "Already Reported",
            226 => "IM Used",
            300 => "Multiple Choices",
            301 => "Moved Permanently",
            302 => "Found",
            303 => "See Other",
            304 => "Not Modified",
            305 => "Use Proxy",
            306 => "Unused",
            307 => "Temporary Redirect",
            308 => "Permanent Redirect",
            400 => "Bad Request",
            401 => "Unauthorized",
            402 => "Payment Required",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            406 => "Not Acceptable",
            407 => "Proxy Authentication Required",
            408 => "Request Timeout",
            409 => "Conflict",
            410 => "Gone",
            411 => "Length Required",
            412 => "Precondition Failed",
            413 => "Request Entity Too Large",
            414 => "Request-Uri Too Long",
            415 => "Unsupported Media Type",
            416 => "Requested Range Not Satisfiable",
            417 => "Expectation Failed",
            421 => "Misdirected Request",
            422 => "Unprocessable Entity",
            423 => "Locked",
            424 => "Failed Dependency",
            426 => "Upgrade Required",
            428 => "Precondition Required",
            429 => "Too Many Requests",
            431 => "Request Header Fields Too Large",
            451 => "Unavailable For Legal Reasons",
            500 => "Internal Server Error",
            501 => "Not Implemented",
            502 => "Bad Gateway",
            503 => "Service Unavailable",
            504 => "Gateway Timeout",
            505 => "HTTP Version Not Supported",
            506 => "Variant Also Negotiates",
            507 => "Insufficient Storage",
            508 => "Loop Detected",
            510 => "Not Extended",
            511 => "Network Authentication Required",
            _ => return None,
        })
    }
}

impl From<u16> for HttpStatusCode {
    fn from(code: u16) -> Self {
        HttpStatusCode(code)
    }
}

impl From<HttpStatusCode> for u16 {
    fn from(code: HttpStatusCode) -> Self {
        code.0
    }
}

impl From<http::StatusCode> for HttpStatusCode {
    fn from(code: http::StatusCode) -> Self {
        HttpStatusCode(code.as_u16())
    }
}

impl fmt::Display for HttpStatusCode {
    /// The enum member name like .NET's `ToString()`, else the number.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "{}", self.0),
        }
    }
}

impl fmt::Debug for HttpStatusCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name} ({})", self.0),
            None => write!(f, "{}", self.0),
        }
    }
}

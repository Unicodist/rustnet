//! `StatusCodes` and the reason phrases.

macro_rules! status_codes {
    ($($code:literal $name:ident $dotnet:literal,)*) => {
        /// `StatusCodes`: the HTTP status codes as numbers, for
        /// [`HttpResponse::set_status_code`](crate::HttpResponse::set_status_code).
        #[derive(Debug, Clone, Copy)]
        pub struct StatusCodes;

        impl StatusCodes {
            $(#[doc = concat!("`StatusCodes.", $dotnet, "`")] pub const $name: u16 = $code;)*
        }
    };
}

status_codes! {
    100 STATUS_100_CONTINUE "Status100Continue",
    101 STATUS_101_SWITCHING_PROTOCOLS "Status101SwitchingProtocols",
    102 STATUS_102_PROCESSING "Status102Processing",
    200 STATUS_200_OK "Status200OK",
    201 STATUS_201_CREATED "Status201Created",
    202 STATUS_202_ACCEPTED "Status202Accepted",
    203 STATUS_203_NON_AUTHORITATIVE "Status203NonAuthoritative",
    204 STATUS_204_NO_CONTENT "Status204NoContent",
    205 STATUS_205_RESET_CONTENT "Status205ResetContent",
    206 STATUS_206_PARTIAL_CONTENT "Status206PartialContent",
    207 STATUS_207_MULTI_STATUS "Status207MultiStatus",
    208 STATUS_208_ALREADY_REPORTED "Status208AlreadyReported",
    226 STATUS_226_IM_USED "Status226IMUsed",
    300 STATUS_300_MULTIPLE_CHOICES "Status300MultipleChoices",
    301 STATUS_301_MOVED_PERMANENTLY "Status301MovedPermanently",
    302 STATUS_302_FOUND "Status302Found",
    303 STATUS_303_SEE_OTHER "Status303SeeOther",
    304 STATUS_304_NOT_MODIFIED "Status304NotModified",
    305 STATUS_305_USE_PROXY "Status305UseProxy",
    306 STATUS_306_SWITCH_PROXY "Status306SwitchProxy",
    307 STATUS_307_TEMPORARY_REDIRECT "Status307TemporaryRedirect",
    308 STATUS_308_PERMANENT_REDIRECT "Status308PermanentRedirect",
    400 STATUS_400_BAD_REQUEST "Status400BadRequest",
    401 STATUS_401_UNAUTHORIZED "Status401Unauthorized",
    402 STATUS_402_PAYMENT_REQUIRED "Status402PaymentRequired",
    403 STATUS_403_FORBIDDEN "Status403Forbidden",
    404 STATUS_404_NOT_FOUND "Status404NotFound",
    405 STATUS_405_METHOD_NOT_ALLOWED "Status405MethodNotAllowed",
    406 STATUS_406_NOT_ACCEPTABLE "Status406NotAcceptable",
    407 STATUS_407_PROXY_AUTHENTICATION_REQUIRED "Status407ProxyAuthenticationRequired",
    408 STATUS_408_REQUEST_TIMEOUT "Status408RequestTimeout",
    409 STATUS_409_CONFLICT "Status409Conflict",
    410 STATUS_410_GONE "Status410Gone",
    411 STATUS_411_LENGTH_REQUIRED "Status411LengthRequired",
    412 STATUS_412_PRECONDITION_FAILED "Status412PreconditionFailed",
    413 STATUS_413_PAYLOAD_TOO_LARGE "Status413PayloadTooLarge",
    414 STATUS_414_URI_TOO_LONG "Status414UriTooLong",
    415 STATUS_415_UNSUPPORTED_MEDIA_TYPE "Status415UnsupportedMediaType",
    416 STATUS_416_RANGE_NOT_SATISFIABLE "Status416RangeNotSatisfiable",
    417 STATUS_417_EXPECTATION_FAILED "Status417ExpectationFailed",
    418 STATUS_418_IM_A_TEAPOT "Status418ImATeapot",
    421 STATUS_421_MISDIRECTED_REQUEST "Status421MisdirectedRequest",
    422 STATUS_422_UNPROCESSABLE_ENTITY "Status422UnprocessableEntity",
    423 STATUS_423_LOCKED "Status423Locked",
    424 STATUS_424_FAILED_DEPENDENCY "Status424FailedDependency",
    426 STATUS_426_UPGRADE_REQUIRED "Status426UpgradeRequired",
    428 STATUS_428_PRECONDITION_REQUIRED "Status428PreconditionRequired",
    429 STATUS_429_TOO_MANY_REQUESTS "Status429TooManyRequests",
    431 STATUS_431_REQUEST_HEADER_FIELDS_TOO_LARGE "Status431RequestHeaderFieldsTooLarge",
    451 STATUS_451_UNAVAILABLE_FOR_LEGAL_REASONS "Status451UnavailableForLegalReasons",
    499 STATUS_499_CLIENT_CLOSED_REQUEST "Status499ClientClosedRequest",
    500 STATUS_500_INTERNAL_SERVER_ERROR "Status500InternalServerError",
    501 STATUS_501_NOT_IMPLEMENTED "Status501NotImplemented",
    502 STATUS_502_BAD_GATEWAY "Status502BadGateway",
    503 STATUS_503_SERVICE_UNAVAILABLE "Status503ServiceUnavailable",
    504 STATUS_504_GATEWAY_TIMEOUT "Status504GatewayTimeout",
    505 STATUS_505_HTTP_VERSION_NOTSUPPORTED "Status505HttpVersionNotsupported",
    506 STATUS_506_VARIANT_ALSO_NEGOTIATES "Status506VariantAlsoNegotiates",
    507 STATUS_507_INSUFFICIENT_STORAGE "Status507InsufficientStorage",
    508 STATUS_508_LOOP_DETECTED "Status508LoopDetected",
    510 STATUS_510_NOT_EXTENDED "Status510NotExtended",
    511 STATUS_511_NETWORK_AUTHENTICATION_REQUIRED "Status511NetworkAuthenticationRequired",
}

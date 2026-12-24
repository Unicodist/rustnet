//! `ClaimTypes` and `ClaimValueTypes`

/// `ClaimTypes`: the well-known claim types.
#[derive(Debug, Clone, Copy)]
pub struct ClaimTypes;

macro_rules! constants {
    ($ty:ident $base:literal: $($name:ident $dotnet:literal $value:literal;)*) => {
        impl $ty {
            $(
                #[doc = concat!("`", $dotnet, "`")]
                pub const $name: &'static str = concat!($base, $value);
            )*
        }
    };
}

constants! { ClaimTypes "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/":
    COUNTRY "Country" "country";
    DATE_OF_BIRTH "DateOfBirth" "dateofbirth";
    EMAIL "Email" "emailaddress";
    GENDER "Gender" "gender";
    GIVEN_NAME "GivenName" "givenname";
    HOME_PHONE "HomePhone" "homephone";
    LOCALITY "Locality" "locality";
    MOBILE_PHONE "MobilePhone" "mobilephone";
    NAME "Name" "name";
    NAME_IDENTIFIER "NameIdentifier" "nameidentifier";
    OTHER_PHONE "OtherPhone" "otherphone";
    POSTAL_CODE "PostalCode" "postalcode";
    SID "Sid" "sid";
    STATE_OR_PROVINCE "StateOrProvince" "stateorprovince";
    STREET_ADDRESS "StreetAddress" "streetaddress";
    SURNAME "Surname" "surname";
    UPN "Upn" "upn";
    URI "Uri" "uri";
    WEBPAGE "Webpage" "webpage";
}

constants! { ClaimTypes "http://schemas.microsoft.com/ws/2008/06/identity/claims/":
    AUTHENTICATION_INSTANT "AuthenticationInstant" "authenticationinstant";
    AUTHENTICATION_METHOD "AuthenticationMethod" "authenticationmethod";
    EXPIRATION "Expiration" "expiration";
    GROUP_SID "GroupSid" "groupsid";
    IS_PERSISTENT "IsPersistent" "ispersistent";
    PRIMARY_SID "PrimarySid" "primarysid";
    ROLE "Role" "role";
    SERIAL_NUMBER "SerialNumber" "serialnumber";
    USER_DATA "UserData" "userdata";
    VERSION "Version" "version";
}

constants! { ClaimTypes "http://schemas.microsoft.com/ws/2009/09/identity/claims/":
    ACTOR "Actor" "actor";
}

/// `ClaimValueTypes`: the well-known types of claim values.
#[derive(Debug, Clone, Copy)]
pub struct ClaimValueTypes;

constants! { ClaimValueTypes "http://www.w3.org/2001/XMLSchema#":
    BOOLEAN "Boolean" "boolean";
    DATE "Date" "date";
    DATE_TIME "DateTime" "dateTime";
    DOUBLE "Double" "double";
    INTEGER "Integer" "integer";
    INTEGER32 "Integer32" "integer32";
    INTEGER64 "Integer64" "integer64";
    STRING "String" "string";
    TIME "Time" "time";
}

# Third-party notices

rustnet ports algorithms from the .NET runtime so that its results match .NET
exactly. The ported code is used under the MIT license below.

## .NET Runtime (https://github.com/dotnet/runtime)

Ported in `crates/system`: number formatting and parsing
(`Number.Formatting.cs`, `Number.Parsing.cs`, `NumberBuffer`), `NumberStyles`,
`NumberFormatInfo` validation, `Decimal` (`Decimal.DecCalc.cs`), `Math`/`MathF`, `Convert`, `ParseNumbers`,
`Environment` (`Environment*.cs`, `PasteArguments*.cs`), `OperatingSystem` and
composite formatting (`ValueStringBuilder.AppendFormat.cs`, `CompositeFormat.cs`) and
`TimeSpan` text (`TimeSpanFormat.cs`, `TimeSpanParse.cs`, `TimeSpanStyles.cs`).

Ported in `crates/uri`: `System.Private.Uri` (`Uri`, `UriExt`, `UriHelper`,
`UriSyntax`, `UriBuilder`, `IPv4AddressHelper`, `IPv6AddressHelper`,
`DomainNameHelper`, `UncNameHelper`, `IriHelper`, `PercentEncodingHelper`).

Ported in `crates/numerics`: the text and bit semantics of
`System.Runtime.Numerics` (`BigInteger.cs`, `Number.BigInteger.cs`).

Ported in `crates/regular-expressions`: the parser, character classes,
tree optimizations and interpreter of `System.Text.RegularExpressions`
(`RegexParser.cs`, `RegexCharClass.cs`, `RegexNode.cs`, `RegexWriter.cs`,
`RegexInterpreter.cs`, `RegexReplacement.cs`, `Match.cs`, `Regex*.cs`), its case
table, and cases from its tests.

Ported in `crates/net-http`: `System.Net` cookies (`Cookie.cs`,
`CookieCollection.cs`, `CookieContainer.cs`, `CookieParser.cs`,
`CookieComparer.cs`).

Modeled on in `crates/extensions/http`: `Microsoft.Extensions.Http`, for the
behavior, log messages and event ids of its default factory and handlers.

## ASP.NET Core (https://github.com/dotnet/aspnetcore)

Modeled on in `crates/aspnetcore`: `HttpContext`, the middleware pipeline,
route template parsing and precedence, minimal-API parameter binding,
`WebApplication`, error handling (`Microsoft.AspNetCore.Diagnostics`,
`ProblemDetails`), Kestrel, authentication, JWT bearer tokens,
authorization, cookies, cookie authentication, the cookie policy, Data
Protection, the static file middleware (with its
table of content types), response compression, `TestServer`, `WebApplicationFactory` and health checks (also in
`crates/extensions/diagnostics-health-checks`), for their behavior,
defaults, log messages and event ids. The same license applies.

## Microsoft.IdentityModel (https://github.com/AzureAD/azure-activedirectory-identitymodel-extensions-for-dotnet)

Modeled on in `crates/identity-model`: the behavior, defaults, claim type map
and error messages of `Microsoft.IdentityModel.Tokens` and
`Microsoft.IdentityModel.JsonWebTokens`. Copyright (c) Microsoft Corporation,
under the MIT license; the same terms apply.

```
The MIT License (MIT)

Copyright (c) .NET Foundation and Contributors

All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Npgsql (https://github.com/npgsql/npgsql, https://github.com/npgsql/efcore.pg)

Modeled on in `crates/entity-framework-core/postgresql`: Npgsql and
`Npgsql.EntityFrameworkCore.PostgreSQL`, for their connection string, type
mapping, query translations, messages and error codes.

```
Copyright (c) 2002-2026, Npgsql

Permission to use, copy, modify, and distribute this software and its
documentation for any purpose, without fee, and without a written agreement
is hereby granted, provided that the above copyright notice and this
paragraph and the following two paragraphs appear in all copies.

IN NO EVENT SHALL NPGSQL BE LIABLE TO ANY PARTY FOR DIRECT, INDIRECT,
SPECIAL, INCIDENTAL, OR CONSEQUENTIAL DAMAGES, INCLUDING LOST PROFITS,
ARISING OUT OF THE USE OF THIS SOFTWARE AND ITS DOCUMENTATION, EVEN IF
Npgsql HAS BEEN ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

NPGSQL SPECIFICALLY DISCLAIMS ANY WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR
PURPOSE. THE SOFTWARE PROVIDED HEREUNDER IS ON AN "AS IS" BASIS, AND Npgsql
HAS NO OBLIGATIONS TO PROVIDE MAINTENANCE, SUPPORT, UPDATES, ENHANCEMENTS,
OR MODIFICATIONS.
```

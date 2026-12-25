// Writes tokens.txt: what .NET 10's Utf8JsonReader, Utf8JsonWriter and
// JsonDocument do. Run it as the Program.cs of a console project with
// `dotnet run > tokens.txt`.
//
// Each line has a kind, options, the input (as a JSON string) and the result
// (as a JSON string). Frequent messages are shortened.
#nullable enable
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;

var quote = new JsonSerializerOptions { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
var seen = new HashSet<string>();

void Line(string kind, string options, string input, string result)
{
    string Quote(string text) => JsonSerializer.Serialize(text, quote);
    result = result.Replace("The requested operation requires an element of type", "wants").Replace("but the target element has type", "is")
        .Replace("Cannot get the value of a token type", "is").Replace("Either the JSON value is not in a supported format, or is out of bounds for", "bounds");
    if (seen.Add($"{kind}\t{options}\t{input}")) Console.WriteLine($"{kind}\t{options}\t{Quote(input)}\t{Quote(result)}");
}

string Try(Func<object?> get)
{
    try { return get() switch { null => "null", object value => FormattableString.Invariant($"{value}") }; }
    catch (Exception e) { return $"!{e.GetType().Name.Replace("JsonReaderException", "JsonException")}: {e.Message}"; }
}

// ---- Tokens

JsonReaderOptions ReaderOptions(string name) => new()
{
    CommentHandling = name.Contains('s') ? JsonCommentHandling.Skip : name.Contains('a') ? JsonCommentHandling.Allow : JsonCommentHandling.Disallow,
    AllowTrailingCommas = name.Contains(','),
    AllowMultipleValues = name.Contains('m'),
    MaxDepth = name.Contains('2') ? 2 : 0,
};

void Tokens(string options, string json)
{
    var result = new StringBuilder();
    var reader = new Utf8JsonReader(Encoding.UTF8.GetBytes(json), ReaderOptions(options));
    try
    {
        while (reader.Read())
        {
            result.Append($"{reader.TokenType} {reader.TokenStartIndex}-{reader.BytesConsumed} {reader.CurrentDepth} {(reader.ValueIsEscaped ? "\\" : "")}{Encoding.UTF8.GetString(reader.ValueSpan)}\n");
        }
        result.Append($"end {reader.BytesConsumed} {reader.TokenType}");
    }
    catch (JsonException e) { result.Append($"!{e.Message}"); }
    Line("tokens", options, json, result.ToString());
}

string[] names = ["", ",", "s", "s,", "a", "a,", "m", "ms,", "2"];
string[] texts = ["", " ", "1", " 1 ", "1 2", "[1][2]", "1,2", "[]", "{}", "[[]]", "[[[]]]", "{\"a\":{\"b\":{}}}", "{\"a\":[1,2.5e3,\"x\\n\",true,false,null]}", "[1,]", "{\"a\":1,}", "[,]", "{,}", "[1,,2]",
    "/*c*/", "//c", "//c\n", "/*c*/1", "1/*c*/", "1//c", "[/*c*/]", "[1/*c*/,2]", "[1,/*c*/2]", "[1,/*c*/]", "{/*c*/\"a\":1}", "{\"a\":/*c*/1}", "{\"a\"/*c*/:1}", "{\"a\":1/*c*/}", "{\"a\":1,/*c*/}", "[/", "[/*", "[/*c", "[//c", "[/x]", "[1/", "/",
    "[//a\r\n1]", "[//a\r1]", "[/*é*/1]", "[/***/1]", "[/**/1]", "[/*/1]", "[//\u20281]", "/*a*/ /*b*/ 1 //c", "[1 2]", "{\"a\" 1}", "{\"a\":1 \"b\":2}", "{1:2}", "[}", "{]", "]", "}", "[", "{", "[1", "[1,", "[1, ", "{\"a\"", "{\"a\":", "{\"a\" ", "\"abc", "\"\\u12", "\"\\x\"",
    "tru", "truex", "nulll", "[tru]", "-", "01", "1.", "1e", "1.5x", "[1a]", "\u00e9", "\"\u0001\"", "\"\\ud800\"", "\"é\\u00e9😀\"", "[1\n,\n 2,\n\n x]", "[\"a\nb\"]", "1 /", "1 ]", "[1]]", "{\"a\":}", "{\"a\",}", "{\"\":\"\"}", "[true false]", "\t\r\n [ \t ] \r\n"];
foreach (var name in names) foreach (var text in texts) Tokens(name, text);

var random = new Random(20261225);
string[] pieces = ["[", "]", "{", "}", ",", ":", "\"a\"", "\"\\n\"", "1", "-2.5", "0", "true", "null", " ", "\n", "/*c*/", "//d\n", "\"b\":", "\"c\":", "[1,2]", "{\"x\":1}", "x"];
foreach (var name in names)
{
    for (int i = 0; i < 120; i++) Tokens(name, string.Concat(Enumerable.Range(0, random.Next(2, 9)).Select(_ => pieces[random.Next(pieces.Length)])));
}

// ---- Values

string[] values = ["0", "-0", "1", "-1", "127", "128", "255", "256", "-129", "32768", "65536", "2147483648", "4294967296", "9223372036854775808", "18446744073709551616", "1.0", "1.5", "1e2", "1e40", "1e400", "-1e400", "1e-400",
    "79228162514264337593543950336", "1.10", "0.30000000000000004", "16777217", "true", "false", "null", "[1]", "{\"a\":1}", "\"\"", "\"a\"", "\"a\\u0062\"", "\"\\ud800\"", "\"1\"", "\"true\"", "\"AQI=\"", "\"AQI\"", "\"AQ\\u0049=\"", "\" AQI= \"",
    "\"0f8fad5b-d9cb-469f-a165-70867728950e\"", "\"0F8FAD5B-D9CB-469F-A165-70867728950E\"", "\"{0f8fad5b-d9cb-469f-a165-70867728950e}\"", "\"0f8fad5bd9cb469fa16570867728950e\"", "\"0f8fad5b\\u002dd9cb-469f-a165-70867728950e\"",
    "\"2026-12-24\"", "\"2026-12-24T10:32:09.042+05:45\"", "\"2026-12-24T10:32:09Z\"", "\"2026-12-24T10:32:09\"", "\"2026\\u002d12-24\"", "\"2026-13-24\"", "\"2026-12-24 10:32\"", "\"12/24/2026\""];
string Date(DateTime value) => (value.Kind == DateTimeKind.Local ? value.ToUniversalTime() : value).ToString("O");
string Offset(DateTimeOffset value) => value.ToUniversalTime().ToString("O");
string Ticks(DateTimeOffset value, string json) => json.Contains('Z') || json.Contains('+') ? Offset(value) : "local";
foreach (var json in values)
{
    string FromReader(Func<object?> _, ReaderGet get)
    {
        return Try(() => { var reader = new Utf8JsonReader(Encoding.UTF8.GetBytes(json)); reader.Read(); return get(ref reader); });
    }
    string Read(ReaderGet get) => FromReader(() => null, get);
    Line("reader", "", json, string.Join("\n", [
        Read((ref Utf8JsonReader r) => r.GetString()), Read((ref Utf8JsonReader r) => r.GetBoolean()), Read((ref Utf8JsonReader r) => r.GetByte()), Read((ref Utf8JsonReader r) => r.GetSByte()),
        Read((ref Utf8JsonReader r) => r.GetInt16()), Read((ref Utf8JsonReader r) => r.GetInt32()), Read((ref Utf8JsonReader r) => r.GetInt64()), Read((ref Utf8JsonReader r) => r.GetUInt16()),
        Read((ref Utf8JsonReader r) => r.GetUInt32()), Read((ref Utf8JsonReader r) => r.GetUInt64()), Read((ref Utf8JsonReader r) => r.GetSingle()), Read((ref Utf8JsonReader r) => r.GetDouble()),
        Read((ref Utf8JsonReader r) => r.GetDecimal()), Read((ref Utf8JsonReader r) => Date(r.GetDateTime())), Read((ref Utf8JsonReader r) => Ticks(r.GetDateTimeOffset(), json)), Read((ref Utf8JsonReader r) => r.GetGuid()),
        Read((ref Utf8JsonReader r) => Convert.ToHexString(r.GetBytesFromBase64())), Read((ref Utf8JsonReader r) => r.ValueTextEquals("ab")), Read((ref Utf8JsonReader r) => r.GetComment()),
    ]));
    var element = JsonDocument.Parse(json).RootElement;
    Line("element", "", json, string.Join("\n", [
        Try(() => element.GetString()), Try(() => element.GetBoolean()), Try(() => element.GetByte()), Try(() => element.GetSByte()), Try(() => element.GetInt16()), Try(() => element.GetInt32()), Try(() => element.GetInt64()),
        Try(() => element.GetUInt16()), Try(() => element.GetUInt32()), Try(() => element.GetUInt64()), Try(() => element.GetSingle()), Try(() => element.GetDouble()), Try(() => element.GetDecimal()),
        Try(() => Date(element.GetDateTime())), Try(() => Ticks(element.GetDateTimeOffset(), json)), Try(() => element.GetGuid()), Try(() => Convert.ToHexString(element.GetBytesFromBase64())), Try(() => element.ValueEquals("ab")),
        Try(() => element.GetArrayLength()), Try(() => element.GetPropertyCount()), Try(() => element[0]), Try(() => element[1]), Try(() => element.GetProperty("a")), Try(() => element.GetProperty("b")),
        Try(() => element.EnumerateArray().Count()), Try(() => element.EnumerateObject().Count()), Try(() => element.GetRawText()), Try(() => element.ToString()),
    ]));
}

// ---- Documents

string Write(Action<Utf8JsonWriter> write, bool indented, JavaScriptEncoder? encoder = null)
{
    using var stream = new MemoryStream();
    using (var writer = new Utf8JsonWriter(stream, new() { Indented = indented, NewLine = "\n", Encoder = encoder })) write(writer);
    return Encoding.UTF8.GetString(stream.ToArray());
}
JsonDocumentOptions DocumentOptions(string name) => new()
{
    CommentHandling = name.Contains('s') ? JsonCommentHandling.Skip : JsonCommentHandling.Disallow, AllowTrailingCommas = name.Contains(','), AllowDuplicateProperties = !name.Contains('u'),
};
string Random(int depth)
{
    string space = random.Next(6) == 0 ? " " : "";
    switch (depth == 0 ? random.Next(4) : random.Next(9))
    {
        case 0: return space + new[] { "0", "1", "1.0", "10", "1e1", "-3.50", "123456789012345678901234567890" }[random.Next(7)];
        case 1: return new[] { "true", "false", "null" }[random.Next(3)] + space;
        case 2 or 3: return new[] { "\"\"", "\"a\"", "\"\\u0061\"", "\"é\"", "\"\\u00e9<\"", "\"\\\"\\\\\\/\"" }[random.Next(6)];
        case 4 or 5 or 6: return $"{{{string.Join(",", Enumerable.Range(0, random.Next(4)).Select(_ => $"{space}\"{new[] { "a", "b", "\\u0061", "c d", "é" }[random.Next(5)]}\":{space}{Random(depth - 1)}"))}}}";
        default: return $"[{space}{string.Join(",", Enumerable.Range(0, random.Next(4)).Select(_ => Random(depth - 1)))}]";
    }
}
void Document(string options, string json)
{
    Line("document", options, json, Try(() =>
    {
        using var document = JsonDocument.Parse(json, DocumentOptions(options));
        var result = new StringBuilder();
        void Walk(JsonElement element)
        {
            result.Append($"{element.ValueKind} {element.GetRawText()} {element}\n");
            if (element.ValueKind == JsonValueKind.Array) foreach (var item in element.EnumerateArray()) Walk(item);
            if (element.ValueKind != JsonValueKind.Object) return;
            foreach (var name in new[] { "a", "é", "x" }) result.Append(element.TryGetProperty(name, out var found) ? $"{name}={found.GetRawText()}\n" : $"no {name}\n");
            foreach (var property in element.EnumerateObject()) { result.Append($"{property.Name}: {property}\n"); Walk(property.Value); }
        }
        Walk(document.RootElement);
        result.Append(Write(document.WriteTo, false)).Append('\n').Append(Write(document.WriteTo, true, JavaScriptEncoder.UnsafeRelaxedJsonEscaping));
        return result.ToString();
    }));
}
foreach (var text in new[] { "", "[1,]", "{\"a\":1,}", "[1/*c*/,2]", "{\"a\" : 1 , \"a\":{ \"b\":[ ] } }", "{\"a\":1,\"\\u0061\":2}", "[{\"abcdefghijklmnopqrstuvwxyz\":1,\"abcdefghijklmnopqrstuvwxyz\":1}]", "[1", "[1]x", "{\"a\":1/*c*/, //\n}" })
    foreach (var name in new[] { "", "s,", "u" }) Document(name, text);
for (int i = 0; i < 80; i++) Document("", Random(3));

void Equal(string a, string b) => Line("equal", "", $"{a}\n{b}", Try(() => JsonElement.DeepEquals(JsonDocument.Parse(a).RootElement, JsonDocument.Parse(b).RootElement)));
string[] equal = ["1", "1.0", "10e-1", "0", "-0", "0.0e5", "100", "1e2", "\"a\"", "\"\\u0061\"", "null", "true", "[]", "[1]", "[1.0]", "[1,2]", "{}", "{\"a\":1,\"b\":2}", "{\"b\":2,\"\\u0061\":1.0}", "{\"a\":1,\"a\":2}", "{\"a\":2,\"a\":1}", "{\"a\":1,\"b\":[1,{\"x\":null}]}", "{\"b\":[1,{\"x\":null}],\"a\":1}"];
foreach (var a in equal) foreach (var b in equal) if (string.CompareOrdinal(a, b) <= 0) Equal(a, b);
for (int i = 0; i < 100; i++) { var a = Random(2); Equal(a, i % 3 == 0 ? Write(JsonDocument.Parse(a).WriteTo, true) : Random(1)); }

// ---- Writing

string Run(string options, string script)
{
    using var stream = new MemoryStream();
    using var writer = new Utf8JsonWriter(stream, new()
    {
        Indented = options.Contains('i'), IndentCharacter = options.Contains('t') ? '\t' : ' ', IndentSize = options.Contains('t') ? 1 : 2, NewLine = options.Contains('t') ? "\r\n" : "\n", SkipValidation = options.Contains('s'),
        MaxDepth = options.Contains('3') ? 3 : 0, Encoder = options.Contains('r') ? JavaScriptEncoder.UnsafeRelaxedJsonEscaping : null,
    });
    var result = new StringBuilder();
    int errors = 0;
    foreach (var op in script)
    {
        if (errors == 3) break;
        try
        {
            switch (op)
            {
                case '{': writer.WriteStartObject(); break;
                case '}': writer.WriteEndObject(); break;
                case '[': writer.WriteStartArray(); break;
                case ']': writer.WriteEndArray(); break;
                case 'O': writer.WriteStartObject("o"); break;
                case 'A': writer.WriteStartArray("a<"); break;
                case 'n': writer.WritePropertyName("né"); break;
                case 'e': writer.WritePropertyName(JsonEncodedText.Encode("e\"")); break;
                case 's': writer.WriteStringValue("s\n\"+é😀"); break;
                case 'S': writer.WriteString("S", "x"); break;
                case 'z': writer.WriteStringValue((string?)null); break;
                case 'Z': writer.WriteString("Z", (string?)null); break;
                case '1': writer.WriteNumberValue(1); break;
                case '2': writer.WriteNumber("2", 2.5); break;
                case '3': writer.WriteNumberValue(1e20); break;
                case '4': writer.WriteNumberValue(1.50m); break;
                case '5': writer.WriteNumberValue(double.NaN); break;
                case 't': writer.WriteBooleanValue(true); break;
                case 'T': writer.WriteBoolean("T", false); break;
                case '0': writer.WriteNullValue(); break;
                case 'N': writer.WriteNull("N"); break;
                case 'b': writer.WriteBase64StringValue([1, 2]); break;
                case 'B': writer.WriteBase64String("B", [255, 254, 253]); break;
                case 'c': writer.WriteCommentValue("c"); break;
                case 'C': writer.WriteCommentValue("*/"); break;
                case 'r': writer.WriteRawValue("[1, 2]"); break;
                case 'R': writer.WriteRawValue("[1"); break;
                case 'q': writer.WriteRawValue("x y", true); break;
                case 'Q': writer.WriteRawValue(""); break;
                case 'd': writer.WriteStringValue(new DateTimeOffset(2026, 12, 24, 10, 32, 9, 42, new TimeSpan(5, 45, 0))); break;
                case 'D': writer.WriteStringValue(new DateTime(2026, 12, 24, 10, 32, 9, DateTimeKind.Utc)); break;
                case 'g': writer.WriteStringValue(new Guid("0f8fad5b-d9cb-469f-a165-70867728950e")); break;
                case 'u': writer.WriteStringValueSegment("u<", false); break;
                case 'U': writer.WriteStringValueSegment("U", true); break;
                case 'v': writer.WriteStringValueSegment([0x76, 0xe2, 0x82], false); break;
                case 'w': writer.WriteStringValueSegment([0xac], false); break;
                case 'x': writer.WriteStringValueSegment([0xff, 0xf0, 0x9f], false); break;
                case 'V': writer.WriteStringValueSegment([0x56], true); break;
                case 'y': writer.WriteBase64StringSegment([1, 2], false); break;
                case 'Y': writer.WriteBase64StringSegment([3, 4], true); break;
                case 'f': writer.Flush(); break;
            }
        }
        catch (Exception e) { errors++; result.Append($"{op} {e.GetType().Name.Replace("JsonReaderException", "JsonException")}: {e.Message}\n"); }
    }
    result.Append($"{writer.CurrentDepth} {writer.BytesPending} {writer.BytesCommitted}\n");
    writer.Flush();
    return result.Append(Encoding.UTF8.GetString(stream.ToArray())).ToString();
}
string[] modes = ["", "i", "it", "r", "3", "i3r"];
const string Ops = "{}[]OAnesSzZ12345tT0NbBcCrRqQdDguUvwxVyYf";
foreach (var mode in modes) foreach (var op in Ops) { Line("write", mode, $"{op}", Run(mode, $"{op}")); Line("write", mode, $"[1{op}c1]", Run(mode, $"[1{op}c1]")); Line("write", mode, $"{{n{op}cS}}", Run(mode, $"{{n{op}cS}}")); }
for (int i = 0; i < 600; i++)
{
    // Mostly valid.
    var script = new StringBuilder(); var open = new Stack<bool>();
    for (int j = random.Next(3, 25); j > 0; j--)
    {
        if (random.Next(25) == 0) { script.Append(Ops[random.Next(Ops.Length)]); continue; }
        if (open.Count > 0 && random.Next(5) == 0) { script.Append(open.Pop() ? '}' : ']'); continue; }
        if (open.Count > 0 && open.Peek())
        {
            int name = random.Next(9);
            if (name > 1) { script.Append("OASZ2TNB"[name - 1]); if (name == 1) open.Push(false); continue; }
            script.Append(name == 0 ? 'n' : 'e'); if (random.Next(4) == 0) script.Append('c');
        }
        switch (random.Next(8))
        {
            case 0: script.Append('{'); open.Push(true); break;
            case 1: script.Append('['); open.Push(false); break;
            case 2: script.Append("uuU"); break;
            case 3: script.Append("vwxV"[random.Next(3)..]); break;
            case 4: script.Append("yyyY"[random.Next(4)..]); break;
            default: script.Append("sz134t0bcrqdDgf"[random.Next(15)]); break;
        }
    }
    while (open.Count > 0) script.Append(open.Pop() ? '}' : ']');
    var mode = modes[random.Next(modes.Length)];
    Line("write", mode, script.ToString(), Run(mode, script.ToString()));
}
// Without validation, only what makes sense.
foreach (var script in new[] { "]", "[1]]1", "{1}", "n1", "111", "{nn1}", "[n1]", "}1{" }) foreach (var mode in new[] { "s", "is" }) Line("write", mode, script, Run(mode, script));

delegate object? ReaderGet(ref Utf8JsonReader reader);

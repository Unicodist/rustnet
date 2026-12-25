// Writes reading.txt: what .NET 10 makes of each JSON text. Run it in a
// console project with `dotnet run > reading.txt`.
//
// Each line has a type, options, the text (as a JSON string) and the result:
// `=` and the value written again, or `!` and the message.
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Serialization;

var write = new JsonSerializerOptions { NumberHandling = JsonNumberHandling.AllowNamedFloatingPointLiterals };
var quote = new JsonSerializerOptions { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
var options = new Dictionary<string, JsonSerializerOptions>
{
    ["default"] = new(),
    ["quoted"] = new() { NumberHandling = JsonNumberHandling.AllowReadingFromString },
    ["named"] = new() { NumberHandling = JsonNumberHandling.AllowNamedFloatingPointLiterals },
    ["lenient"] = new() { ReadCommentHandling = JsonCommentHandling.Skip, AllowTrailingCommas = true },
    ["shallow"] = new() { MaxDepth = 2 },
    ["unique"] = new() { AllowDuplicateProperties = false },
};

void Read<T>(string type, string name, params string[] texts)
{
    foreach (var json in texts)
    {
        string result;
        try { result = "=" + JsonSerializer.Serialize(JsonSerializer.Deserialize<T>(json, options[name]), write); }
        catch (Exception e) { result = "!" + e.Message; }
        Console.WriteLine($"{type}\t{name}\t{JsonSerializer.Serialize(json, quote)}\t{result.Replace("\n", "\\n")}");
    }
}

string[] numbers = ["0", "-0", "1", "-1", "127", "128", "-128", "-129", "255", "256", "65535", "65536", "2147483647", "2147483648",
    "-2147483648", "-2147483649", "4294967295", "4294967296", "9223372036854775807", "9223372036854775808", "18446744073709551615",
    "18446744073709551616", "170141183460469231731687303715884105727", "170141183460469231731687303715884105728", "1.0", "1e2", "0.5"];
Read<sbyte>("i8", "default", numbers); Read<short>("i16", "default", numbers); Read<int>("i32", "default", numbers);
Read<long>("i64", "default", numbers); Read<Int128>("i128", "default", numbers); Read<byte>("u8", "default", numbers);
Read<ushort>("u16", "default", numbers); Read<uint>("u32", "default", numbers); Read<ulong>("u64", "default", numbers);
Read<UInt128>("u128", "default", numbers); Read<double>("f64", "default", numbers); Read<float>("f32", "default", numbers);
string[] floats = ["1e400", "-1e400", "1e-400", "1e38", "1e39", "0.1", "1e15", "1e16", "1.5e16", "1e17", "123456789012345678", "0.0001", "0.00001",
    "1.7976931348623157e308", "5e-324", "0.30000000000000004", "1e8", "1e9", "123456789", "16777217", "3.4028235e38", "1E+2", "-1.5E-7", "9007199254740993"];
Read<double>("f64", "default", floats); Read<float>("f32", "default", floats);

string[] invalid = ["", " ", "\n\n ", "01", "-", "1.", "1e", "1e+", "+1", "1a", "1 2", "nul", "nulx", "tru", "fals]", "'a'", "\"a", "]", "}",
    "//c\n1", "/*c*/1", "1/*", "\uFEFF1", "-a", "-01", ".5", "1.e", "1.5x", "1.5.5", "1ex", "1e+x", "1e5x", "\"\\q\"", "\"\\u12\"", "\"\\u12G4\"",
    "\"a\nb\"", "\"\t\"", "\"\\", "\"\\u", "\"\\u00", "é", "\u000b1", "x", "\"", "00", "1\u00a02", "NaN", "Infinity", "\"a\u007fb\""];
Read<int>("i32", "default", invalid); Read<string>("string", "default", invalid);
string[] arrays = ["[", "[1,", "[1,]", "[1 2]", "[}", "[1}", "[1]]", "[1]x", "[,]", "[1,,2]", "[1,\"x\"]", "[1,2,\n  true]", "{}", "null", "[]", " [ 1 , 2 ] ",
    "[1.5]", "[nullnull]", "[01]", "[-]", "[1,\r\n\r\n 1e]", "[\"\\u0031\"]", "[[1]]"];
Read<List<int>>("list", "default", arrays);
string[] objects = ["{", "{\"a\"", "{\"a\":", "{\"a\" 1}", "{a:1}", "{\"a\":1,}", "{\"a\":1,", "{\"a\":}", "{\"a\":1 \"b\":2}", "{\"a\":1]", "{1:2}", "{,}", "{\"a\":1,,}",
    "{\"a\",}", "[]", "{\"a\":1,\"a\":2}", "{\"a b\":\"x\"}", "{\"a.b\":\"x\"}", "{\"\":\"x\"}", "{\"it's\":\"x\"}", "{\"_a-1\":\"x\"}", "{\"é\":\"x\"}", "{\"a[0]\":\"x\"}",
    "{\"\\u0061\\n\":\"x\"}", "{\"\\u0061\":1}", "{\"\\ud800\":1}", " { \"a\" : 1 } ", "{\"a\":null}"];
Read<Dictionary<string, int>>("dictionary", "default", objects); Read<Dictionary<string, int>>("dictionary", "unique", "{\"a\":1,\"b\":2}");
Read<Dictionary<int, int>>("int_dictionary", "default", "{\"1\":2}", "{\"-1\":2}", "{\"x\":2}", "{\" 1\":2}", "{\"1.0\":2}", "{\"\":2}");
Read<Dictionary<bool, int>>("bool_dictionary", "default", "{\"True\":1}", "{\"false\":1}", "{\"yes\":1}");
Read<List<Dictionary<string, List<int>>>>("nested", "default", "[{\"a\":[1]},{\"b c\":[1,2,\"\"]}]", "[{\"a\":[1]},{\"b\":1}]");

string[] quoted = ["\"12\"", "\"-0\"", "\" 12\"", "\"12 \"", "\"1.0\"", "\"\"", "\"1e2\"", "\"+1\"", "\"99999999999\"", "\"\\u0031\"", "\"NaN\"", "\"Infinity\"", "\"-Infinity\"",
    "\"1.5\"", "\"nan\"", "\"inf\"", "\"1,5\"", "\"1e400\"", "\"0x1\"", "true", "1"];
foreach (var name in new[] { "default", "quoted", "named" }) { Read<int>("i32", name, quoted); Read<double>("f64", name, quoted); Read<float>("f32", name, quoted); }

string[] strings = ["\"\"", "\"a\\\"b\\\\c\\/d\\b\\f\\n\\r\\te\"", "\"\\\\\"", "\"\\\\\\\\n\"", "\"\\u00e9\\u0000\"", "\"\\ud83d\\ude00!\"", "\"\\ud800\"", "\"\\udc00\"", "\"\\ud800x\"",
    "\"\\ud800\\u0041\"", "\"\\ud800\\n\"", "\"\\ud800\\ud800\"", "\"0123456789abcdef\\n0123456789\"", "\"é😀\"", "1", "true", "[]", "{}"];
Read<string>("string", "default", strings); Read<char>("char", "default", "\"a\"", "\"ab\"", "\"\"", "1", "\"\\u0041\"", "\"é\"");
Read<bool>("bool", "default", "true", "false", "1", "\"true\"", "null", "True"); Read<bool?>("option", "default", "null", "true", "1");
Read<byte[]>("bytes", "default", "\"AQI=\"", "\"\"", "\"AQI\"", "\"A!==\"", "1", "\"+/+/\"");
Read<Guid>("guid", "default", "\"0f8fad5b-d9cb-469f-a165-70867728950e\"", "\"x\"", "1"); Read<decimal>("decimal", "default", "1.50", "-0.0", "1e3", "1e-3", "\"1\"", "79228162514264337593543950336", "null");
Read<decimal>("decimal", "quoted", "\"1.50\"", "\"x\"", "\"1,000\""); Read<DateTime>("date_time", "default", "\"2026-12-24T10:32:09.042Z\"", "\"24.12.2026\"");

string[] lenient = ["[1,]", "[,]", "[1,,]", "/*a*/[1/*b*/,//x\n2]//y", "/* * / */[1]", "//only", "/**/", "[1,/*c*/]", "[/*c*/]", "[1] //z\r\n ", "[/*]", "[/x]"];
Read<List<int>>("list", "lenient", lenient);
Read<Dictionary<string, int>>("dictionary", "lenient", "{\"a\":1,}", "{,}", "{\"a\"/*x*/:1}", "{\"a\":/*y*/1/*z*/,/*w*/}", "{\"a\":1,,}", "{/*x*/\"a\":1}");
Read<List<List<List<int>>>>("deep", "shallow", "[[]]", "[[[1]]]"); Read<JsonElement>("any", "default", new string('[', 65));

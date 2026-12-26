// Checks what a page sees, and reports it to tests/window.rs.
"use strict";
const failures = [];
const check = (name, ok) => { if (!ok) failures.push(name); };
const equal = (name, actual, expected) => {
  const [a, e] = [JSON.stringify(actual), JSON.stringify(expected)];
  if (a !== e) failures.push(`${name}: ${a} instead of ${e}`);
};
const failure = async (promise) => { try { await promise; } catch (error) { return error; } return null; };

async function run() {
  // Calls
  equal("one argument", await rustnet.invoke("greet", "Zoë \u{1F600}"), "Hello, Zoë \u{1F600}!");
  equal("several arguments", await rustnet.invoke("add", 1, 2), 3);
  equal("no argument", await rustnet.invoke("nothing"), null);
  equal("names and scopes", await rustnet.invoke("order", { itemCount: 2 }), { itemCount: 3, sameScope: true });
  const bytes = new Uint8Array(3_000_000).map((_, i) => i % 251);
  const reversed = new Uint8Array(await rustnet.invokeBytes("reverse", bytes));
  check("bytes", reversed.length === bytes.length && reversed.every((b, i) => b === bytes[bytes.length - 1 - i]));
  const many = await Promise.all(Array.from({ length: 200 }, (_, i) => rustnet.invoke("add", i, i)));
  check("many calls at once", many.every((sum, i) => sum === 2 * i));

  // Errors
  let error = await failure(rustnet.invoke("fail"));
  check("error class", error instanceof rustnet.RustnetError && error instanceof Error);
  equal("error", [error?.type, error?.message], ["System.InvalidOperationException", "It failed."]);
  error = await failure(rustnet.invoke("panic"));
  equal("panic", error?.message, "The handler ended without an answer.");
  error = await failure(rustnet.invoke("add", "x"));
  equal("bad arguments", error?.type, "System.ArgumentException");
  error = await failure(rustnet.invoke("missing"));
  check("unknown channel", error?.message.includes("missing"));

  // Events
  const received = [];
  const stop = rustnet.on("tick", (value) => received.push(value));
  rustnet.once("tick", (value) => received.push(`once ${value.n}`));
  const last = new Promise((resolve) => rustnet.once("last", resolve));
  await rustnet.invoke("send-events");
  equal("payload", await last, { "__proto__x": 1, text: "</script>\u2028'\"\\" });
  equal("events", received.length, 101);
  equal("event order", received.filter((v) => typeof v === "object").map((v) => v.n), Array.from({ length: 100 }, (_, i) => i));
  stop();

  // `off` also removes `once`
  let removed = true;
  const listener = () => { removed = false; };
  rustnet.once("last", listener);
  rustnet.off("last", listener);
  const again = new Promise((resolve) => rustnet.on("last", resolve));
  await rustnet.invoke("send-events");
  await again;
  check("off after once", removed);

  // The bridge can't be replaced
  const { invoke } = rustnet;
  try { window.rustnet = null; } catch {}
  try { rustnet.invoke = null; } catch {}
  check("bridge is fixed", window.rustnet?.invoke === invoke);

  // Security
  check("secure context", window.isSecureContext);
  check("inline script", window.inlineScriptRan === undefined);
  check("eval", (await failure((async () => eval("1"))())) !== null);
  check("network", (await failure(fetch("https://example.com/"))) !== null);
  const post = (headers) => fetch("/_rustnet/invoke", { method: "POST", body: "[1,2]", headers });
  equal("call without a key", (await post({ "X-Rustnet-Channel": "add" })).status, 403);
  equal("call with a wrong key", (await post({ "X-Rustnet-Channel": "add", "X-Rustnet-Key": "x" })).status, 403);
  equal("GET call", (await fetch("/_rustnet/invoke")).status, 405);
  equal("file outside", (await fetch("/..%2fCargo.toml")).status, 404);
  equal("missing file", (await fetch("/nope.html")).status, 404);
  equal("file", (await (await fetch("/data/a%20b.json")).json()), { ok: true });
  const part = await fetch("/test.js", { headers: { Range: "bytes=3-12" } });
  equal("range", [part.status, await part.text()], [206, "Checks wha"]);
  equal("content range", part.headers.get("Content-Range")?.split("/")[0], "bytes 3-12");
  equal("range outside", (await fetch("/test.js", { headers: { Range: "bytes=99999999-" } })).status, 416);
  const frame = document.createElement("iframe");
  frame.src = "/data/a%20b.json";
  const frameLoaded = new Promise((resolve) => { frame.onload = resolve; setTimeout(resolve, 500); });
  document.body.append(frame);
  await frameLoaded;
  let bridge;
  try { bridge = frame.contentWindow.rustnet; } catch {}
  check("no bridge in frames", bridge === undefined);
  frame.remove();
  check("window.open", !window.open("https://example.com/"));
  const media = navigator.mediaDevices?.getUserMedia?.({ audio: true });
  if (media) check("microphone", (await failure(media)) !== null);
  // Blocked: the page stays, and the next lines run.
  location.href = "https://example.com/";
  await new Promise((resolve) => setTimeout(resolve, 300));
  equal("navigation", location.pathname, "/");

  // Speed
  const start = performance.now();
  for (let i = 0; i < 500; i++) await rustnet.invoke("add", 1, 2);
  return (performance.now() - start) / 500;
}

addEventListener("DOMContentLoaded", async () => {
  // tests/window.rs opens and leaves this page in a second window.
  if (location.search) return;
  let time = -1;
  try { time = await run(); } catch (error) { failures.push(`unexpected: ${error?.stack ?? error} ${error?.message}`); }
  await rustnet.invoke("done", { failures, time });
});

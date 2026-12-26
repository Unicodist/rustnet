// Runs before the scripts of every page, in the main frame only. Only the
// application's own pages get `window.rustnet` and the key that calls need.
(() => {
  "use strict";
  const origin = "__ORIGIN__";
  // On Windows, frames get this script too.
  if (window !== window.top) return;
  if (location.protocol + "//" + location.host !== origin) return;
  const key = "__KEY__";
  const endpoint = origin + "/_rustnet/invoke";
  const { fetch, encodeURIComponent, Map, Set, Uint8Array, reportError, console } = window;
  const { parse, stringify } = JSON;
  const listeners = new Map();

  class RustnetError extends Error {
    constructor(type, message) {
      super(message);
      this.name = "RustnetError";
      this.type = type;
    }
  }

  const call = async (channel, body, contentType) => {
    const response = await fetch(endpoint, {
      method: "POST",
      headers: {
        "Content-Type": contentType,
        "X-Rustnet-Channel": encodeURIComponent(channel),
        "X-Rustnet-Key": key,
      },
      body,
      cache: "no-store",
    });
    if (response.ok) return response;
    let error = null;
    try {
      error = await response.json();
    } catch {}
    throw new RustnetError(error?.type ?? "System.Exception", error?.message ?? `The call failed (${response.status}).`);
  };

  const invoke = async (channel, ...args) => {
    const value = args.length > 1 ? args : args[0];
    const response = await call(channel, stringify(value) ?? "null", "application/json");
    return response.json();
  };

  const invokeBytes = async (channel, bytes = new Uint8Array()) => {
    const response = await call(channel, bytes, "application/octet-stream");
    return response.arrayBuffer();
  };

  // Each entry has the listener, and whether it is for one event only.
  const remove = (channel, matches) => {
    const entries = listeners.get(channel);
    for (const entry of entries ?? []) {
      if (matches(entry)) entries.delete(entry);
    }
  };

  const off = (channel, listener) => remove(channel, (entry) => entry.listener === listener);

  const add = (channel, listener, once) => {
    if (typeof listener !== "function") throw new TypeError("The listener must be a function.");
    if (!listeners.has(channel)) listeners.set(channel, new Set());
    const entry = { listener, once };
    listeners.get(channel).add(entry);
    return () => remove(channel, (other) => other === entry);
  };

  const on = (channel, listener) => add(channel, listener, false);

  const once = (channel, listener) => add(channel, listener, true);

  // Called by BrowserWindow::send with a batch of [channel, value] pairs.
  const deliver = (json) => {
    for (const [channel, value] of parse(json)) {
      const entries = listeners.get(channel);
      for (const entry of [...(entries ?? [])]) {
        // An earlier listener may have removed it.
        if (!entries.has(entry)) continue;
        if (entry.once) entries.delete(entry);
        const { listener } = entry;
        try {
          listener(value);
        } catch (error) {
          if (reportError) reportError.call(window, error);
          else console.error(error);
        }
      }
    }
  };

  // The web views disagree about this: some ignore it, or close only the page.
  window.close = () => {
    fetch(origin + "/_rustnet/close", { method: "POST", headers: { "X-Rustnet-Key": key } }).catch(() => {});
  };

  Object.defineProperty(window, "rustnet", {
    value: Object.freeze({ invoke, invokeBytes, on, once, off, RustnetError }),
    enumerable: true,
  });
  Object.defineProperty(window, "__rustnetDeliver", { value: deliver });
})();

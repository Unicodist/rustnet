// Runs before the scripts of every page, in the main frame only. Only the
// application's own pages get `window.rustnet` and the key that calls need.
(() => {
  "use strict";
  const origin = "__ORIGIN__";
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

  const off = (channel, listener) => {
    listeners.get(channel)?.delete(listener);
  };

  const on = (channel, listener) => {
    if (typeof listener !== "function") throw new TypeError("The listener must be a function.");
    if (!listeners.has(channel)) listeners.set(channel, new Set());
    listeners.get(channel).add(listener);
    return () => off(channel, listener);
  };

  const once = (channel, listener) => {
    const remove = on(channel, (value) => {
      remove();
      listener(value);
    });
    return remove;
  };

  // Called by BrowserWindow::send with a batch of [channel, value] pairs.
  const deliver = (json) => {
    for (const [channel, value] of parse(json)) {
      for (const listener of [...(listeners.get(channel) ?? [])]) {
        try {
          listener(value);
        } catch (error) {
          if (reportError) reportError.call(window, error);
          else console.error(error);
        }
      }
    }
  };

  Object.defineProperty(window, "rustnet", {
    value: Object.freeze({ invoke, invokeBytes, on, once, off, RustnetError }),
    enumerable: true,
  });
  Object.defineProperty(window, "__rustnetDeliver", { value: deliver });
})();

import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  containerAttach,
  localLaunch,
  mergeUserAttributes,
  stdSourceMap,
  WAIT_FOR_STOP_COMMAND,
} from "../../src/core/lldb";

describe("localLaunch", () => {
  it("launches the program with Rust support", () => {
    const config = localLaunch({
      name: "rustnet: app",
      program: "/w/target/debug/app",
      args: ["--x"],
      cwd: "/w",
      env: { A: "1" },
      stopOnEntry: false,
      rust: { formatterDir: "/sys/lib/rustlib/etc", stdSourceMap: { "/rustc/abc": "/sys/lib/rustlib/src/rust" } },
    });
    assert.deepEqual(config, {
      type: "lldb",
      request: "launch",
      name: "rustnet: app",
      program: "/w/target/debug/app",
      args: ["--x"],
      cwd: "/w",
      env: { A: "1" },
      stopOnEntry: false,
      sourceLanguages: ["rust"],
      initCommands: ['command script import "/sys/lib/rustlib/etc/lldb_lookup.py"'],
      sourceMap: { "/rustc/abc": "/sys/lib/rustlib/src/rust" },
    });
  });
});

describe("containerAttach", () => {
  it("attaches to lldb-server through the published port", () => {
    const config = containerAttach({
      name: "n",
      hostProgram: "/w/target/rustnet-container/debug/app",
      port: 49153,
      hostPlatform: "linux",
      sourceMap: {},
      stopOnEntry: true,
      rust: {},
    });
    assert.deepEqual(config, {
      type: "lldb",
      request: "attach",
      name: "n",
      targetCreateCommands: ['target create "/w/target/rustnet-container/debug/app"'],
      processCreateCommands: ["gdb-remote 127.0.0.1:49153", WAIT_FOR_STOP_COMMAND],
      sourceLanguages: ["rust"],
    });
  });

  it("selects the Linux platform and maps sources from Windows", () => {
    const config = containerAttach({
      name: "n",
      hostProgram: "C:\\w\\target\\rustnet-container\\debug\\app",
      port: 1,
      hostPlatform: "win32",
      sourceMap: { "/workspaces/w": "C:\\w" },
      stopOnEntry: false,
      rust: { formatterDir: "C:\\store\\etc" },
    });
    assert.deepEqual(config.targetCreateCommands, [
      "platform select remote-linux",
      'target create "C:/w/target/rustnet-container/debug/app"',
    ]);
    assert.deepEqual(config.sourceMap, { "/workspaces/w": "C:\\w" });
    // CodeLLDB doesn't resume a process made by processCreateCommands.
    assert.deepEqual(config.processCreateCommands, [
      "gdb-remote 127.0.0.1:1",
      WAIT_FOR_STOP_COMMAND,
      "process continue",
    ]);
    assert.equal((config.initCommands as string[]).length, 1);
  });
});

describe("mergeUserAttributes", () => {
  const base = localLaunch({
    name: "n",
    program: "/p",
    args: [],
    cwd: "/",
    env: { A: "1" },
    stopOnEntry: false,
    rust: { formatterDir: "/etc" },
  });

  it("appends commands, merges maps and overrides the rest", () => {
    const merged = mergeUserAttributes(base, {
      type: "cppdbg",
      request: "attach",
      initCommands: ["settings set x y"],
      env: { B: "2" },
      sourceMap: { "/a": "/b" },
      terminal: "external",
      expressions: "native",
    });
    assert.equal(merged.type, "lldb");
    assert.equal(merged.request, "launch");
    assert.deepEqual((merged.initCommands as string[]).slice(-1), ["settings set x y"]);
    assert.equal((merged.initCommands as string[]).length, 2);
    assert.deepEqual(merged.env, { A: "1", B: "2" });
    assert.deepEqual(merged.sourceMap, { "/a": "/b" });
    assert.equal(merged.terminal, "external");
  });

  it("runs the user's attach commands before a container session resumes", () => {
    const attach = containerAttach({
      name: "n",
      hostProgram: "/w/app",
      port: 7,
      hostPlatform: "linux",
      sourceMap: {},
      stopOnEntry: false,
      rust: {},
    });
    const merged = mergeUserAttributes(attach, { processCreateCommands: ["process handle SIGPIPE -s false"] });
    assert.deepEqual(merged.processCreateCommands, [
      "gdb-remote 127.0.0.1:7",
      WAIT_FOR_STOP_COMMAND,
      "process handle SIGPIPE -s false",
      "process continue",
    ]);
  });

  it("leaves the configuration alone without user attributes", () => {
    assert.equal(mergeUserAttributes(base, undefined), base);
  });
});

describe("stdSourceMap", () => {
  it("maps std only when its sources are installed", () => {
    assert.deepEqual(stdSourceMap("abc", "/src"), { "/rustc/abc": "/src" });
    assert.deepEqual(stdSourceMap("abc", undefined), {});
    assert.deepEqual(stdSourceMap(null, "/src"), {});
  });
});

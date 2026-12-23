import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  formatterCommands,
  lldbQuote,
  locateCli,
  NotRustnetCliError,
  parseSdkEnv,
  pathKey,
  toolchainEnv,
} from "../../src/core/sdk";
import type { SdkEnv } from "../../src/core/sdk";

const privateSdk = {
  version: 1,
  installed: true,
  source: "private",
  root: "/npm/@rustnet/cli-linux-x64/toolchain",
  cargo: "/npm/@rustnet/cli-linux-x64/toolchain/cargo/bin/cargo",
  rustc: "/npm/@rustnet/cli-linux-x64/toolchain/cargo/bin/rustc",
  binDir: "/npm/@rustnet/cli-linux-x64/toolchain/cargo/bin",
  env: { RUSTUP_HOME: "/t/rustup", CARGO_HOME: "/t/cargo" },
  host: "x86_64-unknown-linux-gnu",
  release: "1.97.0",
  commitHash: "2d8144b7880597b6e6d3dfd63a9a9efae3f533d3",
  sysroot: "/t/rustup/toolchains/stable-x86_64-unknown-linux-gnu",
};

describe("parseSdkEnv", () => {
  it("reads a found toolchain", () => {
    const sdk = parseSdkEnv(JSON.stringify(privateSdk));
    assert.equal(sdk.installed, true);
    assert.ok(sdk.installed);
    assert.equal(sdk.source, "private");
    assert.deepEqual(sdk.env, privateSdk.env);
  });

  it("reads a missing toolchain", () => {
    assert.deepEqual(parseSdkEnv('{"version":1,"installed":false}'), { installed: false });
  });

  it("accepts nulls for what rustc couldn't tell", () => {
    const sdk = parseSdkEnv(JSON.stringify({ ...privateSdk, sysroot: null, release: null, commitHash: null }));
    assert.equal((sdk as SdkEnv).sysroot, null);
  });

  it("rejects anything else as not the rustnet CLI", () => {
    assert.throws(() => parseSdkEnv("rustnet 1.0 network monitor"), NotRustnetCliError);
    assert.throws(() => parseSdkEnv('{"version":2,"installed":true}'), NotRustnetCliError);
    assert.throws(() => parseSdkEnv(JSON.stringify({ ...privateSdk, cargo: "" })), NotRustnetCliError);
  });
});

describe("toolchainEnv", () => {
  const sdk = parseSdkEnv(JSON.stringify(privateSdk)) as SdkEnv;

  it("sets the toolchain's variables and puts its bin folder first", () => {
    const env = toolchainEnv(sdk, { PATH: "/usr/bin", HOME: "/h" }, "linux");
    assert.equal(env.PATH, `${sdk.binDir}:/usr/bin`);
    assert.equal(env.RUSTUP_HOME, "/t/rustup");
    assert.equal(env.HOME, "/h");
  });

  it("keeps Windows' spelling of Path", () => {
    const env = toolchainEnv({ ...sdk, binDir: "C:\\t\\bin" }, { Path: "C:\\Windows" }, "win32");
    assert.equal(env.Path, "C:\\t\\bin;C:\\Windows");
    assert.equal(env.PATH, undefined);
    assert.equal(pathKey({}, "win32"), "Path");
  });
});

describe("locateCli", () => {
  const files = (list: string[]) => {
    const set = new Set(list);
    return (f: string) => set.has(f);
  };

  it("uses the configured path", () => {
    assert.equal(
      locateCli({ configured: "/opt/rustnet", env: {}, platform: "linux", arch: "x64", exists: () => false }),
      "/opt/rustnet",
    );
  });

  it("finds a native executable on PATH", () => {
    assert.equal(
      locateCli({
        configured: "",
        env: { PATH: "/a:/home/ash/.cargo/bin" },
        platform: "linux",
        arch: "x64",
        exists: files(["/home/ash/.cargo/bin/rustnet"]),
        realpath: (f) => f,
      }),
      "/home/ash/.cargo/bin/rustnet",
    );
  });

  it("resolves a global npm install on Linux to the native executable", () => {
    const launcher = "/usr/lib/node_modules/@rustnet/cli/bin/rustnet.js";
    const native = "/usr/lib/node_modules/@rustnet/cli/node_modules/@rustnet/cli-linux-x64/bin/rustnet";
    assert.equal(
      locateCli({
        configured: "",
        env: { PATH: "/usr/bin" },
        platform: "linux",
        arch: "x64",
        exists: files(["/usr/bin/rustnet", native]),
        realpath: () => launcher,
      }),
      native,
    );
  });

  it("resolves a hoisted local npm install", () => {
    const launcher = "/p/node_modules/@rustnet/cli/bin/rustnet.js";
    const native = "/p/node_modules/@rustnet/cli-darwin-arm64/bin/rustnet";
    assert.equal(
      locateCli({
        configured: "",
        env: { PATH: "/p/node_modules/.bin" },
        platform: "darwin",
        arch: "arm64",
        exists: files(["/p/node_modules/.bin/rustnet", native]),
        realpath: () => launcher,
      }),
      native,
    );
  });

  it("resolves npm's rustnet.cmd on Windows", () => {
    const native =
      "C:\\Users\\a\\AppData\\Roaming\\npm\\node_modules\\@rustnet\\cli\\node_modules\\@rustnet\\cli-win32-x64\\bin\\rustnet.exe";
    assert.equal(
      locateCli({
        configured: "",
        env: { Path: "C:\\Windows;C:\\Users\\a\\AppData\\Roaming\\npm" },
        platform: "win32",
        arch: "x64",
        exists: files(["C:\\Users\\a\\AppData\\Roaming\\npm\\rustnet.cmd", native]),
      }),
      native,
    );
  });

  it("resolves the unscoped fallback package", () => {
    const launcher = "/usr/lib/node_modules/rustnet-cli/bin/rustnet.js";
    const native = "/usr/lib/node_modules/rustnet-cli/node_modules/rustnet-cli-linux-arm64/bin/rustnet";
    assert.equal(
      locateCli({
        configured: "",
        env: { PATH: "/usr/bin" },
        platform: "linux",
        arch: "arm64",
        exists: files(["/usr/bin/rustnet", native]),
        realpath: () => launcher,
      }),
      native,
    );
  });

  it("skips a Windows launcher it can't resolve, and reports nothing found", () => {
    assert.equal(
      locateCli({
        configured: "",
        env: { Path: "C:\\npm" },
        platform: "win32",
        arch: "x64",
        exists: files(["C:\\npm\\rustnet.cmd"]),
      }),
      undefined,
    );
    assert.equal(
      locateCli({ configured: "", env: {}, platform: "linux", arch: "x64", exists: () => false }),
      undefined,
    );
  });
});

describe("lldb commands", () => {
  it("quote paths", () => {
    assert.equal(lldbQuote('C:/a "b"/c$'), '"C:/a \\"b\\"/c\\$"');
  });

  it("skip lldb_commands where the toolchain no longer ships it", () => {
    assert.deepEqual(
      formatterCommands("/sys/lib/rustlib/etc", () => false),
      ['command script import "/sys/lib/rustlib/etc/lldb_lookup.py"'],
    );
  });

  it("load the Rust formatters with forward slashes", () => {
    assert.deepEqual(
      formatterCommands("C:\\rust\\lib\\rustlib\\etc\\", () => true),
      [
        'command script import "C:/rust/lib/rustlib/etc/lldb_lookup.py"',
        'command source -s true "C:/rust/lib/rustlib/etc/lldb_commands"',
      ],
    );
  });
});

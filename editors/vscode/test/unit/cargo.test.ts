import * as assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, it } from "node:test";

import {
  buildArgs,
  CargoMessageReader,
  cliConfigurationArgs,
  debuggableTargets,
  describeTarget,
  findExecutable,
  packageName,
  parseMetadata,
  profileArgs,
} from "../../src/core/cargo";
import type { Artifact } from "../../src/core/cargo";

// Captured from test/fixtures/hello (paths rewritten to /work/hello).
const data = (name: string) =>
  fs.readFileSync(path.join(__dirname, "..", "..", "..", "test", "unit", "data", name), "utf8");

describe("configurations", () => {
  it("map to cargo profiles like the CLI", () => {
    assert.deepEqual(profileArgs(undefined), []);
    assert.deepEqual(profileArgs("Debug"), []);
    assert.deepEqual(profileArgs("dev"), []);
    assert.deepEqual(profileArgs("RELEASE"), ["--release"]);
    assert.deepEqual(profileArgs("bench-lto"), ["--profile", "bench-lto"]);
    assert.throws(() => profileArgs("../x"), /not a valid configuration/);
  });

  it("pass through to the CLI as -c", () => {
    assert.deepEqual(cliConfigurationArgs(""), []);
    assert.deepEqual(cliConfigurationArgs("Release"), ["-c", "Release"]);
    assert.throws(() => cliConfigurationArgs("a b"));
  });
});

describe("buildArgs", () => {
  it("builds each kind of target without running it", () => {
    const json = ["--message-format=json-diagnostic-rendered-ansi", "--color=always"];
    assert.deepEqual(buildArgs({ kind: "bin", name: "app" }, {}), ["build", "--bin", "app", ...json]);
    assert.deepEqual(buildArgs({ kind: "example", name: "demo" }, { configuration: "Release" }), [
      "build",
      "--example",
      "demo",
      "--release",
      ...json,
    ]);
    assert.deepEqual(buildArgs({ kind: "test", name: "smoke", package: "core" }, { manifestPath: "/w/Cargo.toml" }), [
      "test",
      "--no-run",
      "--test",
      "smoke",
      "--package",
      "core",
      "--manifest-path",
      "/w/Cargo.toml",
      ...json,
    ]);
    assert.deepEqual(buildArgs({ kind: "lib", name: "hello" }, { extra: ["--features", "x"] }), [
      "test",
      "--no-run",
      "--lib",
      ...json,
      "--features",
      "x",
    ]);
  });
});

describe("metadata", () => {
  const metadata = parseMetadata(data("metadata.json"));

  it("reads the workspace members and their targets", () => {
    assert.equal(metadata.workspaceRoot, "/work/hello");
    assert.equal(metadata.targetDirectory, "/work/hello/target");
    assert.equal(metadata.packages.length, 1);
    assert.equal(metadata.packages[0]?.manifestPath, "/work/hello/Cargo.toml");
  });

  it("lists debuggable targets, executables first", () => {
    assert.deepEqual(debuggableTargets(metadata), [
      { kind: "bin", name: "hello" },
      { kind: "example", name: "demo" },
      { kind: "test", name: "smoke" },
      { kind: "lib", name: "hello" },
    ]);
  });

  it("names packages in workspaces", () => {
    const two = {
      ...metadata,
      packages: [
        metadata.packages[0]!,
        { ...metadata.packages[0]!, name: "other", id: "path+file:///work/other#0.1.0" },
      ],
    };
    assert.ok(debuggableTargets(two).every((t) => t.package !== undefined));
  });

  it("rejects output that isn't metadata", () => {
    assert.throws(() => parseMetadata("[]"), /unexpected/);
  });
});

describe("CargoMessageReader", () => {
  it("finds the executable of a bin build, however the output is split", () => {
    const text: string[] = [];
    const reader = new CargoMessageReader((t) => text.push(t));
    const raw = data("build-bin.jsonl");
    for (let i = 0; i < raw.length; i += 7) {
      reader.push(raw.slice(i, i + 7));
    }
    reader.end();
    assert.equal(reader.result.success, true);
    assert.equal(
      findExecutable(reader.result.artifacts, { kind: "bin", name: "hello" }),
      "/work/hello/target/debug/hello",
    );
    assert.deepEqual(text, []);
  });

  it("finds the unit test executable of a library", () => {
    const reader = new CargoMessageReader(() => undefined);
    reader.push(data("build-lib-tests.jsonl"));
    reader.end();
    const exe = findExecutable(reader.result.artifacts, { kind: "lib", name: "hello" });
    assert.match(exe ?? "", /^\/work\/hello\/target\/debug\/deps\/hello-[0-9a-f]+$/);
    assert.equal(findExecutable(reader.result.artifacts, { kind: "bin", name: "hello" }), undefined);
  });

  it("collects diagnostics and passes their rendering on", () => {
    const text: string[] = [];
    const reader = new CargoMessageReader((t) => text.push(t));
    reader.push(data("build-warning.jsonl"));
    reader.end();
    const [warning] = reader.result.diagnostics;
    assert.equal(warning?.level, "warning");
    assert.match(warning?.message ?? "", /unused variable/);
    const span = warning?.spans.find((s) => s.isPrimary);
    assert.equal(span?.fileName, "src/main.rs");
    assert.equal(span?.lineStart, 3);
    assert.match(text.join(""), /unused/);
  });

  it("passes on lines that aren't JSON messages", () => {
    const text: string[] = [];
    const reader = new CargoMessageReader((t) => text.push(t));
    reader.push("running build script\n{not json\r\n");
    reader.push("tail");
    reader.end();
    assert.deepEqual(text, ["running build script\n", "{not json\n", "tail\n"]);
  });
});

describe("findExecutable", () => {
  const artifact = (over: Partial<Artifact>): Artifact => ({
    packageId: "path+file:///w/app#0.1.0",
    targetName: "app",
    kind: ["bin"],
    test: false,
    executable: "/w/target/debug/app",
    ...over,
  });

  it("tells a bin from its test harness", () => {
    const artifacts = [artifact({}), artifact({ test: true, executable: "/w/target/debug/deps/app-1" })];
    assert.equal(findExecutable(artifacts, { kind: "bin", name: "app" }), "/w/target/debug/app");
  });

  it("picks the package's target in a workspace", () => {
    const artifacts = [
      artifact({ packageId: "path+file:///w/a#0.1.0", executable: "/w/target/debug/a-tool" }),
      artifact({ packageId: "path+file:///w/b#0.1.0", executable: "/w/target/debug/b-tool" }),
    ];
    assert.equal(findExecutable(artifacts, { kind: "bin", name: "app" }), undefined);
    assert.equal(findExecutable(artifacts, { kind: "bin", name: "app", package: "b" }), "/w/target/debug/b-tool");
  });
});

describe("packageName", () => {
  it("reads every package id format", () => {
    assert.equal(packageName("path+file:///work/hello#0.1.0"), "hello");
    assert.equal(packageName("path+file:///work/dir#my-app@0.1.0"), "my-app");
    assert.equal(packageName("registry+https://github.com/rust-lang/crates.io-index#serde@1.0.200"), "serde");
    assert.equal(packageName("hello 0.1.0 (path+file:///work/hello)"), "hello");
    assert.equal(packageName("path+file:///C:/work/my%20app#0.1.0"), "my app");
  });
});

describe("describeTarget", () => {
  it("reads naturally", () => {
    assert.equal(describeTarget({ kind: "bin", name: "app" }), "app");
    assert.equal(describeTarget({ kind: "example", name: "demo", package: "core" }), "example demo (core)");
    assert.equal(describeTarget({ kind: "lib", name: "core", package: "core" }), "unit tests of core");
  });
});

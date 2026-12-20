import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  CARGO_HOME,
  CARGO_HOME_VOLUME,
  containerTargetDir,
  DEBUG_DOCKERFILE,
  debugContainerName,
  debugImageTag,
  isListening,
  LLDB_SERVER,
  lldbServerCommand,
  parsePublishedPort,
  parseRootless,
  runArgs,
  userArgs,
} from "../../src/core/container";
import type { HostInfo, RunOptions } from "../../src/core/container";

const options: RunOptions = {
  image: "docker.io/library/rust:1",
  mounts: [{ host: "/src/app", container: "/src/app" }],
  workdir: "/src/app",
  env: { CARGO_TARGET_DIR: "/src/app/target/rustnet-container" },
  cargoHomeDir: "/src/app/target/rustnet-container/cargo-home",
  command: ["cargo", "build"],
  interactive: false,
};

describe("userArgs", () => {
  it("runs as the host user only for rootful engines on Linux", () => {
    assert.deepEqual(userArgs({ platform: "linux", uid: 1000, gid: 100, rootless: false }), ["--user", "1000:100"]);
    assert.deepEqual(userArgs({ platform: "linux", uid: 1000, gid: 100, rootless: true }), []);
    assert.deepEqual(userArgs({ platform: "linux", uid: 0, gid: 0, rootless: false }), []);
    assert.deepEqual(userArgs({ platform: "darwin", uid: 501, gid: 20, rootless: false }), []);
  });
});

describe("runArgs", () => {
  it("builds as the host user with a cargo home it can write on rootful Linux", () => {
    const host: HostInfo = { platform: "linux", uid: 1000, gid: 1000, rootless: false };
    assert.deepEqual(runArgs(options, host), [
      "run",
      "--rm",
      "--init",
      "-i",
      "--label",
      "dev.rustnet.vscode",
      "--user",
      "1000:1000",
      "--security-opt",
      "label=disable",
      "-v",
      "/src/app:/src/app",
      "-w",
      "/src/app",
      "-e",
      "CARGO_HOME=/src/app/target/rustnet-container/cargo-home",
      "-e",
      "CARGO_TARGET_DIR=/src/app/target/rustnet-container",
      "-e",
      "HOME=/tmp",
      "docker.io/library/rust:1",
      "cargo",
      "build",
    ]);
  });

  it("gives the host user a rustup home when the project pins a toolchain", () => {
    const host: HostInfo = { platform: "linux", uid: 1000, gid: 1000, rootless: false };
    const args = runArgs({ ...options, rustupHomeDir: "/src/app/target/rustnet-container/rustup-home" }, host);
    assert.ok(args.includes("RUSTUP_HOME=/src/app/target/rustnet-container/rustup-home"));
    const rootless = runArgs({ ...options, rustupHomeDir: "/x" }, { ...host, rootless: true });
    assert.ok(!rootless.some((a) => a.startsWith("RUSTUP_HOME=")));
  });

  it("shares the cargo cache volume when the engine maps users itself", () => {
    const host: HostInfo = { platform: "darwin", uid: 501, gid: 20, rootless: false };
    const args = runArgs(
      {
        ...options,
        interactive: true,
        name: "n",
        publish: ["127.0.0.1::2345"],
        debug: true,
        extraArgs: ["--network", "host"],
      },
      host,
    );
    assert.deepEqual(args, [
      "run",
      "--rm",
      "--init",
      "-it",
      "--name",
      "n",
      "--label",
      "dev.rustnet.vscode",
      "--cap-add=SYS_PTRACE",
      "--security-opt",
      "seccomp=unconfined",
      "-v",
      "/src/app:/src/app",
      "-v",
      `${CARGO_HOME_VOLUME}:${CARGO_HOME}`,
      "-p",
      "127.0.0.1::2345",
      "-w",
      "/src/app",
      "-e",
      `CARGO_HOME=${CARGO_HOME}`,
      "-e",
      "CARGO_TARGET_DIR=/src/app/target/rustnet-container",
      "--network",
      "host",
      "docker.io/library/rust:1",
      "cargo",
      "build",
    ]);
  });
});

describe("debug containers", () => {
  it("restart lldb-server after each session so Restart can reconnect", () => {
    const command = lldbServerCommand("/src/app/target/rustnet-container/debug/app", ["a b", "--x"]);
    assert.equal(command[0], "sh");
    assert.equal(command[1], "-c");
    assert.match(command[2] ?? "", new RegExp(`while :; do ${LLDB_SERVER} gdbserver 0\\.0\\.0\\.0:2345 -- "\\$@"`));
    assert.deepEqual(command.slice(3), ["rustnet-debug", "/src/app/target/rustnet-container/debug/app", "a b", "--x"]);
  });

  it("notice lldb-server listening without connecting to it", () => {
    const table = [
      "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode",
      "   0: 00000000:0929 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1",
    ].join("\n");
    assert.equal(isListening(table, 2345), true);
    assert.equal(isListening(table.replace(" 0A ", " 01 "), 2345), false);
    assert.equal(isListening(table, 2346), false);
    assert.equal(isListening("", 2345), false);
  });

  it("read the published port", () => {
    assert.equal(parsePublishedPort("127.0.0.1:49153\n"), 49153);
    assert.equal(parsePublishedPort("0.0.0.0:32768\n[::]:32768\n"), 32768);
    assert.equal(parsePublishedPort(""), undefined);
  });

  it("have unique, valid names", () => {
    assert.match(debugContainerName(), /^rustnet-debug-[a-z0-9]{10}$/);
    assert.notEqual(debugContainerName(), debugContainerName());
  });
});

describe("debugging images", () => {
  it("are tagged by their base image", () => {
    const a = debugImageTag("sha256:aaa");
    assert.match(a, /^localhost\/rustnet-debug:[0-9a-f]{16}$/);
    assert.equal(debugImageTag("sha256:aaa"), a);
    assert.notEqual(debugImageTag("sha256:bbb"), a);
  });

  it("link lldb-server where debug containers expect it", () => {
    assert.ok(DEBUG_DOCKERFILE.includes(`ln -sf "$server" ${LLDB_SERVER}`));
    assert.ok(DEBUG_DOCKERFILE.includes("ARG BASE=docker.io/library/rust:1\nFROM ${BASE}"));
  });
});

describe("engines", () => {
  it("say whether they are rootless", () => {
    assert.equal(parseRootless("podman", "true\n"), true);
    assert.equal(parseRootless("podman", "false\n"), false);
    assert.equal(parseRootless("docker", '["name=seccomp,profile=builtin","name=rootless","name=cgroupns"]'), true);
    assert.equal(parseRootless("docker", '["name=seccomp,profile=builtin"]'), false);
  });

  it("put container builds in their own target folder", () => {
    assert.equal(containerTargetDir("/src/app/"), "/src/app/target/rustnet-container");
  });
});

// End-to-end check of container debugging with the exact command lines the
// extension uses: derive the debugging image, build the fixture with cargo in
// the container, start lldb-server there, and debug it with the host's lldb
// (CodeLLDB runs the same commands). Needs Docker (or Podman) and lldb:
//
//   RUSTNET_E2E_ENGINE=docker RUSTNET_E2E_IMAGE=docker.io/library/rust:1 npm run test:e2e

import * as assert from "node:assert/strict";
import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { after, before, describe, it } from "node:test";

import { buildArgs, CargoMessageReader, findExecutable } from "../../src/core/cargo";
import {
  containerTargetDir,
  DEBUG_DOCKERFILE,
  DEBUG_PORT,
  debugContainerName,
  debugImageTag,
  isListening,
  lldbServerCommand,
  parsePublishedPort,
  parseRootless,
  rootlessInfoFormat,
  runArgs,
} from "../../src/core/container";
import type { Engine, HostInfo } from "../../src/core/container";
import { containerAttach } from "../../src/core/lldb";
import { containerPathFor, PathMapper } from "../../src/core/paths";
import { capture, captureOk, run } from "../../src/core/proc";

const image = process.env.RUSTNET_E2E_IMAGE;
const engine = (process.env.RUSTNET_E2E_ENGINE ?? "docker") as Engine;
const buildExtra = (process.env.RUSTNET_E2E_BUILD_ARGS ?? "").split(" ").filter((a) => a !== "");
const testDir = path.resolve(__dirname, "..", "..", "..", "test");
const fixture = path.join(testDir, "fixtures", "hello");
const lateListener = path.join(testDir, "e2e", "late_listener.py");

describe("container debugging", { skip: image === undefined ? "set RUSTNET_E2E_IMAGE to run" : false }, () => {
  let project: string;
  let mapper: PathMapper;
  let host: HostInfo;
  let debugTag: string;
  let program: string;
  let formatterDir: string | undefined;
  const containers: string[] = [];

  before(async () => {
    project = fs.mkdtempSync(path.join(os.tmpdir(), "rustnet-e2e-"));
    fs.cpSync(fixture, project, { recursive: true, filter: (src) => !src.includes(`${path.sep}target`) });
    mapper = new PathMapper(
      [{ host: project, container: containerPathFor(project, process.platform) }],
      process.platform,
    );
    const info = await captureOk({ command: engine, args: ["info", "--format", rootlessInfoFormat(engine)] });
    const user = os.userInfo();
    host = { platform: process.platform, uid: user.uid, gid: user.gid, rootless: parseRootless(engine, info) };
  });

  after(async () => {
    for (const name of containers) {
      await capture({ command: engine, args: ["rm", "-f", name] });
    }
    fs.rmSync(project, { recursive: true, force: true });
  });

  it("derives the debugging image", { timeout: 900_000 }, async () => {
    const id = (await captureOk({ command: engine, args: ["image", "inspect", "--format", "{{.Id}}", image!] })).trim();
    debugTag = debugImageTag(id);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rustnet-e2e-image-"));
    fs.writeFileSync(path.join(dir, "Dockerfile"), DEBUG_DOCKERFILE);
    const exit = await run(
      {
        command: engine,
        args: [
          "build",
          "--build-arg",
          `BASE=${image!}`,
          "-t",
          debugTag,
          "-f",
          path.join(dir, "Dockerfile"),
          ...buildExtra,
          dir,
        ],
      },
      { stderr: (d) => process.stderr.write(d) },
    );
    assert.equal(exit.code, 0);

    // Copy Rust's lldb formatters out of the image, as the extension does.
    const sysroot = (
      await captureOk({ command: engine, args: ["run", "--rm", debugTag, "rustc", "--print", "sysroot"] })
    ).trim();
    const created = (await captureOk({ command: engine, args: ["create", debugTag, "sh"] })).trim();
    try {
      formatterDir = path.join(dir, "etc");
      await captureOk({ command: engine, args: ["cp", `${created}:${sysroot}/lib/rustlib/etc`, formatterDir] });
    } finally {
      await capture({ command: engine, args: ["rm", "-f", created] });
    }
    assert.ok(fs.existsSync(path.join(formatterDir, "lldb_lookup.py")));
  });

  it("builds the fixture in the container", { timeout: 600_000 }, async () => {
    const targetDir = containerTargetDir(mapper.toContainer(project)!);
    const args = runArgs(
      {
        image: image!,
        mounts: mapper.mounts,
        workdir: mapper.toContainer(project)!,
        env: { CARGO_TARGET_DIR: targetDir },
        cargoHomeDir: `${targetDir}/cargo-home`,
        command: [
          "cargo",
          ...buildArgs({ kind: "bin", name: "hello" }, { manifestPath: `${mapper.toContainer(project)!}/Cargo.toml` }),
        ],
        interactive: false,
        name: debugContainerName(),
      },
      host,
    );
    const reader = new CargoMessageReader(() => undefined);
    const exit = await run(
      { command: engine, args },
      { stdout: (d) => reader.push(d), stderr: (d) => process.stderr.write(d) },
    );
    reader.end();
    assert.equal(exit.code, 0);
    const executable = findExecutable(reader.result.artifacts, { kind: "bin", name: "hello" });
    assert.ok(executable !== undefined);
    program = mapper.toHost(executable);
    assert.ok(fs.existsSync(program), `${program} is on the host`);
    if (host.platform === "linux") {
      assert.equal(fs.statSync(program).uid, os.userInfo().uid, "build output belongs to the user");
    }
  });

  it("debugs the program with lldb-server, twice (Restart)", { timeout: 300_000 }, async () => {
    const name = debugContainerName();
    containers.push(name);
    const args = runArgs(
      {
        image: debugTag,
        mounts: mapper.mounts,
        workdir: mapper.toContainer(project)!,
        env: {},
        command: lldbServerCommand(mapper.toContainer(program)!, ["one"]),
        interactive: false,
        name,
        publish: [`127.0.0.1::${DEBUG_PORT}`],
        debug: true,
      },
      host,
    );
    const container = cp.spawn(engine, args, { stdio: ["pipe", "pipe", "inherit"] });
    let output = "";
    container.stdout.setEncoding("utf8").on("data", (d: string) => (output += d));
    try {
      for (let attempt = 1; attempt <= 2; attempt++) {
        await waitForListening(name);
        const port = parsePublishedPort(
          await captureOk({ command: engine, args: ["port", name, `${DEBUG_PORT}/tcp`] }),
        );
        assert.ok(port !== undefined);
        const config = containerAttach({
          name: "e2e",
          hostProgram: program,
          port,
          hostPlatform: process.platform,
          sourceMap: mapper.sourceMap(),
          stopOnEntry: false,
          rust: { formatterDir },
        });
        const commands = [
          ...(config.initCommands as string[]),
          ...(config.targetCreateCommands as string[]),
          "breakpoint set --file main.rs --line 4",
          // Runs to the breakpoint: CodeLLDB resumes only through these commands.
          ...(config.processCreateCommands as string[]),
          "frame variable total names",
          "breakpoint delete --force",
          "continue",
        ];
        const lldb = await capture({ command: "lldb", args: ["--batch", ...commands.flatMap((c) => ["-o", c])] });
        assert.match(lldb.stdout, /stop reason = breakpoint/, lldb.stdout + lldb.stderr);
        assert.match(lldb.stdout, /total = 10/, lldb.stdout);
        assert.doesNotMatch(lldb.stdout + lldb.stderr, /error:/, lldb.stdout + lldb.stderr);
        // The toolchain's pretty-printers are loaded: a Vec shows its length.
        assert.match(lldb.stdout, /names = size=2/, lldb.stdout);
        assert.match(lldb.stdout, /exited with status = 0/, lldb.stdout);
        // lldb-server forwards the program's output to the debugger (CodeLLDB's Debug Console)
        // unless it runs in a terminal (the container's, in VS Code).
        assert.match(lldb.stdout + output, /total = 10\s+arg one/);
      }
    } finally {
      await capture({ command: engine, args: ["rm", "-f", name] });
      container.kill();
    }
  });

  // CodeLLDB runs lldb asynchronously; `lldb --batch` above does not.
  it("resumes the program when lldb handles its first stop late", { timeout: 300_000 }, async () => {
    const name = debugContainerName();
    containers.push(name);
    const args = runArgs(
      {
        image: debugTag,
        mounts: mapper.mounts,
        workdir: mapper.toContainer(project)!,
        env: {},
        command: lldbServerCommand(mapper.toContainer(program)!, []),
        interactive: false,
        name,
        publish: [`127.0.0.1::${DEBUG_PORT}`],
        debug: true,
      },
      host,
    );
    const container = cp.spawn(engine, args, { stdio: ["pipe", "ignore", "inherit"] });
    try {
      await waitForListening(name);
      const port = parsePublishedPort(await captureOk({ command: engine, args: ["port", name, `${DEBUG_PORT}/tcp`] }));
      assert.ok(port !== undefined);
      const config = containerAttach({
        name: "e2e",
        hostProgram: program,
        port,
        hostPlatform: process.platform,
        sourceMap: mapper.sourceMap(),
        stopOnEntry: false,
        rust: {},
      });
      const commands = [...(config.targetCreateCommands as string[]), ...(config.processCreateCommands as string[])];
      const lldb = await capture({
        command: "lldb",
        args: ["--batch", "-o", `command script import ${JSON.stringify(lateListener)}`],
        env: { ...process.env, RUSTNET_LLDB_COMMANDS: JSON.stringify(commands) },
      });
      assert.match(lldb.stdout, /^states: stopped running .*exited$/m, lldb.stdout + lldb.stderr);
    } finally {
      await capture({ command: engine, args: ["rm", "-f", name] });
      container.kill();
    }
  });

  async function waitForListening(name: string): Promise<void> {
    for (let i = 0; i < 240; i++) {
      const result = await capture({ command: engine, args: ["exec", name, "cat", "/proc/net/tcp"] });
      if (result.code === 0 && isListening(result.stdout, DEBUG_PORT)) {
        return;
      }
      await new Promise((r) => setTimeout(r, 250));
    }
    assert.fail("lldb-server did not start");
  }
});

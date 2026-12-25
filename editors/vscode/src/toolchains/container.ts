// Rust in a container, run with Docker or Podman.

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import * as vscode from "vscode";

import { buildArgs, CargoMessageReader, findExecutable, parseMetadata, profileArgs } from "../core/cargo";
import type { CargoMetadata } from "../core/cargo";
import {
  CARGO_HOME_VOLUME,
  containerTargetDir,
  DEBUG_DOCKERFILE,
  DEBUG_PORT,
  debugContainerName,
  debugImageTag,
  isListening,
  LABEL,
  lldbServerCommand,
  parsePublishedPort,
  parseRootless,
  rootlessInfoFormat,
  runArgs,
} from "../core/container";
import type { HostInfo, RunOptions } from "../core/container";
import { containerAttach } from "../core/lldb";
import type { RustSupport } from "../core/lldb";
import { containerPathFor, mountRoot, PathMapper } from "../core/paths";
import { capture, captureOk, ProcessFailedError, run, SpawnError } from "../core/proc";
import { describeRunArgs } from "../core/redact";
import type { Services } from "../services";
import { UserError } from "../services";
import * as settings from "../settings";
import type { ContainerSettings } from "../settings";
import { runTaskToCompletion } from "../taskRunner";
import type { BuildOutcome, BuildRequest, DebugLaunch, LaunchRequest, TaskRequest, Toolchain } from "./toolchain";

/** Per-session caches, keyed by engine executable (and image). */
const hostInfos = new Map<string, Promise<HostInfo>>();
const debugImages = new Map<string, Promise<{ tag: string; rust: RustSupport }>>();

/** Clears the per-session caches (after the user removes rustnet's images and volumes). */
export function forgetContainerState(): void {
  hostInfos.clear();
  debugImages.clear();
}

export class ContainerToolchain implements Toolchain {
  readonly kind = "container";
  readonly label: string;

  private constructor(
    private readonly services: Services,
    private readonly scope: vscode.WorkspaceFolder | undefined,
    private readonly settings: ContainerSettings,
    private readonly host: HostInfo,
    private readonly mapper: PathMapper,
  ) {
    const engineName = settings.engine === "podman" ? "Podman" : "Docker";
    this.label = `${engineName}: ${shortImageName(settings.image)}`;
  }

  /** Checks the engine, pulls the image if needed, and mounts the project's folder. */
  static async create(
    services: Services,
    scope: vscode.WorkspaceFolder | undefined,
    manifest: string,
  ): Promise<ContainerToolchain> {
    const config = settings.containerSettings(scope);
    const host = await hostInfo(config);
    const mapper = mapperFor(scope, manifest);
    const toolchain = new ContainerToolchain(services, scope, config, host, mapper);
    await toolchain.ensureImage(config.image);
    services.output.info(
      `Using ${config.enginePath} with ${config.image}; ${mapper.mounts[0]?.host} is mounted at ${mapper.mounts[0]?.container}`,
    );
    return toolchain;
  }

  private engine(): string {
    return this.settings.enginePath;
  }

  private containerPath(hostPath: string): string {
    const mapped = this.mapper.toContainer(hostPath);
    if (mapped === undefined) {
      throw new UserError(
        `${hostPath} is outside the folder rustnet mounts in the container (${this.mapper.mounts[0]?.host}). ` +
          "Open the folder that holds it, or mount it with rustnet.container.runArgs.",
      );
    }
    return mapped;
  }

  /** The `run` arguments for cargo (or another command) against the project. */
  private cargoRun(
    manifest: string,
    command: readonly string[],
    options: Pick<RunOptions, "interactive" | "name"> & { image?: string; workdir?: string },
  ): string[] {
    return cargoRunArgs(this.settings, this.host, this.mapper, manifest, command, options);
  }

  async metadata(manifest: string, token: vscode.CancellationToken): Promise<CargoMetadata> {
    const name = debugContainerName().replace("debug", "metadata");
    const args = this.cargoRun(
      manifest,
      ["cargo", "metadata", "--no-deps", "--format-version", "1", "--manifest-path", this.containerPath(manifest)],
      { interactive: false, name },
    );
    const subscription = token.onCancellationRequested(() => void this.kill(name));
    try {
      const raw = parseMetadata(await captureOk({ command: this.engine(), args }, token));
      const host = (p: string) => this.mapper.toHost(p);
      return {
        workspaceRoot: host(raw.workspaceRoot),
        targetDirectory: host(raw.targetDirectory),
        packages: raw.packages.map((p) => ({
          ...p,
          manifestPath: host(p.manifestPath),
          targets: p.targets.map((t) => ({ ...t, srcPath: host(t.srcPath) })),
        })),
      };
    } finally {
      subscription.dispose();
    }
  }

  async build(request: BuildRequest): Promise<BuildOutcome> {
    const reader = new CargoMessageReader(request.write);
    const cargo = buildArgs(request.selector, {
      manifestPath: this.containerPath(request.manifest),
      configuration: request.configuration,
      extra: request.cargoArgs,
    });
    const name = debugContainerName().replace("debug", "build");
    const args = this.cargoRun(request.manifest, ["cargo", ...cargo], { interactive: false, name });
    request.write(`> ${this.settings.engine} … cargo ${cargo.join(" ")}\r\n`);
    const exit = await run(
      { command: this.engine(), args },
      {
        stdout: (d) => reader.push(d),
        stderr: request.write,
        token: request.token,
        onCancel: () => void this.kill(name),
      },
    );
    reader.end();
    const executable = exit.code === 0 ? findExecutable(reader.result.artifacts, request.selector) : undefined;
    return {
      exit,
      result: reader.result,
      executable: executable === undefined ? undefined : this.mapper.toHost(executable),
      resolveDiagnosticPath: (file) =>
        file.startsWith("/") ? this.mapper.toHost(file) : path.resolve(request.workspaceRoot, file),
    };
  }

  async launch(request: LaunchRequest): Promise<DebugLaunch> {
    if (request.noDebug) {
      this.runWithoutDebugger(request);
      return { config: undefined, dispose: () => Promise.resolve() };
    }
    const image = await this.ensureDebugImage();
    const name = debugContainerName();
    const program = this.containerPath(request.program);
    const args = runArgs(
      {
        image: image.tag,
        mounts: this.mapper.mounts,
        workdir: this.containerPath(request.cwd),
        env: { ...this.settings.env, ...request.env },
        command: lldbServerCommand(program, request.args),
        interactive: true,
        name,
        publish: [`127.0.0.1::${DEBUG_PORT}`],
        debug: true,
        extraArgs: this.settings.runArgs,
      },
      this.host,
    );
    this.services.output.info(`Starting debug container: ${this.engine()} ${describeRunArgs(args)}`);
    const terminal = vscode.window.createTerminal({
      name: `rustnet: ${request.name}`,
      shellPath: this.engine(),
      shellArgs: args,
      cwd: this.mapper.mounts[0]?.host,
      iconPath: new vscode.ThemeIcon("debug"),
      isTransient: true,
    });
    terminal.show(true);
    const dispose = async () => {
      await this.kill(name, true);
    };
    try {
      await this.waitForLldbServer(name, terminal, request.token);
      const port = parsePublishedPort(
        await captureOk({ command: this.engine(), args: ["port", name, `${DEBUG_PORT}/tcp`] }),
      );
      if (port === undefined) {
        throw new UserError(`Could not find the port ${this.settings.engine} published for lldb-server.`);
      }
      return {
        config: containerAttach({
          name: request.name,
          hostProgram: request.program,
          port,
          hostPlatform: process.platform,
          sourceMap: this.mapper.sourceMap(),
          stopOnEntry: request.stopOnEntry,
          rust: image.rust,
        }),
        dispose,
      };
    } catch (e) {
      await dispose();
      throw e;
    }
  }

  /** Runs the program in a container in a terminal (Run Without Debugging). */
  private runWithoutDebugger(request: LaunchRequest): void {
    const args = runArgs(
      {
        image: this.settings.image,
        mounts: this.mapper.mounts,
        workdir: this.containerPath(request.cwd),
        env: { ...this.settings.env, ...request.env },
        command: [this.containerPath(request.program), ...request.args],
        interactive: true,
        extraArgs: this.settings.runArgs,
      },
      this.host,
    );
    const terminal = vscode.window.createTerminal({
      name: `rustnet: ${request.name}`,
      shellPath: this.engine(),
      shellArgs: args,
      cwd: this.mapper.mounts[0]?.host,
      iconPath: new vscode.ThemeIcon("play"),
    });
    terminal.show();
  }

  private async waitForLldbServer(
    name: string,
    terminal: vscode.Terminal,
    token: vscode.CancellationToken,
  ): Promise<void> {
    const deadline = Date.now() + 60_000;
    while (Date.now() < deadline) {
      if (token.isCancellationRequested) {
        throw new UserError("Debugging was cancelled.");
      }
      if (terminal.exitStatus !== undefined) {
        throw new UserError("The debug container stopped before lldb-server started. See its terminal for why.");
      }
      const result = await capture({ command: this.engine(), args: ["exec", name, "cat", "/proc/net/tcp"] });
      if (result.code === 0 && isListening(result.stdout, DEBUG_PORT)) {
        return;
      }
      await delay(250);
    }
    throw new UserError("lldb-server did not start in the debug container within a minute. See its terminal.");
  }

  /** Pulls the image (in a terminal, so the progress shows) if the engine doesn't have it. */
  private async ensureImage(image: string): Promise<string> {
    const inspect = () => capture({ command: this.engine(), args: ["image", "inspect", "--format", "{{.Id}}", image] });
    let result = await inspect();
    if (result.code !== 0) {
      const exit = await runTaskToCompletion(
        new vscode.Task(
          { type: "rustnet", command: `pull ${image}` },
          this.scope ?? vscode.TaskScope.Workspace,
          `pull ${shortImageName(image)}`,
          "rustnet",
          new vscode.ProcessExecution(this.engine(), ["pull", image]),
        ),
      );
      result = await inspect();
      if (exit !== 0 || result.code !== 0) {
        throw new UserError(`Could not pull ${image}. See the terminal for why, or change rustnet.container.image.`, [
          openSetting("rustnet.container.image"),
        ]);
      }
    }
    return result.stdout.trim();
  }

  /** The debugging image (the configured image plus lldb-server), built on first use. */
  private ensureDebugImage(): Promise<{ tag: string; rust: RustSupport }> {
    const key = `${this.engine()}\0${this.settings.image}`;
    let image = debugImages.get(key);
    if (image === undefined) {
      image = this.buildDebugImage();
      debugImages.set(key, image);
      image.catch(() => debugImages.delete(key));
    }
    return image;
  }

  private async buildDebugImage(): Promise<{ tag: string; rust: RustSupport }> {
    const baseId = await this.ensureImage(this.settings.image);
    const tag = debugImageTag(baseId);
    const exists = await capture({ command: this.engine(), args: ["image", "inspect", "--format", "{{.Id}}", tag] });
    if (exists.code !== 0) {
      const dir = vscode.Uri.joinPath(this.services.storage, "debug-image").fsPath;
      await fs.promises.mkdir(dir, { recursive: true });
      const dockerfile = path.join(dir, "Dockerfile");
      await fs.promises.writeFile(dockerfile, DEBUG_DOCKERFILE);
      const buildArgs = [
        "build",
        "--label",
        LABEL,
        "--build-arg",
        `BASE=${this.settings.image}`,
        "-t",
        tag,
        "-f",
        dockerfile,
        ...this.settings.buildArgs,
        dir,
      ];
      this.services.output.info(`Building the debugging image: ${this.engine()} ${buildArgs.join(" ")}`);
      const exit = await runTaskToCompletion(
        new vscode.Task(
          { type: "rustnet", command: "build debug image" },
          this.scope ?? vscode.TaskScope.Workspace,
          `add lldb-server to ${shortImageName(this.settings.image)}`,
          "rustnet",
          new vscode.ProcessExecution(this.engine(), buildArgs),
        ),
      );
      if (exit !== 0) {
        throw new UserError(
          `Could not add lldb-server to ${this.settings.image} for debugging. See the terminal for why. ` +
            "An image with lldb-server (or a package manager that can install lldb) is needed.",
          [openSetting("rustnet.container.image"), openSetting("rustnet.container.buildArgs")],
        );
      }
    }
    return { tag, rust: await this.copyFormatters(tag) };
  }

  /**
   * Copies the toolchain's lldb pretty-printers (`lib/rustlib/etc`) out of
   * the image, since the debugger that loads them runs on the host.
   */
  private async copyFormatters(tag: string): Promise<RustSupport> {
    const dest = vscode.Uri.joinPath(this.services.storage, "formatters", tag.replace(/[^A-Za-z0-9._-]/g, "_")).fsPath;
    const etc = path.join(dest, "etc");
    if (fs.existsSync(path.join(etc, "lldb_lookup.py"))) {
      return { formatterDir: etc };
    }
    if (fs.existsSync(path.join(dest, "none"))) {
      return {};
    }
    try {
      const sysroot = (
        await captureOk({
          command: this.engine(),
          args: ["run", "--rm", "--label", LABEL, tag, "rustc", "--print", "sysroot"],
        })
      ).trim();
      const id = (await captureOk({ command: this.engine(), args: ["create", "--label", LABEL, tag, "sh"] })).trim();
      const staging = await fs.promises.mkdtemp(path.join(os.tmpdir(), "rustnet-formatters-"));
      try {
        await captureOk({
          command: this.engine(),
          args: ["cp", `${id}:${sysroot}/lib/rustlib/etc`, path.join(staging, "etc")],
        });
        await fs.promises.mkdir(dest, { recursive: true });
        await fs.promises.rm(etc, { recursive: true, force: true });
        await fs.promises.cp(path.join(staging, "etc"), etc, { recursive: true });
      } finally {
        await capture({ command: this.engine(), args: ["rm", "-f", id] });
        await fs.promises.rm(staging, { recursive: true, force: true });
      }
      if (fs.existsSync(path.join(etc, "lldb_lookup.py"))) {
        return { formatterDir: etc };
      }
    } catch (e) {
      this.services.output.warn(`Could not copy Rust's lldb formatters out of ${tag}: ${String(e)}`);
      return {};
    }
    await fs.promises.mkdir(dest, { recursive: true });
    await fs.promises.writeFile(path.join(dest, "none"), "");
    return {};
  }

  private async kill(name: string, remove = false): Promise<void> {
    try {
      await capture({ command: this.engine(), args: remove ? ["rm", "-f", name] : ["kill", name] });
    } catch {
      // The engine went away; nothing to clean up.
    }
  }
}

/** The `run` arguments for cargo (or another command) against a project. */
function cargoRunArgs(
  config: ContainerSettings,
  host: HostInfo,
  mapper: PathMapper,
  manifest: string,
  command: readonly string[],
  options: Pick<RunOptions, "interactive" | "name"> & {
    image?: string;
    workdir?: string;
    /** Whether this container runs the user's program (and so gets rustnet.container.runArgs). */
    runsProgram?: boolean;
  },
): string[] {
  const toContainer = (hostPath: string) => {
    const mapped = mapper.toContainer(hostPath);
    if (mapped === undefined) {
      throw new UserError(
        `${hostPath} is outside the folder rustnet mounts in the container (${mapper.mounts[0]?.host}). ` +
          "Open the folder that holds it, or mount it with rustnet.container.runArgs.",
      );
    }
    return mapped;
  };
  const targetDir = containerTargetDir(toContainer(findCargoWorkspaceRoot(manifest) ?? path.dirname(manifest)));
  return runArgs(
    {
      image: options.image ?? config.image,
      mounts: mapper.mounts,
      workdir: options.workdir ?? toContainer(path.dirname(manifest)),
      env: { ...config.env, CARGO_TARGET_DIR: targetDir },
      cargoHomeDir: `${targetDir}/cargo-home`,
      rustupHomeDir: hasToolchainFile(manifest) ? `${targetDir}/rustup-home` : undefined,
      command,
      interactive: options.interactive,
      name: options.name,
      // Published ports, names and the like belong to the program's container only: a build
      // running next to a live debug session must not claim the same port.
      extraArgs: options.runsProgram === true ? config.runArgs : [],
    },
    host,
  );
}

/** The folder mounted for a project, and how its paths map into the container. */
function mapperFor(scope: vscode.WorkspaceFolder | undefined, manifest: string): PathMapper {
  const manifestDir = path.dirname(manifest);
  const folder = scope?.uri.fsPath;
  const base = folder !== undefined && isWithin(folder, manifestDir) ? folder : manifestDir;
  const root = mountRoot(base, findCargoWorkspaceRoot(manifest));
  return new PathMapper([{ host: root, container: containerPathFor(root, process.platform) }], process.platform);
}

/**
 * The process of a `rustnet` task in the container: `cargo <command>` in an
 * interactive container (the engine pulls the image itself, in the terminal).
 */
export async function containerTaskProcess(
  scope: vscode.WorkspaceFolder | undefined,
  request: TaskRequest,
): Promise<{ command: string; args: string[]; cwd: string }> {
  const config = settings.containerSettings(scope);
  const host = await hostInfo(config);
  const mapper = mapperFor(scope, request.manifest);
  const manifest = mapper.toContainer(request.manifest);
  if (manifest === undefined) {
    throw new UserError(`${request.manifest} is outside the folder rustnet mounts in the container.`);
  }
  const profile = profileArgs(request.configuration);
  const appArgs = request.args.length > 0 ? ["--", ...request.args] : [];
  let cargo: string[];
  switch (request.command) {
    case "run":
      cargo = ["run", "--manifest-path", manifest, ...(request.bin === undefined ? [] : ["--bin", request.bin])];
      cargo.push(...profile, ...appArgs);
      break;
    case "test":
      cargo = ["test", "--manifest-path", manifest, ...profile, ...appArgs];
      break;
    case "build":
    case "clean":
      cargo = [request.command, "--manifest-path", manifest, ...profile, ...request.args];
      break;
  }
  return {
    command: config.enginePath,
    args: cargoRunArgs(config, host, mapper, request.manifest, ["cargo", ...cargo], {
      interactive: true,
      runsProgram: request.command === "run",
    }),
    cwd: path.dirname(request.manifest),
  };
}

/** Checks that the engine runs and whether it is rootless. */
async function hostInfo(config: ContainerSettings): Promise<HostInfo> {
  let info = hostInfos.get(config.enginePath);
  if (info === undefined) {
    info = (async () => {
      const engineName = config.engine === "podman" ? "Podman" : "Docker";
      let output: string;
      try {
        output = await captureOk({
          command: config.enginePath,
          args: ["info", "--format", rootlessInfoFormat(config.engine)],
        });
      } catch (e) {
        const useCli = {
          title: "Use the rustnet CLI",
          run: () => settings.setToolchainKind("cli"),
        };
        if (e instanceof SpawnError) {
          throw new UserError(
            `${engineName} was not found (${config.enginePath}). Install it, set rustnet.container.enginePath, ` +
              "or build with the rustnet CLI instead.",
            [openSetting("rustnet.container.enginePath"), useCli],
          );
        }
        if (e instanceof ProcessFailedError) {
          throw new UserError(`${engineName} is not running or not reachable:\n${e.message}`, [useCli]);
        }
        throw e;
      }
      const user = os.userInfo();
      return {
        platform: process.platform,
        uid: user.uid >= 0 ? user.uid : undefined,
        gid: user.gid >= 0 ? user.gid : undefined,
        rootless: parseRootless(config.engine, output),
      };
    })();
    hostInfos.set(config.enginePath, info);
    info.catch(() => hostInfos.delete(config.enginePath));
  }
  return info;
}

/**
 * Whether a `rust-toolchain(.toml)` pins the toolchain for the project (in
 * its folder or any above it), which rustup then installs.
 */
function hasToolchainFile(manifest: string): boolean {
  for (let dir = path.dirname(manifest); ; dir = path.dirname(dir)) {
    if (fs.existsSync(path.join(dir, "rust-toolchain.toml")) || fs.existsSync(path.join(dir, "rust-toolchain"))) {
      return true;
    }
    if (path.dirname(dir) === dir) {
      return false;
    }
  }
}

/** The nearest folder above the manifest whose Cargo.toml declares `[workspace]`. */
export function findCargoWorkspaceRoot(manifest: string): string | undefined {
  let dir = path.dirname(manifest);
  for (;;) {
    try {
      const text = fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8");
      if (/^\s*\[workspace\]/m.test(text)) {
        return dir;
      }
    } catch {
      // No manifest here.
    }
    const parent = path.dirname(dir);
    if (parent === dir) {
      return undefined;
    }
    dir = parent;
  }
}

function isWithin(folder: string, target: string): boolean {
  const relative = path.relative(folder, target);
  return relative === "" || (!relative.startsWith(`..${path.sep}`) && relative !== ".." && !path.isAbsolute(relative));
}

/** `docker.io/library/rust:1` → `rust:1`. */
export function shortImageName(image: string): string {
  return image.replace(/^docker\.io\/(library\/)?/, "");
}

function openSetting(setting: string) {
  return {
    title: `Open ${setting}`,
    run: () => vscode.commands.executeCommand("workbench.action.openSettings", setting),
  };
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Removes rustnet's debug containers, debugging images and the cargo cache volume. */
export async function cleanContainerState(
  services: Services,
  scope: vscode.WorkspaceFolder | undefined,
): Promise<string[]> {
  const config = settings.containerSettings(scope);
  const engine = config.enginePath;
  const removed: string[] = [];
  const list = async (args: string[]) =>
    (await captureOk({ command: engine, args }))
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l !== "");
  const containers = await list(["ps", "-a", "-q", "--filter", `label=${LABEL}`]);
  if (containers.length > 0) {
    await captureOk({ command: engine, args: ["rm", "-f", ...containers] });
    removed.push(`${containers.length} container(s)`);
  }
  const images = await list(["images", "-q", "--filter", `label=${LABEL}`]);
  const unique = [...new Set(images)];
  if (unique.length > 0) {
    await captureOk({ command: engine, args: ["rmi", "-f", ...unique] });
    removed.push(`${unique.length} debugging image(s)`);
  }
  if ((await capture({ command: engine, args: ["volume", "inspect", CARGO_HOME_VOLUME] })).code === 0) {
    await captureOk({ command: engine, args: ["volume", "rm", CARGO_HOME_VOLUME] });
    removed.push(`the ${CARGO_HOME_VOLUME} volume`);
  }
  await fs.promises.rm(vscode.Uri.joinPath(services.storage, "formatters").fsPath, { recursive: true, force: true });
  forgetContainerState();
  return removed;
}

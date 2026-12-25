// The `rustnet` debug type: builds the target with the selected toolchain,
// then hands the session to CodeLLDB.

import * as fs from "node:fs";
import * as path from "node:path";

import * as vscode from "vscode";

import { buildForDebug } from "./build";
import { debuggableTargets, describeTarget } from "./core/cargo";
import { CODELLDB_TYPE, mergeUserAttributes } from "./core/lldb";
import { describeConfiguration } from "./core/redact";
import { chooseTarget, resolveProject } from "./projects";
import type { Services } from "./services";
import { reportError } from "./services";
import * as settings from "./settings";
import { createToolchain, resolveKind } from "./toolchains";
import { CliToolchain } from "./toolchains/cli";
import type { DebugLaunch } from "./toolchains/toolchain";

export const DEBUG_TYPE = "rustnet";

/** The attribute on the CodeLLDB configuration that ties it to rustnet's cleanup. */
const SESSION_KEY = "rustnetSession";

/** How long after a CodeLLDB session ends rustnet waits (for a Restart) before cleaning up. */
const CLEANUP_DELAY_MS = 5_000;

/** A `rustnet` launch configuration, after VS Code substituted its variables. */
interface RustnetConfiguration extends vscode.DebugConfiguration {
  project?: string;
  bin?: string;
  example?: string;
  test?: string;
  lib?: boolean;
  package?: string;
  args?: unknown;
  env?: unknown;
  cwd?: string;
  configuration?: string;
  cargoArgs?: unknown;
  toolchain?: string;
  stopOnEntry?: boolean;
  noDebug?: boolean;
  lldb?: unknown;
}

interface LiveSession {
  readonly launch: DebugLaunch;
  timer: ReturnType<typeof setTimeout> | undefined;
}

export class DebugSessions implements vscode.Disposable {
  private readonly sessions = new Map<string, LiveSession>();
  private next = 0;

  /** Remembers a prepared launch; returns the id to put on its CodeLLDB configuration. */
  add(launch: DebugLaunch): string {
    const id = `${Date.now().toString(36)}-${(this.next++).toString(36)}`;
    this.sessions.set(id, { launch, timer: undefined });
    return id;
  }

  /** A CodeLLDB adapter started for the session (also after a Restart): keep its resources. */
  started(id: string): boolean {
    const session = this.sessions.get(id);
    if (session === undefined) {
      return false;
    }
    clearTimeout(session.timer);
    session.timer = undefined;
    return true;
  }

  /** The adapter exited: clean up unless a Restart starts it again soon. */
  ended(id: string): void {
    const session = this.sessions.get(id);
    if (session !== undefined) {
      clearTimeout(session.timer);
      session.timer = setTimeout(() => void this.remove(id), CLEANUP_DELAY_MS);
    }
  }

  async remove(id: string): Promise<void> {
    const session = this.sessions.get(id);
    if (session !== undefined) {
      this.sessions.delete(id);
      clearTimeout(session.timer);
      await session.launch.dispose();
    }
  }

  dispose(): void {
    void this.disposeAll();
  }

  async disposeAll(): Promise<void> {
    await Promise.all([...this.sessions.keys()].map((id) => this.remove(id)));
  }
}

export class RustnetDebugProvider implements vscode.DebugConfigurationProvider {
  constructor(
    private readonly services: Services,
    private readonly sessions: DebugSessions,
  ) {}

  provideDebugConfigurations(folder: vscode.WorkspaceFolder | undefined): vscode.DebugConfiguration[] {
    return [
      {
        type: DEBUG_TYPE,
        request: "launch",
        name: "rustnet: Debug",
        project: folder === undefined ? undefined : "${workspaceFolder}",
      },
    ];
  }

  /** F5 without a launch.json: debug the project around the active Rust file. */
  resolveDebugConfiguration(
    _folder: vscode.WorkspaceFolder | undefined,
    config: vscode.DebugConfiguration,
  ): vscode.DebugConfiguration {
    if (config.type === undefined && config.request === undefined && config.name === undefined) {
      return { type: DEBUG_TYPE, request: "launch", name: "rustnet: Debug" };
    }
    return config;
  }

  async resolveDebugConfigurationWithSubstitutedVariables(
    folder: vscode.WorkspaceFolder | undefined,
    config: RustnetConfiguration,
    token: vscode.CancellationToken,
  ): Promise<vscode.DebugConfiguration | undefined> {
    try {
      await startSession(this.services, this.sessions, folder, config, token);
    } catch (e) {
      // Not awaited: it lasts until the user closes the notification, and VS Code would show the
      // session as starting until then.
      void reportError(this.services, e);
    }
    // The CodeLLDB session (if any) has been started; this one is not needed.
    return undefined;
  }
}

/** Builds, prepares and starts a CodeLLDB session for a rustnet configuration. */
export async function startSession(
  services: Services,
  sessions: DebugSessions,
  folder: vscode.WorkspaceFolder | undefined,
  config: RustnetConfiguration,
  token: vscode.CancellationToken,
): Promise<void> {
  const project = await resolveProject(folder, config.project);
  const scope = project.scope ?? folder;
  const kind = resolveKind(config.toolchain, scope);
  const projectDir = path.dirname(project.manifest);
  const toolchain = await createToolchain(kind, services, scope, project.manifest, projectDir);
  const metadata = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: "rustnet: reading the project" },
    () => toolchain.metadata(project.manifest, token),
  );
  const selector = await chooseTarget(metadata, project.manifest, {
    bin: config.bin,
    example: config.example,
    test: config.test,
    lib: config.lib,
    package: config.package,
  });
  const program = await buildForDebug(services, toolchain, {
    scope,
    manifest: project.manifest,
    workspaceRoot: metadata.workspaceRoot,
    selector,
    configuration: config.configuration ?? settings.configuration(scope),
    cargoArgs: strings(config.cargoArgs, "cargoArgs"),
    token,
  });
  const noDebug = config.noDebug === true;
  const name = config.name || `rustnet: ${describeTarget(selector)}`;
  const launch = await toolchain.launch({
    name,
    program,
    args: strings(config.args, "args"),
    cwd: config.cwd !== undefined && config.cwd !== "" ? path.resolve(projectDir, config.cwd) : projectDir,
    env: stringRecord(config.env, "env"),
    stopOnEntry: config.stopOnEntry === true,
    noDebug,
    token,
  });
  if (launch.config === undefined) {
    await launch.dispose();
    return;
  }
  const id = sessions.add(launch);
  const lldb = {
    ...mergeUserAttributes(launch.config, isRecord(config.lldb) ? config.lldb : undefined),
    [SESSION_KEY]: id,
  };
  services.output.info(`Starting CodeLLDB: ${describeConfiguration(lldb)}`);
  let started = false;
  try {
    started = await vscode.debug.startDebugging(scope, lldb, { noDebug });
    if (!started) {
      // CodeLLDB reports why in its own notification and output, if it was not the user who cancelled.
      services.output.warn(
        "CodeLLDB did not start the session. Before its first session it downloads its debugger from GitHub; " +
          "if that failed, check the connection and start debugging again. The LLDB output has the details.",
      );
    }
  } finally {
    if (!started) {
      await sessions.remove(id);
    }
  }
}

/** Tracks the CodeLLDB sessions rustnet started, to clean up after them. */
export class LldbSessionTracker implements vscode.DebugAdapterTrackerFactory {
  constructor(private readonly sessions: DebugSessions) {}

  createDebugAdapterTracker(session: vscode.DebugSession): vscode.DebugAdapterTracker | undefined {
    const id: unknown = session.configuration[SESSION_KEY];
    if (typeof id !== "string" || !this.sessions.started(id)) {
      return undefined;
    }
    return {
      onExit: () => this.sessions.ended(id),
      onError: () => this.sessions.ended(id),
    };
  }
}

/**
 * Dynamic configurations (the "rustnet..." entry of the Run and Debug list):
 * one per debuggable target of the folder's project when the CLI's Rust is
 * at hand, else a generic one that asks what to debug.
 */
export class DynamicConfigurations implements vscode.DebugConfigurationProvider {
  constructor(private readonly services: Services) {}

  async provideDebugConfigurations(
    folder: vscode.WorkspaceFolder | undefined,
    token?: vscode.CancellationToken,
  ): Promise<vscode.DebugConfiguration[]> {
    if (folder === undefined) {
      return [];
    }
    const manifest = path.join(folder.uri.fsPath, "Cargo.toml");
    const generic: vscode.DebugConfiguration[] = [
      { type: DEBUG_TYPE, request: "launch", name: "rustnet: Debug", project: "${workspaceFolder}" },
    ];
    if (settings.toolchainKind(folder) !== "cli" || !fs.existsSync(manifest)) {
      return generic;
    }
    try {
      const toolchain = await CliToolchain.create(this.services, folder, folder.uri.fsPath, { prompt: false });
      const metadata = await toolchain.metadata(manifest, token ?? new vscode.CancellationTokenSource().token);
      const targets = debuggableTargets(metadata);
      return targets.length === 0
        ? generic
        : targets.map((target) => ({
            type: DEBUG_TYPE,
            request: "launch",
            name: `rustnet: ${describeTarget(target)}`,
            project: "${workspaceFolder}",
            ...(target.kind === "lib" ? { lib: true } : { [target.kind]: target.name }),
            ...(target.package === undefined ? {} : { package: target.package }),
          }));
    } catch (e) {
      this.services.output.warn(`Could not list debug targets: ${e instanceof Error ? e.message : String(e)}`);
      return generic;
    }
  }
}

/** The CodeLLDB type, for registering the tracker. */
export const LLDB_TYPE = CODELLDB_TYPE;

function strings(value: unknown, name: string): string[] {
  if (value === undefined) {
    return [];
  }
  if (!Array.isArray(value) || value.some((v) => typeof v !== "string")) {
    throw new Error(`"${name}" must be an array of strings`);
  }
  return value as string[];
}

function stringRecord(value: unknown, name: string): Record<string, string> {
  if (value === undefined) {
    return {};
  }
  if (!isRecord(value) || Object.values(value).some((v) => typeof v !== "string")) {
    throw new Error(`"${name}" must be an object of strings`);
  }
  return value as Record<string, string>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

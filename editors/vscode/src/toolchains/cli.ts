// The rustnet CLI's Rust: the user's own install, or the CLI's private copy.

import * as fs from "node:fs";
import * as path from "node:path";

import * as vscode from "vscode";

import { buildArgs, cliConfigurationArgs, CargoMessageReader, findExecutable, parseMetadata } from "../core/cargo";
import type { CargoMetadata } from "../core/cargo";
import { localLaunch, stdSourceMap } from "../core/lldb";
import type { RustSupport } from "../core/lldb";
import { capture, captureOk, run, SpawnError } from "../core/proc";
import { locateCli, NotRustnetCliError, parseSdkEnv, toolchainEnv } from "../core/sdk";
import type { SdkEnv } from "../core/sdk";
import type { Services } from "../services";
import { Cancelled, UserError } from "../services";
import * as settings from "../settings";
import { runTaskToCompletion } from "../taskRunner";
import type { BuildOutcome, BuildRequest, DebugLaunch, LaunchRequest, TaskRequest, Toolchain } from "./toolchain";

const INSTALL_COMMAND = "npm install -g @rustnet/cli";

export class CliToolchain implements Toolchain {
  readonly kind = "cli";
  readonly label: string;

  private constructor(private readonly sdk: SdkEnv) {
    const source = sdk.source === "private" ? "rustnet's Rust" : "Rust";
    this.label = `rustnet CLI (${source}${sdk.release === null ? "" : ` ${sdk.release}`})`;
  }

  /**
   * Finds the CLI and its toolchain from `cwd` (so a `rust-toolchain.toml`
   * there counts). Offers to install the CLI's private Rust when the machine
   * has none.
   */
  static async create(
    services: Services,
    scope: vscode.WorkspaceFolder | undefined,
    cwd: string,
    options: { prompt: boolean } = { prompt: true },
  ): Promise<CliToolchain> {
    const cli = findCli(scope);
    let sdk = await readSdkEnv(services, cli, cwd);
    if (!sdk.installed) {
      if (!options.prompt) {
        throw new Cancelled();
      }
      const install = "Install Rust";
      const choice = await vscode.window.showInformationMessage(
        "The rustnet CLI found no Rust on this machine. Install a private copy for rustnet? (about 100 MB, " +
          "changes nothing else; `npm uninstall -g @rustnet/cli` removes it)",
        { modal: true },
        install,
      );
      if (choice !== install) {
        throw new Cancelled();
      }
      await installSdk(scope, cli);
      sdk = await readSdkEnv(services, cli, cwd);
      if (!sdk.installed) {
        throw new UserError("Rust is still missing after `rustnet sdk install`. See the terminal for what went wrong.");
      }
    }
    services.output.info(`Using ${cli} with cargo ${sdk.cargo} (${sdk.source})`);
    return new CliToolchain(sdk);
  }

  private env(): NodeJS.ProcessEnv {
    return toolchainEnv(this.sdk, process.env, process.platform);
  }

  async metadata(manifest: string, token: vscode.CancellationToken): Promise<CargoMetadata> {
    const stdout = await captureOk(
      {
        command: this.sdk.cargo,
        args: ["metadata", "--no-deps", "--format-version", "1", "--manifest-path", manifest],
        cwd: path.dirname(manifest),
        env: this.env(),
      },
      token,
    );
    return parseMetadata(stdout);
  }

  async build(request: BuildRequest): Promise<BuildOutcome> {
    const reader = new CargoMessageReader(request.write);
    const args = buildArgs(request.selector, {
      manifestPath: request.manifest,
      configuration: request.configuration,
      extra: request.cargoArgs,
    });
    request.write(`> cargo ${args.join(" ")}\r\n`);
    const exit = await run(
      { command: this.sdk.cargo, args, cwd: path.dirname(request.manifest), env: this.env() },
      { stdout: (d) => reader.push(d), stderr: request.write, token: request.token },
    );
    reader.end();
    return {
      exit,
      result: reader.result,
      executable: exit.code === 0 ? findExecutable(reader.result.artifacts, request.selector) : undefined,
      resolveDiagnosticPath: (file) => path.resolve(request.workspaceRoot, file),
    };
  }

  launch(request: LaunchRequest): Promise<DebugLaunch> {
    return Promise.resolve({
      config: localLaunch({
        name: request.name,
        program: request.program,
        args: request.args,
        cwd: request.cwd,
        env: request.env,
        stopOnEntry: request.stopOnEntry,
        rust: this.rustSupport(),
      }),
      dispose: () => Promise.resolve(),
    });
  }

  private rustSupport(): RustSupport {
    if (this.sdk.sysroot === null) {
      return {};
    }
    const etc = path.join(this.sdk.sysroot, "lib", "rustlib", "etc");
    const src = path.join(this.sdk.sysroot, "lib", "rustlib", "src", "rust");
    return {
      formatterDir: fs.existsSync(path.join(etc, "lldb_lookup.py")) ? etc : undefined,
      stdSourceMap: stdSourceMap(this.sdk.commitHash, fs.existsSync(src) ? src : undefined),
    };
  }
}

function findCli(scope: vscode.WorkspaceFolder | undefined): string {
  const cli = locateCli({
    configured: settings.cliPath(scope),
    env: process.env,
    platform: process.platform,
    arch: process.arch,
  });
  if (cli === undefined) {
    throw new UserError(
      `The rustnet CLI was not found on PATH. Install it with \`${INSTALL_COMMAND}\`, or set rustnet.cli.path.`,
      [installCliAction(), openSettingAction("rustnet.cli.path")],
    );
  }
  return cli;
}

async function readSdkEnv(services: Services, cli: string, cwd: string) {
  let result;
  try {
    // rustup may download a toolchain that a rust-toolchain.toml names; that can take a while.
    result = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Window, title: "rustnet: finding the Rust toolchain" },
      () => capture({ command: cli, args: ["sdk", "env"], cwd }),
    );
  } catch (e) {
    if (e instanceof SpawnError) {
      throw new UserError(`Could not run the rustnet CLI (${cli}): ${e.message}.`, [
        openSettingAction("rustnet.cli.path"),
      ]);
    }
    throw e;
  }
  if (result.stderr.trim() !== "") {
    services.output.info(result.stderr.trim());
  }
  try {
    if (result.code !== 0) {
      throw new NotRustnetCliError(result.stderr.trim());
    }
    return parseSdkEnv(result.stdout);
  } catch (e) {
    if (e instanceof NotRustnetCliError) {
      services.output.error(`${cli} sdk env: ${e.message}`);
      throw new UserError(
        `${cli} is not the rustnet CLI, or is too old for the editor (it needs \`rustnet sdk env\`). ` +
          `Update it with \`${INSTALL_COMMAND}\`, or point rustnet.cli.path at the right executable.`,
        [installCliAction(), openSettingAction("rustnet.cli.path")],
      );
    }
    throw e;
  }
}

/** The process of a `rustnet` task: the CLI command itself, which finds (or installs) Rust. */
export function cliTaskProcess(
  scope: vscode.WorkspaceFolder | undefined,
  request: TaskRequest,
): { command: string; args: string[]; cwd: string } {
  const args: string[] =
    request.command === "run"
      ? ["run", "--project", request.manifest, ...(request.bin === undefined ? [] : ["--bin", request.bin])]
      : [request.command, request.manifest];
  args.push(...cliConfigurationArgs(request.configuration));
  if (request.args.length > 0) {
    args.push("--", ...request.args);
  }
  return { command: findCli(scope), args, cwd: path.dirname(request.manifest) };
}

/** Runs `rustnet sdk install` in a terminal and waits for it. */
export async function installSdk(scope: vscode.WorkspaceFolder | undefined, cli = findCli(scope)): Promise<void> {
  const exit = await runTaskToCompletion(
    new vscode.Task(
      { type: "rustnet", command: "sdk install" },
      scope ?? vscode.TaskScope.Workspace,
      "install Rust",
      "rustnet",
      new vscode.ProcessExecution(cli, ["sdk", "install"]),
    ),
  );
  if (exit !== 0) {
    throw new UserError(`\`rustnet sdk install\` failed (exit code ${exit ?? "unknown"}). See the terminal.`);
  }
}

export function installCliAction() {
  return {
    title: "Install the CLI",
    run: () => installCli(),
  };
}

/** Runs `npm install -g @rustnet/cli` in a terminal. */
export function installCli(): void {
  const terminal = vscode.window.createTerminal({ name: "rustnet: install CLI" });
  terminal.show();
  terminal.sendText(INSTALL_COMMAND);
}

export function openSettingAction(setting: string) {
  return {
    title: "Open Settings",
    run: () => vscode.commands.executeCommand("workbench.action.openSettings", setting),
  };
}

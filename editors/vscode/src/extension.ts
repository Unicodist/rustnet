// The rustnet extension: run and debug rustnet projects with the rustnet
// CLI's Rust or in a Rust container (Docker or Podman), through CodeLLDB.

import * as vscode from "vscode";

import {
  DEBUG_TYPE,
  DebugSessions,
  DynamicConfigurations,
  LLDB_TYPE,
  LldbSessionTracker,
  RustnetDebugProvider,
} from "./debug";
import type { Services } from "./services";
import { reportError } from "./services";
import { selectToolchain, ToolchainStatus } from "./statusBar";
import { RustnetTaskProvider, runCommandTask, TASK_TYPE } from "./tasks";
import { installCli, installSdk } from "./toolchains/cli";
import { cleanContainerState } from "./toolchains/container";

let sessions: DebugSessions | undefined;

export function activate(context: vscode.ExtensionContext): void {
  const output = mirrorToConsole(vscode.window.createOutputChannel("rustnet", { log: true }));
  const diagnostics = vscode.languages.createDiagnosticCollection("rustnet");
  const services: Services = { output, storage: context.globalStorageUri, diagnostics };
  sessions = new DebugSessions();

  const command = (id: string, run: () => unknown) =>
    vscode.commands.registerCommand(id, async () => {
      try {
        await run();
      } catch (e) {
        await reportError(services, e);
      }
    });

  context.subscriptions.push(
    output,
    diagnostics,
    sessions,
    new ToolchainStatus(),
    vscode.debug.registerDebugConfigurationProvider(DEBUG_TYPE, new RustnetDebugProvider(services, sessions)),
    vscode.debug.registerDebugConfigurationProvider(
      DEBUG_TYPE,
      new DynamicConfigurations(services),
      vscode.DebugConfigurationProviderTriggerKind.Dynamic,
    ),
    vscode.debug.registerDebugAdapterTrackerFactory(LLDB_TYPE, new LldbSessionTracker(sessions)),
    vscode.tasks.registerTaskProvider(TASK_TYPE, new RustnetTaskProvider(services)),
    command("rustnet.selectToolchain", selectToolchain),
    command("rustnet.run", () => runCommandTask(services, "run")),
    command("rustnet.build", () => runCommandTask(services, "build")),
    command("rustnet.test", () => runCommandTask(services, "test")),
    command("rustnet.debug", () =>
      vscode.debug.startDebugging(undefined, { type: DEBUG_TYPE, request: "launch", name: "rustnet: Debug" }),
    ),
    command("rustnet.installCli", installCli),
    command("rustnet.installSdk", () => installSdk(undefined)),
    command("rustnet.showOutput", () => output.show()),
    command("rustnet.cleanContainers", async () => {
      const removed = await vscode.window.withProgress(
        { location: vscode.ProgressLocation.Notification, title: "rustnet: removing container images and caches" },
        () => cleanContainerState(services, undefined),
      );
      void vscode.window.showInformationMessage(
        removed.length === 0 ? "rustnet had nothing to remove." : `rustnet removed ${removed.join(", ")}.`,
      );
    }),
  );
}

/**
 * With RUSTNET_LOG_TO_CONSOLE set (the integration tests set it), the output
 * channel's messages also go to the extension host's console.
 */
function mirrorToConsole(channel: vscode.LogOutputChannel): vscode.LogOutputChannel {
  if (process.env.RUSTNET_LOG_TO_CONSOLE === undefined) {
    return channel;
  }
  const levels = ["trace", "debug", "info", "warn", "error"] as const;
  return new Proxy(channel, {
    get(target, key, receiver) {
      const value: unknown = Reflect.get(target, key, receiver);
      if (typeof key === "string" && (levels as readonly string[]).includes(key) && typeof value === "function") {
        return (message: unknown, ...args: unknown[]) => {
          console.log(`[rustnet ${key}]`, message instanceof Error ? message.message : message, ...args);
          return (value as (...a: unknown[]) => unknown).call(target, message, ...args);
        };
      }
      return typeof value === "function" ? (value as (...a: unknown[]) => unknown).bind(target) : value;
    },
  });
}

export async function deactivate(): Promise<void> {
  // Stop any debug containers still running.
  await sessions?.disposeAll();
}

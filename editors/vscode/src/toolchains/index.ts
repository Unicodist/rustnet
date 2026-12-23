// Choosing and creating the toolchain.

import type * as vscode from "vscode";

import type { Services } from "../services";
import * as settings from "../settings";
import type { ToolchainKind } from "../settings";
import { CliToolchain, cliTaskProcess } from "./cli";
import { containerTaskProcess, ContainerToolchain } from "./container";
import type { TaskRequest, Toolchain } from "./toolchain";

export function resolveKind(override: unknown, scope: vscode.WorkspaceFolder | undefined): ToolchainKind {
  return override === "cli" || override === "container" ? override : settings.toolchainKind(scope);
}

/** Creates the toolchain for a project (may prompt to install or pull things). */
export function createToolchain(
  kind: ToolchainKind,
  services: Services,
  scope: vscode.WorkspaceFolder | undefined,
  manifest: string,
  cwd: string,
): Promise<Toolchain> {
  return kind === "container"
    ? ContainerToolchain.create(services, scope, manifest)
    : CliToolchain.create(services, scope, cwd);
}

/** The process a `rustnet` task runs, without preparing anything up front. */
export function taskProcess(
  kind: ToolchainKind,
  scope: vscode.WorkspaceFolder | undefined,
  request: TaskRequest,
): Promise<{ command: string; args: string[]; cwd: string }> {
  return kind === "container" ? containerTaskProcess(scope, request) : Promise.resolve(cliTaskProcess(scope, request));
}

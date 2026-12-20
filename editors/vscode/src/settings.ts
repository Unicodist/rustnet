// Typed access to the extension's settings.

import * as vscode from "vscode";

import type { Engine } from "./core/container";

export type ToolchainKind = "cli" | "container";

export interface ContainerSettings {
  readonly engine: Engine;
  readonly enginePath: string;
  readonly image: string;
  readonly runArgs: readonly string[];
  readonly buildArgs: readonly string[];
  readonly env: Readonly<Record<string, string>>;
}

function section(scope: vscode.ConfigurationScope | undefined): vscode.WorkspaceConfiguration {
  return vscode.workspace.getConfiguration("rustnet", scope);
}

export function toolchainKind(scope?: vscode.ConfigurationScope): ToolchainKind {
  return section(scope).get<string>("toolchain") === "container" ? "container" : "cli";
}

export function cliPath(scope?: vscode.ConfigurationScope): string {
  return (section(scope).get<string>("cli.path") ?? "").trim();
}

export function configuration(scope?: vscode.ConfigurationScope): string {
  return (section(scope).get<string>("configuration") ?? "Debug").trim() || "Debug";
}

export function containerSettings(scope?: vscode.ConfigurationScope): ContainerSettings {
  const config = section(scope);
  const engine: Engine = config.get<string>("container.engine") === "podman" ? "podman" : "docker";
  const strings = (key: string): string[] => (config.get<unknown[]>(key) ?? []).filter(isString);
  const env: Record<string, string> = {};
  for (const [name, value] of Object.entries(config.get<Record<string, unknown>>("container.env") ?? {})) {
    if (typeof value === "string") {
      env[name] = value;
    }
  }
  return {
    engine,
    enginePath: (config.get<string>("container.enginePath") ?? "").trim() || engine,
    image: (config.get<string>("container.image") ?? "").trim() || "docker.io/library/rust:1",
    runArgs: strings("container.runArgs"),
    buildArgs: strings("container.buildArgs"),
    env,
  };
}

function isString(value: unknown): value is string {
  return typeof value === "string";
}

/** Saves the toolchain choice in the workspace (or globally when no folder is open). */
export async function setToolchainKind(kind: ToolchainKind): Promise<void> {
  const target =
    vscode.workspace.workspaceFolders === undefined
      ? vscode.ConfigurationTarget.Global
      : vscode.ConfigurationTarget.Workspace;
  await section(undefined).update("toolchain", kind, target);
}

export async function setContainerEngine(engine: Engine): Promise<void> {
  const target =
    vscode.workspace.workspaceFolders === undefined
      ? vscode.ConfigurationTarget.Global
      : vscode.ConfigurationTarget.Workspace;
  await section(undefined).update("container.engine", engine, target);
}

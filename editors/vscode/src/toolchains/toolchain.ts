// The toolchains rustnet builds, runs and debugs with.

import type * as vscode from "vscode";

import type { BuildResult, CargoMetadata, TargetSelector } from "../core/cargo";
import type { LldbConfiguration } from "../core/lldb";
import type { Exit } from "../core/proc";
import type { ToolchainKind } from "../settings";

/** A build of one target, for debugging. */
export interface BuildRequest {
  readonly manifest: string;
  /** The cargo workspace root (host path), from the project's metadata. */
  readonly workspaceRoot: string;
  readonly selector: TargetSelector;
  readonly configuration: string;
  readonly cargoArgs: readonly string[];
  /** Receives cargo's output for the terminal. */
  readonly write: (text: string) => void;
  readonly token: vscode.CancellationToken;
}

export interface BuildOutcome {
  readonly exit: Exit;
  readonly result: BuildResult;
  /** The built executable on the host, when the build succeeded and produced one. */
  readonly executable: string | undefined;
  /** Turns a path in a diagnostic (relative to the workspace root, or absolute) into a host path. */
  readonly resolveDiagnosticPath: (fileName: string) => string;
}

export interface LaunchRequest {
  readonly name: string;
  /** The program, as a host path. */
  readonly program: string;
  readonly args: readonly string[];
  /** The working directory, as a host path. */
  readonly cwd: string;
  readonly env: Readonly<Record<string, string>>;
  readonly stopOnEntry: boolean;
  /** Run without debugging (Ctrl+F5). */
  readonly noDebug: boolean;
  readonly token: vscode.CancellationToken;
}

/**
 * A prepared session: what to hand CodeLLDB (nothing when the program already
 * runs without a debugger), and what to clean up after.
 */
export interface DebugLaunch {
  readonly config: LldbConfiguration | undefined;
  dispose(): Promise<void>;
}

export type TaskCommand = "build" | "run" | "test" | "clean";

export interface TaskRequest {
  readonly command: TaskCommand;
  readonly manifest: string;
  readonly bin: string | undefined;
  readonly configuration: string;
  readonly args: readonly string[];
}

export interface Toolchain {
  readonly kind: ToolchainKind;
  /** For the status bar and messages, for example "rustnet CLI (Rust 1.97.0)" or "Docker: rust:1". */
  readonly label: string;
  metadata(manifest: string, token: vscode.CancellationToken): Promise<CargoMetadata>;
  build(request: BuildRequest): Promise<BuildOutcome>;
  launch(request: LaunchRequest): Promise<DebugLaunch>;
}

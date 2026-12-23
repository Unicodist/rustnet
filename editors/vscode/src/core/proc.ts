// Running processes.

import * as cp from "node:child_process";

/** A process to start. */
export interface ProcessSpec {
  readonly command: string;
  readonly args: readonly string[];
  readonly cwd?: string;
  readonly env?: NodeJS.ProcessEnv;
}

export interface Exit {
  readonly code: number | null;
  readonly signal: NodeJS.Signals | null;
}

export interface Captured extends Exit {
  readonly stdout: string;
  readonly stderr: string;
}

/** Something that can be cancelled, shaped like `vscode.CancellationToken`. */
export interface Cancellation {
  readonly isCancellationRequested: boolean;
  onCancellationRequested(listener: () => void): { dispose(): void };
}

/** Raised when a process can't be started at all (missing executable, ...). */
export class SpawnError extends Error {
  constructor(
    readonly spec: ProcessSpec,
    readonly cause: NodeJS.ErrnoException,
  ) {
    super(
      cause.code === "ENOENT"
        ? `'${spec.command}' was not found`
        : `could not start '${spec.command}': ${cause.message}`,
    );
  }
}

/**
 * Runs a process, handing its output to the callbacks as it arrives.
 * Cancelling kills it. Resolves with the exit status; rejects with
 * {@link SpawnError} only if it could not be started.
 */
export function run(
  spec: ProcessSpec,
  handlers: {
    stdout?: (text: string) => void;
    stderr?: (text: string) => void;
    stdin?: string;
    token?: Cancellation;
    onCancel?: () => void;
  } = {},
): Promise<Exit> {
  return new Promise((resolve, reject) => {
    if (handlers.token?.isCancellationRequested === true) {
      resolve({ code: null, signal: "SIGTERM" });
      return;
    }
    let child: cp.ChildProcess;
    try {
      child = cp.spawn(spec.command, [...spec.args], {
        cwd: spec.cwd,
        env: spec.env ?? process.env,
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
      });
    } catch (e) {
      reject(new SpawnError(spec, e as NodeJS.ErrnoException));
      return;
    }
    let settled = false;
    const subscription = handlers.token?.onCancellationRequested(() => {
      handlers.onCancel?.();
      child.kill();
    });
    child.stdout?.setEncoding("utf8").on("data", (d: string) => handlers.stdout?.(d));
    child.stderr?.setEncoding("utf8").on("data", (d: string) => handlers.stderr?.(d));
    child.stdin?.on("error", () => undefined); // The process may exit before reading it.
    child.stdin?.end(handlers.stdin ?? "");
    child.on("error", (e: NodeJS.ErrnoException) => {
      if (!settled) {
        settled = true;
        subscription?.dispose();
        reject(new SpawnError(spec, e));
      }
    });
    child.on("close", (code, signal) => {
      if (!settled) {
        settled = true;
        subscription?.dispose();
        resolve({ code, signal });
      }
    });
  });
}

/** Runs a process to completion and returns its output. */
export async function capture(spec: ProcessSpec, token?: Cancellation): Promise<Captured> {
  let stdout = "";
  let stderr = "";
  const exit = await run(spec, {
    stdout: (d) => (stdout += d),
    stderr: (d) => (stderr += d),
    token,
  });
  return { ...exit, stdout, stderr };
}

/** Like {@link capture}, but fails unless the process exits with 0. */
export async function captureOk(spec: ProcessSpec, token?: Cancellation): Promise<string> {
  const result = await capture(spec, token);
  if (result.code !== 0) {
    throw new ProcessFailedError(spec, result);
  }
  return result.stdout;
}

export class ProcessFailedError extends Error {
  constructor(
    readonly spec: ProcessSpec,
    readonly result: Captured,
  ) {
    const detail = result.stderr.trim() || result.stdout.trim();
    super(
      `${describeCommand(spec)} failed (${describeExit(result)})${detail === "" ? "" : `:\n${lastLines(detail, 20)}`}`,
    );
  }
}

export function describeExit(exit: Exit): string {
  return exit.code !== null ? `exit code ${exit.code}` : `signal ${exit.signal ?? "unknown"}`;
}

/** A command line for messages, with arguments quoted where needed. */
export function describeCommand(spec: ProcessSpec): string {
  return [spec.command, ...spec.args].map((a) => (/^[\w@%+=:,./-]+$/.test(a) ? a : JSON.stringify(a))).join(" ");
}

function lastLines(text: string, count: number): string {
  const lines = text.split("\n");
  return lines.length <= count ? text : ["...", ...lines.slice(-count)].join("\n");
}

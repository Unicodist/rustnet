// CodeLLDB launch configurations for programs built by rustnet.

import { formatterCommands, lldbQuote, toForwardSlashes } from "./sdk";

/** The debug type CodeLLDB registers. */
export const CODELLDB_TYPE = "lldb";

/** A CodeLLDB debug configuration (the attributes rustnet sets, plus any the user adds). */
export interface LldbConfiguration {
  type: string;
  request: "launch" | "attach";
  name: string;
  [key: string]: unknown;
}

/**
 * Ends a container session's processCreateCommands unless it stops on entry:
 * CodeLLDB leaves a process made by those commands as it finds it.
 */
export const RESUME_COMMAND = "process continue";

/**
 * Waits (up to 30 seconds) for the process `gdb-remote` connected to. CodeLLDB
 * runs lldb asynchronously, so `gdb-remote` returns before lldb has handled the
 * process's first stop, and until then `process continue` fails with "process
 * must be launched". Does nothing when the process has already stopped.
 */
export const WAIT_FOR_STOP_COMMAND =
  "script import time; _ = [time.sleep(0.01) for _ in range(3000) " +
  "if lldb.debugger.GetSelectedTarget().GetProcess().GetState() " +
  "not in (lldb.eStateStopped, lldb.eStateExited, lldb.eStateDetached)]";

/** Rust support shared by local and container sessions. */
export interface RustSupport {
  /** `<sysroot>/lib/rustlib/etc` holding `lldb_lookup.py` and `lldb_commands`, when present. */
  readonly formatterDir?: string;
  /** Maps the standard library's build path (`/rustc/<commit>`) to its sources, when installed. */
  readonly stdSourceMap?: Readonly<Record<string, string>>;
}

/** `/rustc/<commit-hash>` → `<sysroot>/lib/rustlib/src/rust`: where std's debug info points. */
export function stdSourceMap(commitHash: string | null, rustSrc: string | undefined): Record<string, string> {
  return commitHash !== null && rustSrc !== undefined ? { [`/rustc/${commitHash}`]: rustSrc } : {};
}

function rustAttributes(rust: RustSupport, extraSourceMap: Record<string, string>): Record<string, unknown> {
  const sourceMap = { ...extraSourceMap, ...rust.stdSourceMap };
  return {
    sourceLanguages: ["rust"],
    ...(rust.formatterDir !== undefined ? { initCommands: formatterCommands(rust.formatterDir) } : {}),
    ...(Object.keys(sourceMap).length > 0 ? { sourceMap } : {}),
  };
}

/** A CodeLLDB `launch` of a program built on this machine. */
export function localLaunch(options: {
  name: string;
  program: string;
  args: readonly string[];
  cwd: string;
  env: Readonly<Record<string, string>>;
  stopOnEntry: boolean;
  rust: RustSupport;
}): LldbConfiguration {
  return {
    type: CODELLDB_TYPE,
    request: "launch",
    name: options.name,
    program: options.program,
    args: [...options.args],
    cwd: options.cwd,
    env: { ...options.env },
    stopOnEntry: options.stopOnEntry,
    ...rustAttributes(options.rust, {}),
  };
}

/**
 * A CodeLLDB `attach` to lldb-server in a container, which has launched the
 * program stopped. The host's copy of the program (in the mounted project)
 * gives lldb its symbols.
 */
export function containerAttach(options: {
  name: string;
  hostProgram: string;
  port: number;
  hostPlatform: NodeJS.Platform;
  sourceMap: Readonly<Record<string, string>>;
  stopOnEntry: boolean;
  rust: RustSupport;
}): LldbConfiguration {
  const targetCreate = `target create ${lldbQuote(toForwardSlashes(options.hostProgram))}`;
  return {
    type: CODELLDB_TYPE,
    request: "attach",
    name: options.name,
    // The program is a Linux executable even when VS Code runs on macOS or Windows.
    targetCreateCommands:
      options.hostPlatform === "linux" ? [targetCreate] : ["platform select remote-linux", targetCreate],
    // CodeLLDB leaves a process made by processCreateCommands as it finds it (stopped where
    // lldb-server launched it, at the dynamic loader's entry) and ignores stopOnEntry.
    processCreateCommands: [
      `gdb-remote 127.0.0.1:${options.port}`,
      WAIT_FOR_STOP_COMMAND,
      ...(options.stopOnEntry ? [] : [RESUME_COMMAND]),
    ],
    ...rustAttributes(options.rust, { ...options.sourceMap }),
  };
}

/**
 * Adds the user's own CodeLLDB attributes (`lldb` in a rustnet launch
 * configuration). Command lists run after rustnet's (but before the resume that
 * ends a container attach, so they still see the stopped process), source maps
 * are merged, and anything else replaces rustnet's value.
 */
export function mergeUserAttributes(
  config: LldbConfiguration,
  user: Readonly<Record<string, unknown>> | undefined,
): LldbConfiguration {
  if (user === undefined) {
    return config;
  }
  const merged: LldbConfiguration = { ...config };
  for (const [key, value] of Object.entries(user)) {
    if (key === "type" || key === "request") {
      continue; // rustnet decides how the session starts.
    }
    const existing = merged[key];
    if (key.endsWith("Commands") && Array.isArray(existing) && Array.isArray(value)) {
      const ours = existing as unknown[];
      const resumes = key === "processCreateCommands" && ours.at(-1) === RESUME_COMMAND;
      merged[key] = resumes
        ? [...ours.slice(0, -1), ...(value as unknown[]), RESUME_COMMAND]
        : [...ours, ...(value as unknown[])];
    } else if ((key === "sourceMap" || key === "env") && isRecord(existing) && isRecord(value)) {
      merged[key] = { ...existing, ...value };
    } else {
      merged[key] = value;
    }
  }
  return merged;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

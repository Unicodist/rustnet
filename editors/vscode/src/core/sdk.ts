// The `rustnet` CLI's toolchain: finding the executable and reading
// `rustnet sdk env`.

import * as fs from "node:fs";
import * as path from "node:path";

/** `rustnet sdk env` when a toolchain was found (format version 1). */
export interface SdkEnv {
  readonly installed: true;
  readonly source: "private" | "user";
  readonly root: string | null;
  readonly cargo: string;
  readonly rustc: string | null;
  readonly binDir: string;
  readonly env: Readonly<Record<string, string>>;
  readonly host: string | null;
  readonly release: string | null;
  readonly commitHash: string | null;
  readonly sysroot: string | null;
}

export type SdkEnvResult = SdkEnv | { readonly installed: false };

/** Raised when the `rustnet` that ran is not the rustnet CLI (or is too old for `sdk env`). */
export class NotRustnetCliError extends Error {}

/** Parses `rustnet sdk env` output. */
export function parseSdkEnv(stdout: string): SdkEnvResult {
  let value: unknown;
  try {
    value = JSON.parse(stdout);
  } catch {
    throw new NotRustnetCliError("`rustnet sdk env` did not print JSON");
  }
  if (typeof value !== "object" || value === null) {
    throw new NotRustnetCliError("`rustnet sdk env` did not print a JSON object");
  }
  const doc = value as Record<string, unknown>;
  if (doc.version !== 1) {
    throw new NotRustnetCliError(`\`rustnet sdk env\` printed format version ${String(doc.version)}; expected 1`);
  }
  if (doc.installed !== true) {
    return { installed: false };
  }
  const str = (key: string): string => {
    const v = doc[key];
    if (typeof v !== "string" || v === "") {
      throw new NotRustnetCliError(`\`rustnet sdk env\` has no '${key}'`);
    }
    return v;
  };
  const optional = (key: string): string | null => (typeof doc[key] === "string" ? doc[key] : null);
  const env: Record<string, string> = {};
  if (typeof doc.env === "object" && doc.env !== null) {
    for (const [name, v] of Object.entries(doc.env as Record<string, unknown>)) {
      if (typeof v === "string") {
        env[name] = v;
      }
    }
  }
  return {
    installed: true,
    source: doc.source === "private" ? "private" : "user",
    root: optional("root"),
    cargo: str("cargo"),
    rustc: optional("rustc"),
    binDir: str("binDir"),
    env,
    host: optional("host"),
    release: optional("release"),
    commitHash: optional("commitHash"),
    sysroot: optional("sysroot"),
  };
}

/** The name of `PATH` in an environment (Windows spells it any way it likes). */
export function pathKey(env: NodeJS.ProcessEnv, platform: NodeJS.Platform): string {
  if (platform !== "win32") {
    return "PATH";
  }
  return Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "Path";
}

/** `base` with the toolchain's variables set and its bin folder first on `PATH`. */
export function toolchainEnv(sdk: SdkEnv, base: NodeJS.ProcessEnv, platform: NodeJS.Platform): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...base, ...sdk.env };
  const key = pathKey(env, platform);
  const delimiter = platform === "win32" ? ";" : ":";
  const existing = env[key];
  env[key] = existing === undefined || existing === "" ? sdk.binDir : `${sdk.binDir}${delimiter}${existing}`;
  return env;
}

/** npm package names of the CLI: the scoped name, and the fallback the release script can use. */
const NPM_PACKAGES = ["@rustnet/cli", "rustnet-cli"] as const;

/**
 * Finds the native `rustnet` executable. An explicit path wins. Otherwise
 * `PATH` is searched, and an npm launcher (`rustnet.cmd`, or the
 * `rustnet.js` that `rustnet` links to) is resolved to the native executable
 * of its platform package, so it runs without Node.js or a shell.
 */
export function locateCli(options: {
  configured: string;
  env: NodeJS.ProcessEnv;
  platform: NodeJS.Platform;
  arch: string;
  exists?: (file: string) => boolean;
  realpath?: (file: string) => string;
}): string | undefined {
  const exists = options.exists ?? isFile;
  const realpath = options.realpath ?? safeRealpath;
  const { platform } = options;
  const flavour = platform === "win32" ? path.win32 : path.posix;
  if (options.configured !== "") {
    return options.configured;
  }
  const pathValue = options.env[pathKey(options.env, platform)] ?? "";
  const dirs = pathValue.split(platform === "win32" ? ";" : ":").filter((d) => d !== "");
  const names = platform === "win32" ? ["rustnet.exe", "rustnet.cmd"] : ["rustnet"];
  for (const dir of dirs) {
    for (const name of names) {
      const candidate = flavour.join(dir.replace(/^"(.*)"$/, "$1"), name);
      if (!exists(candidate)) {
        continue;
      }
      if (name === "rustnet.exe") {
        return candidate;
      }
      const launcher = name === "rustnet.cmd" ? undefined : realpath(candidate);
      if (launcher !== undefined && !launcher.endsWith(".js")) {
        return candidate; // A native executable (cargo install, a release download).
      }
      const native = nativeFromNpm(flavour.dirname(candidate), launcher, options.platform, options.arch, exists);
      if (native !== undefined) {
        return native;
      }
      if (name !== "rustnet.cmd") {
        return candidate; // Runs through its shebang; better than nothing.
      }
    }
  }
  return undefined;
}

function nativeFromNpm(
  shimDir: string,
  launcher: string | undefined,
  platform: NodeJS.Platform,
  arch: string,
  exists: (file: string) => boolean,
): string | undefined {
  const flavour = platform === "win32" ? path.win32 : path.posix;
  const exe = platform === "win32" ? "rustnet.exe" : "rustnet";
  const packageDirs: string[] = [];
  if (launcher !== undefined) {
    // <pkg>/bin/rustnet.js
    packageDirs.push(flavour.dirname(flavour.dirname(launcher)));
  }
  for (const name of NPM_PACKAGES) {
    // Windows: <prefix>/rustnet.cmd with <prefix>/node_modules/<pkg>; Unix: <prefix>/bin with <prefix>/lib/node_modules.
    packageDirs.push(flavour.join(shimDir, "node_modules", ...name.split("/")));
    packageDirs.push(flavour.join(shimDir, "..", "lib", "node_modules", ...name.split("/")));
  }
  for (const packageDir of packageDirs) {
    const scopeDir = flavour.dirname(packageDir);
    const base = flavour.basename(packageDir);
    const platformPackage = `${base}-${platform}-${arch}`;
    for (const candidate of [
      flavour.join(packageDir, "node_modules", ...prefixScope(scopeDir, flavour, platformPackage), "bin", exe),
      flavour.join(scopeDir, platformPackage, "bin", exe),
    ]) {
      if (exists(candidate)) {
        return candidate;
      }
    }
  }
  return undefined;
}

/** `["@rustnet", "cli-linux-x64"]` when the package sits in an `@scope` folder. */
function prefixScope(scopeDir: string, flavour: path.PlatformPath, name: string): string[] {
  const scope = flavour.basename(scopeDir);
  return scope.startsWith("@") ? [scope, name] : [name];
}

function isFile(file: string): boolean {
  try {
    return fs.statSync(file).isFile();
  } catch {
    return false;
  }
}

function safeRealpath(file: string): string {
  try {
    return fs.realpathSync(file);
  } catch {
    return file;
  }
}

/**
 * The lldb commands that load the Rust pretty-printers shipped in a sysroot's
 * `lib/rustlib/etc`. Older toolchains register them through a separate
 * `lldb_commands` file; newer ones (Rust 1.98+) do it when `lldb_lookup.py`
 * is imported and no longer ship that file, and sourcing a missing file
 * would make CodeLLDB refuse to start.
 */
export function formatterCommands(etcDir: string, exists: (file: string) => boolean = fs.existsSync): string[] {
  const commands = [`command script import ${lldbQuote(joinForLldb(etcDir, "lldb_lookup.py"))}`];
  if (exists(path.join(etcDir, "lldb_commands"))) {
    commands.push(`command source -s true ${lldbQuote(joinForLldb(etcDir, "lldb_commands"))}`);
  }
  return commands;
}

/** Joins with `/`, which lldb accepts on every platform. */
export function joinForLldb(dir: string, name: string): string {
  return `${toForwardSlashes(dir).replace(/\/+$/, "")}/${name}`;
}

export function toForwardSlashes(p: string): string {
  return p.replace(/\\/g, "/");
}

/** Quotes an argument for an lldb command line. */
export function lldbQuote(value: string): string {
  return `"${value.replace(/[\\"`$]/g, (c) => `\\${c}`)}"`;
}

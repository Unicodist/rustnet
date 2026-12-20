// Command lines for running cargo and lldb-server in a Rust container with
// Docker or Podman. Nothing here runs anything; see toolchains/container.ts.

import { createHash } from "node:crypto";

import type { Mount } from "./paths";

export type Engine = "docker" | "podman";

/** Where the cargo home (registry and git caches) lives inside the container. */
export const CARGO_HOME = "/rustnet/cargo-home";
/** The named volume holding that cargo home, shared by every project. */
export const CARGO_HOME_VOLUME = "rustnet-cargo-home";
/** The port lldb-server listens on inside a debug container. */
export const DEBUG_PORT = 2345;
/** Label on every image and container rustnet creates. */
export const LABEL = "dev.rustnet.vscode";
/** Repository of the derived debugging images. */
export const DEBUG_IMAGE_REPOSITORY = "localhost/rustnet-debug";
/** The lldb-server that debug images provide. */
export const LLDB_SERVER = "/usr/local/bin/rustnet-lldb-server";

/** The cargo target directory for container builds, inside the project's own `target` folder. */
export function containerTargetDir(containerWorkspaceRoot: string): string {
  return `${containerWorkspaceRoot.replace(/\/+$/, "")}/target/rustnet-container`;
}

/** What the engine and host need from `run` beyond the command. */
export interface HostInfo {
  readonly platform: NodeJS.Platform;
  /** The host user, for Linux hosts with a rootful engine. */
  readonly uid?: number;
  readonly gid?: number;
  /** A rootless engine already maps container root to the host user. */
  readonly rootless: boolean;
}

export interface RunOptions {
  readonly image: string;
  /**
   * Where cargo keeps its registry and git caches. By default the shared
   * {@link CARGO_HOME_VOLUME}; when containers run as the host user (see
   * {@link userArgs}) a folder in the project's container target directory
   * instead, since a root-owned volume would not be writable.
   */
  readonly cargoHomeDir?: string;
  /**
   * A writable rustup home for containers that run as the host user, used
   * when the project pins a toolchain (rust-toolchain.toml) that rustup has to
   * install: the image's own rustup home belongs to root.
   */
  readonly rustupHomeDir?: string;
  readonly mounts: readonly Mount[];
  readonly workdir: string;
  readonly env: Readonly<Record<string, string>>;
  readonly command: readonly string[];
  /** Keep stdin open and allocate a terminal (`-it`), for runs in a VS Code terminal. */
  readonly interactive: boolean;
  readonly name?: string;
  /** Ports to publish, as `run -p` values. */
  readonly publish?: readonly string[];
  /** Allow ptrace and turn off seccomp so lldb-server can debug. */
  readonly debug?: boolean;
  /** User-supplied `run` arguments (`rustnet.container.runArgs`). */
  readonly extraArgs?: readonly string[];
}

/**
 * Whether container processes should run as the host user (`--user uid:gid`)
 * so that build output in the bind-mounted project is owned by them: only on
 * Linux with a rootful engine. Docker Desktop and Podman machines on macOS
 * and Windows map ownership themselves, and rootless engines map container
 * root to the host user.
 */
export function userArgs(host: HostInfo): string[] {
  if (host.platform !== "linux" || host.rootless || host.uid === undefined || host.uid === 0) {
    return [];
  }
  return ["--user", `${host.uid}:${host.gid ?? host.uid}`];
}

/** The `docker run` / `podman run` arguments (after the executable). */
export function runArgs(options: RunOptions, host: HostInfo): string[] {
  const args = ["run", "--rm", "--init"];
  args.push(options.interactive ? "-it" : "-i");
  if (options.name !== undefined) {
    args.push("--name", options.name);
  }
  args.push("--label", LABEL);
  args.push(...userArgs(host));
  if (host.platform === "linux") {
    // Bind mounts of the project work under SELinux without relabelling the user's files.
    args.push("--security-opt", "label=disable");
  }
  if (options.debug === true) {
    args.push("--cap-add=SYS_PTRACE", "--security-opt", "seccomp=unconfined");
  }
  for (const mount of options.mounts) {
    args.push("-v", `${mount.host}:${mount.container}`);
  }
  const cargoHome = userArgs(host).length > 0 ? options.cargoHomeDir : undefined;
  if (cargoHome === undefined) {
    args.push("-v", `${CARGO_HOME_VOLUME}:${CARGO_HOME}`);
  }
  for (const port of options.publish ?? []) {
    args.push("-p", port);
  }
  args.push("-w", options.workdir);
  const env: Record<string, string> = { CARGO_HOME: cargoHome ?? CARGO_HOME, ...options.env };
  if (userArgs(host).length > 0) {
    // The host user has no home in the image.
    env.HOME ??= "/tmp";
    if (options.rustupHomeDir !== undefined) {
      env.RUSTUP_HOME = options.rustupHomeDir;
    }
  }
  for (const [name, value] of Object.entries(env)) {
    args.push("-e", `${name}=${value}`);
  }
  args.push(...(options.extraArgs ?? []));
  args.push(options.image, ...options.command);
  return args;
}

/**
 * The Dockerfile of the debugging image: the configured image plus
 * `lldb-server`, linked at {@link LLDB_SERVER}.
 */
export const DEBUG_DOCKERFILE = `# Generated by the rustnet VS Code extension: the Rust image plus lldb-server.
ARG BASE=docker.io/library/rust:1
FROM \${BASE}
USER root
RUN set -eu; \\
    server="$(command -v lldb-server || true)"; \\
    if [ -z "$server" ]; then \\
      if command -v apt-get >/dev/null 2>&1; then \\
        apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends lldb \\
          && rm -rf /var/lib/apt/lists/*; \\
      elif command -v apk >/dev/null 2>&1; then apk add --no-cache lldb; \\
      elif command -v dnf >/dev/null 2>&1; then dnf install -y lldb && dnf clean all; \\
      elif command -v microdnf >/dev/null 2>&1; then microdnf install -y lldb && microdnf clean all; \\
      elif command -v zypper >/dev/null 2>&1; then zypper --non-interactive install lldb && zypper clean -a; \\
      else echo "rustnet: this image has no package manager rustnet knows (apt-get, apk, dnf, microdnf, zypper); use an image with lldb-server" >&2; exit 1; \\
      fi; \\
      server="$(command -v lldb-server || find /usr -name 'lldb-server*' -type f -perm -u+x 2>/dev/null | sort | head -n 1)"; \\
    fi; \\
    if [ -z "$server" ]; then echo "rustnet: lldb was installed but lldb-server was not found" >&2; exit 1; fi; \\
    ln -sf "$server" ${LLDB_SERVER}; \\
    ${LLDB_SERVER} version
`;

/** The tag of the debugging image derived from a base image (by its image id). */
export function debugImageTag(baseImageId: string): string {
  const hash = createHash("sha256").update(DEBUG_DOCKERFILE).update("\0").update(baseImageId).digest("hex");
  return `${DEBUG_IMAGE_REPOSITORY}:${hash.slice(0, 16)}`;
}

/**
 * The command of a debug container: lldb-server launches `program` stopped
 * and waits for the debugger. When a session ends, lldb-server starts again,
 * so that VS Code's Restart can reconnect; rustnet removes the container once
 * the debugging session is over.
 */
export function lldbServerCommand(program: string, args: readonly string[]): string[] {
  const loop = `while :; do ${LLDB_SERVER} gdbserver 0.0.0.0:${DEBUG_PORT} -- "$@" || sleep 1; done`;
  return ["sh", "-c", loop, "rustnet-debug", program, ...args];
}

/**
 * Whether `/proc/net/tcp` (or `tcp6`) content shows a socket listening on
 * `port`. Used to wait for lldb-server without connecting to it, since it
 * accepts exactly one connection.
 */
export function isListening(procNetTcp: string, port: number): boolean {
  const hexPort = port.toString(16).toUpperCase().padStart(4, "0");
  for (const line of procNetTcp.split("\n")) {
    const fields = line.trim().split(/\s+/);
    // sl local_address rem_address st ...
    const local = fields[1];
    const state = fields[3];
    if (local !== undefined && state === "0A" && local.toUpperCase().endsWith(`:${hexPort}`)) {
      return true;
    }
  }
  return false;
}

/** Parses `docker port <name> 2345/tcp` output (`127.0.0.1:49153`, maybe several lines) into a host port. */
export function parsePublishedPort(output: string): number | undefined {
  for (const line of output.split("\n")) {
    const match = /:(\d+)\s*$/.exec(line.trim());
    if (match?.[1] !== undefined) {
      return Number(match[1]);
    }
  }
  return undefined;
}

/** Whether `docker info` / `podman info` output says the engine runs rootless. */
export function parseRootless(engine: Engine, infoOutput: string): boolean {
  const text = infoOutput.trim().toLowerCase();
  return engine === "podman" ? text === "true" : text.includes("rootless");
}

/** The `info --format` template that {@link parseRootless} reads. */
export function rootlessInfoFormat(engine: Engine): string {
  return engine === "podman" ? "{{.Host.Security.Rootless}}" : "{{json .SecurityOptions}}";
}

/** A short random container name. */
export function debugContainerName(random: () => number = Math.random): string {
  const suffix = Array.from(
    { length: 10 },
    () => "abcdefghijklmnopqrstuvwxyz0123456789"[Math.floor(random() * 36)],
  ).join("");
  return `rustnet-debug-${suffix}`;
}

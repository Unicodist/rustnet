// Mapping between paths on the host and paths inside a Rust container.
//
// On Linux and macOS the project is mounted at the same absolute path inside
// the container, so build output, debug info and diagnostics need no mapping
// and extra mounts (`-v /data:/data`) line up too. Windows paths can't exist
// in a Linux container, so there the project goes under `/workspaces/<name>`.

import * as path from "node:path";

/** A host folder and the container path it is mounted at. */
export interface Mount {
  readonly host: string;
  readonly container: string;
}

/** The container path a host folder is mounted at. */
export function containerPathFor(hostRoot: string, hostPlatform: NodeJS.Platform): string {
  if (hostPlatform !== "win32") {
    return path.posix.normalize(hostRoot).replace(/(.)\/+$/, "$1");
  }
  const name =
    path.win32
      .basename(hostRoot)
      .replace(/[^A-Za-z0-9._-]+/g, "-")
      .replace(/^[-.]+|-+$/g, "") || "project";
  return `/workspaces/${name}`;
}

/** Maps paths between the host and the container for a set of mounts. */
export class PathMapper {
  private readonly host: path.PlatformPath;

  constructor(
    readonly mounts: readonly Mount[],
    readonly hostPlatform: NodeJS.Platform,
  ) {
    this.host = hostPlatform === "win32" ? path.win32 : path.posix;
  }

  /** The container path of a host path, or `undefined` when no mount holds it. */
  toContainer(hostPath: string): string | undefined {
    for (const mount of this.mounts) {
      const relative = this.host.relative(mount.host, hostPath);
      if (isInside(relative, this.host)) {
        const parts = relative === "" ? [] : relative.split(this.host.sep);
        return path.posix.join(mount.container, ...parts);
      }
    }
    return undefined;
  }

  /** The host path of a container path; paths outside every mount come back unchanged. */
  toHost(containerPath: string): string {
    for (const mount of this.mounts) {
      const relative = path.posix.relative(mount.container, containerPath);
      if (path.posix.isAbsolute(containerPath) && isInside(relative, path.posix)) {
        const parts = relative === "" ? [] : relative.split("/");
        return this.host.join(mount.host, ...parts);
      }
    }
    return containerPath;
  }

  /** Container-to-host source mappings for the debugger (none when paths are identical). */
  sourceMap(): Record<string, string> {
    const map: Record<string, string> = {};
    for (const mount of this.mounts) {
      if (mount.container !== mount.host) {
        map[mount.container] = mount.host;
      }
    }
    return map;
  }
}

function isInside(relative: string, flavour: path.PlatformPath): boolean {
  const escapes = relative === ".." || relative.startsWith(`..${flavour.sep}`);
  return relative === "" || (!escapes && !flavour.isAbsolute(relative));
}

/**
 * The folder to mount for a project: the outermost of the editor's workspace
 * folder and the cargo workspace root, so that workspace members and the
 * root `Cargo.toml` are all inside the container.
 */
export function mountRoot(workspaceFolder: string, cargoWorkspaceRoot: string | undefined): string {
  if (cargoWorkspaceRoot === undefined) {
    return workspaceFolder;
  }
  const relative = path.relative(cargoWorkspaceRoot, workspaceFolder);
  return isInside(relative, path) ? cargoWorkspaceRoot : workspaceFolder;
}

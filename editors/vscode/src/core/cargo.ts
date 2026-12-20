// Cargo command lines, `cargo metadata` and `--message-format=json` output.

/** What to build and debug: a bin, an example, an integration test, or a library's unit tests. */
export type TargetKind = "bin" | "example" | "test" | "lib";

export interface TargetSelector {
  readonly kind: TargetKind;
  /** The target name (for `lib`, the library's name; informational). */
  readonly name: string;
  /** The package that owns the target, for workspaces. */
  readonly package?: string;
}

/** The cargo flags selecting a configuration: `Debug`/`Release` (any case) or a custom profile. */
export function profileArgs(configuration: string | undefined): string[] {
  const name = (configuration ?? "").trim();
  if (name === "" || name.toLowerCase() === "debug" || name === "dev") {
    return [];
  }
  if (name.toLowerCase() === "release") {
    return ["--release"];
  }
  if (!/^[A-Za-z0-9_-]+$/.test(name)) {
    throw new Error(`'${name}' is not a valid configuration name (use Debug, Release or a cargo profile name)`);
  }
  return ["--profile", name];
}

/** The `rustnet` CLI spelling (`-c`) of a configuration, or none for the default. */
export function cliConfigurationArgs(configuration: string | undefined): string[] {
  profileArgs(configuration); // validates
  const name = (configuration ?? "").trim();
  return name === "" ? [] : ["-c", name];
}

/**
 * The cargo arguments that build `selector` without running it and print
 * JSON messages (with rendered, coloured diagnostics) on stdout.
 */
export function buildArgs(
  selector: TargetSelector,
  options: { manifestPath?: string; configuration?: string; extra?: readonly string[] },
): string[] {
  const args =
    selector.kind === "bin" || selector.kind === "example"
      ? ["build", `--${selector.kind}`, selector.name]
      : selector.kind === "test"
        ? ["test", "--no-run", "--test", selector.name]
        : ["test", "--no-run", "--lib"];
  if (selector.package !== undefined) {
    args.push("--package", selector.package);
  }
  if (options.manifestPath !== undefined) {
    args.push("--manifest-path", options.manifestPath);
  }
  args.push(...profileArgs(options.configuration));
  args.push("--message-format=json-diagnostic-rendered-ansi", "--color=always");
  args.push(...(options.extra ?? []));
  return args;
}

/** A target of a workspace member, from `cargo metadata`. */
export interface CargoTarget {
  readonly name: string;
  readonly kind: readonly string[];
  readonly srcPath: string;
  readonly test: boolean;
}

export interface CargoPackage {
  readonly name: string;
  readonly id: string;
  readonly manifestPath: string;
  readonly targets: readonly CargoTarget[];
}

export interface CargoMetadata {
  readonly workspaceRoot: string;
  readonly targetDirectory: string;
  readonly packages: readonly CargoPackage[];
}

/** Parses `cargo metadata --no-deps --format-version 1` output. */
export function parseMetadata(json: string): CargoMetadata {
  const raw = JSON.parse(json) as unknown;
  const root = asObject(raw, "cargo metadata");
  const members = new Set(asArray(root.workspace_members ?? [], "workspace_members").map(String));
  const packages = asArray(root.packages, "packages")
    .map((p) => asObject(p, "package"))
    .filter((p) => members.size === 0 || members.has(String(p.id)))
    .map((p): CargoPackage => ({
      name: String(p.name),
      id: String(p.id),
      manifestPath: String(p.manifest_path),
      targets: asArray(p.targets, "targets").map((t) => {
        const target = asObject(t, "target");
        return {
          name: String(target.name),
          kind: asArray(target.kind, "kind").map(String),
          srcPath: String(target.src_path),
          test: target.test !== false,
        };
      }),
    }));
  return {
    workspaceRoot: String(root.workspace_root),
    targetDirectory: String(root.target_directory),
    packages,
  };
}

const LIB_KINDS = new Set(["lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"]);

/** The targets that can be debugged, bins first. */
export function debuggableTargets(metadata: CargoMetadata): TargetSelector[] {
  const order: Record<TargetKind, number> = { bin: 0, example: 1, test: 2, lib: 3 };
  const result: TargetSelector[] = [];
  const multiple = metadata.packages.length > 1;
  for (const pkg of metadata.packages) {
    for (const target of pkg.targets) {
      const kind: TargetKind | undefined = target.kind.includes("bin")
        ? "bin"
        : target.kind.includes("example")
          ? "example"
          : target.kind.includes("test")
            ? "test"
            : target.kind.some((k) => LIB_KINDS.has(k)) && target.test
              ? "lib"
              : undefined;
      if (kind !== undefined) {
        result.push(multiple ? { kind, name: target.name, package: pkg.name } : { kind, name: target.name });
      }
    }
  }
  return result.sort((a, b) => order[a.kind] - order[b.kind]);
}

/** A built target with an executable, from a `compiler-artifact` message. */
export interface Artifact {
  readonly packageId: string;
  readonly targetName: string;
  readonly kind: readonly string[];
  readonly test: boolean;
  readonly executable: string;
}

/** A diagnostic from a `compiler-message`. */
export interface Diagnostic {
  readonly level: string;
  readonly message: string;
  readonly code?: string;
  readonly rendered?: string;
  readonly spans: readonly DiagnosticSpan[];
  readonly children: readonly Diagnostic[];
}

export interface DiagnosticSpan {
  readonly fileName: string;
  readonly lineStart: number;
  readonly lineEnd: number;
  readonly columnStart: number;
  readonly columnEnd: number;
  readonly isPrimary: boolean;
  readonly label?: string;
}

/** What a build printed, gathered from cargo's JSON messages. */
export interface BuildResult {
  readonly artifacts: Artifact[];
  readonly diagnostics: Diagnostic[];
  success: boolean | undefined;
}

/**
 * Reads cargo's JSON lines as they arrive. Rendered diagnostics are handed to
 * `onText` (they are what cargo would have printed); anything that isn't a
 * JSON message (a build script's or `cargo test`'s own output) is passed on
 * unchanged.
 */
export class CargoMessageReader {
  readonly result: BuildResult = { artifacts: [], diagnostics: [], success: undefined };
  private pending = "";

  constructor(private readonly onText: (text: string) => void) {}

  push(chunk: string): void {
    this.pending += chunk;
    let newline: number;
    while ((newline = this.pending.indexOf("\n")) >= 0) {
      this.line(this.pending.slice(0, newline).replace(/\r$/, ""));
      this.pending = this.pending.slice(newline + 1);
    }
  }

  end(): void {
    if (this.pending !== "") {
      this.line(this.pending);
      this.pending = "";
    }
  }

  private line(line: string): void {
    if (!line.startsWith("{")) {
      this.onText(`${line}\n`);
      return;
    }
    let message: Record<string, unknown>;
    try {
      message = asObject(JSON.parse(line), "message");
    } catch {
      this.onText(`${line}\n`);
      return;
    }
    switch (message.reason) {
      case "compiler-artifact": {
        if (typeof message.executable === "string") {
          const target = asObject(message.target, "target");
          const profile = asObject(message.profile ?? {}, "profile");
          this.result.artifacts.push({
            packageId: String(message.package_id),
            targetName: String(target.name),
            kind: asArray(target.kind, "kind").map(String),
            test: profile.test === true,
            executable: message.executable,
          });
        }
        break;
      }
      case "compiler-message": {
        const diagnostic = parseDiagnostic(message.message);
        this.result.diagnostics.push(diagnostic);
        if (diagnostic.rendered !== undefined) {
          this.onText(diagnostic.rendered.endsWith("\n") ? diagnostic.rendered : `${diagnostic.rendered}\n`);
        }
        break;
      }
      case "build-finished":
        this.result.success = message.success === true;
        break;
      default:
        break;
    }
  }
}

function parseDiagnostic(value: unknown): Diagnostic {
  const d = asObject(value, "diagnostic");
  const code = d.code === null || d.code === undefined ? undefined : asObject(d.code, "code").code;
  return {
    level: String(d.level),
    message: String(d.message),
    code: typeof code === "string" ? code : undefined,
    rendered: typeof d.rendered === "string" ? d.rendered : undefined,
    spans: asArray(d.spans ?? [], "spans").map((s) => {
      const span = asObject(s, "span");
      return {
        fileName: String(span.file_name),
        lineStart: Number(span.line_start),
        lineEnd: Number(span.line_end),
        columnStart: Number(span.column_start),
        columnEnd: Number(span.column_end),
        isPrimary: span.is_primary === true,
        label: typeof span.label === "string" ? span.label : undefined,
      };
    }),
    children: asArray(d.children ?? [], "children").map(parseDiagnostic),
  };
}

/** The executable built for `selector`, if the build produced exactly one. */
export function findExecutable(artifacts: readonly Artifact[], selector: TargetSelector): string | undefined {
  const matches = artifacts.filter((a) => {
    if (selector.kind === "lib") {
      return a.test && a.kind.some((k) => LIB_KINDS.has(k));
    }
    return a.kind.includes(selector.kind) && a.targetName === selector.name && (selector.kind === "test" || !a.test);
  });
  // A workspace build may also list another member's target of the same name.
  const ofPackage =
    selector.package === undefined ? matches : matches.filter((a) => packageName(a.packageId) === selector.package);
  const unique = [...new Set(ofPackage.map((a) => a.executable))];
  return unique.length === 1 ? unique[0] : undefined;
}

/**
 * The package name in a package id: `path+file:///x/app#0.1.0` (cargo 1.77+,
 * where the name is the last path segment unless given as `#name@version`)
 * or `app 0.1.0 (path+file:///x/app)` (older cargo).
 */
export function packageName(id: string): string {
  const old = /^(\S+) \S+ \(/.exec(id);
  if (old?.[1] !== undefined) {
    return old[1];
  }
  const hash = id.lastIndexOf("#");
  const fragment = hash >= 0 ? id.slice(hash + 1) : "";
  const at = fragment.lastIndexOf("@");
  if (at > 0) {
    return fragment.slice(0, at);
  }
  const url = hash >= 0 ? id.slice(0, hash) : id;
  const segment = url.replace(/\/+$/, "").split("/").pop() ?? "";
  return decodeURIComponent(segment);
}

/** A human description of a selector, for pickers and messages. */
export function describeTarget(selector: TargetSelector): string {
  const what =
    selector.kind === "bin"
      ? selector.name
      : selector.kind === "example"
        ? `example ${selector.name}`
        : selector.kind === "test"
          ? `integration test ${selector.name}`
          : `unit tests of ${selector.name}`;
  return selector.package === undefined || selector.package === selector.name || selector.kind === "lib"
    ? what
    : `${what} (${selector.package})`;
}

function asObject(value: unknown, what: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error(`unexpected ${what} in cargo output`);
  }
  return value as Record<string, unknown>;
}

function asArray(value: unknown, what: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new Error(`unexpected ${what} in cargo output`);
  }
  return value;
}

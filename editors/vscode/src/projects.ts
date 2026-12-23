// Choosing the project (Cargo.toml) and the target to run or debug.

import * as fs from "node:fs";
import * as path from "node:path";

import * as vscode from "vscode";

import { debuggableTargets, describeTarget } from "./core/cargo";
import type { CargoMetadata, TargetKind, TargetSelector } from "./core/cargo";
import { Cancelled, UserError } from "./services";

export interface Project {
  /** The project's Cargo.toml. */
  readonly manifest: string;
  /** The workspace folder holding it, if any. */
  readonly scope: vscode.WorkspaceFolder | undefined;
}

/**
 * Resolves a `project` value (a folder or a Cargo.toml) or, without one,
 * picks the project: the one around the active Rust file, else the folder's
 * own, else one the user chooses.
 */
export async function resolveProject(
  folder: vscode.WorkspaceFolder | undefined,
  project: string | undefined,
): Promise<Project> {
  if (project !== undefined && project.trim() !== "") {
    const base = folder?.uri.fsPath ?? process.cwd();
    const resolved = path.resolve(base, project);
    const manifest = isDirectory(resolved) ? path.join(resolved, "Cargo.toml") : resolved;
    if (!isFile(manifest)) {
      throw new UserError(
        isDirectory(resolved)
          ? `${resolved} has no Cargo.toml.`
          : `The project ${resolved} does not exist (set "project" to a folder or a Cargo.toml).`,
      );
    }
    return { manifest, scope: vscode.workspace.getWorkspaceFolder(vscode.Uri.file(manifest)) ?? folder };
  }

  const active = vscode.window.activeTextEditor?.document;
  // Only files of the workspace count: a dependency's source opened with Go to Definition
  // lives in cargo's registry, and its crate is not the project.
  const activeScope = active?.uri.scheme === "file" ? vscode.workspace.getWorkspaceFolder(active.uri) : undefined;
  if (active !== undefined && activeScope !== undefined && active.languageId === "rust") {
    const scope = activeScope;
    const manifest = nearestManifest(path.dirname(active.uri.fsPath), scope.uri.fsPath);
    if (manifest !== undefined) {
      return { manifest, scope };
    }
  }
  const folders = folder !== undefined ? [folder] : (vscode.workspace.workspaceFolders ?? []);
  for (const candidate of folders) {
    const manifest = path.join(candidate.uri.fsPath, "Cargo.toml");
    if (isFile(manifest)) {
      return { manifest, scope: candidate };
    }
  }
  const pattern = folder !== undefined ? new vscode.RelativePattern(folder, "**/Cargo.toml") : "**/Cargo.toml";
  const found = await vscode.workspace.findFiles(pattern, "**/{target,node_modules,.git}/**", 200);
  if (found.length === 0) {
    throw new UserError("There is no Cargo.toml in this workspace. Create a project with `rustnet new console`.");
  }
  const items = found
    .map((uri) => ({ label: vscode.workspace.asRelativePath(uri, true), uri }))
    .sort((a, b) => a.label.localeCompare(b.label));
  const picked =
    items.length === 1 ? items[0] : await vscode.window.showQuickPick(items, { placeHolder: "Select a project" });
  if (picked === undefined) {
    throw new Cancelled();
  }
  return { manifest: picked.uri.fsPath, scope: vscode.workspace.getWorkspaceFolder(picked.uri) };
}

/** The nearest Cargo.toml at or above `dir`, not going above `stopAt`. */
function nearestManifest(dir: string, stopAt: string | undefined): string | undefined {
  for (let current = dir; ; current = path.dirname(current)) {
    const manifest = path.join(current, "Cargo.toml");
    if (isFile(manifest)) {
      return manifest;
    }
    if (current === stopAt || path.dirname(current) === current) {
      return undefined;
    }
  }
}

/** What a launch configuration asks for. */
export interface TargetRequest {
  readonly bin?: string;
  readonly example?: string;
  readonly test?: string;
  readonly lib?: boolean;
  readonly package?: string;
}

/**
 * The target to debug: the one the configuration names, else the only
 * executable, else one the user picks. `kinds` limits the choice (Run only
 * runs executables).
 */
export async function chooseTarget(
  metadata: CargoMetadata,
  manifest: string,
  request: TargetRequest,
  kinds: readonly TargetKind[] = ["bin", "example", "test", "lib"],
): Promise<TargetSelector> {
  const all = debuggableTargets(metadata);
  // Prefer the package whose manifest was chosen when the project is a workspace member.
  const own = metadata.packages.find((p) => samePath(p.manifestPath, manifest));
  const inPackage = (t: TargetSelector) =>
    request.package !== undefined
      ? t.package === undefined || t.package === request.package
      : own === undefined || t.package === undefined || t.package === own.name;
  const named: [TargetKind, string | undefined][] = [
    ["bin", request.bin],
    ["example", request.example],
    ["test", request.test],
  ];
  for (const [kind, name] of named) {
    if (name !== undefined) {
      const match = all.find((t) => t.kind === kind && t.name === name && inPackage(t));
      if (match === undefined) {
        throw new UserError(`The project has no ${kind} target named '${name}'.`);
      }
      return match;
    }
  }
  if (request.lib === true) {
    const lib = all.find((t) => t.kind === "lib" && inPackage(t));
    if (lib === undefined) {
      throw new UserError("The project has no library with unit tests.");
    }
    return lib;
  }
  const candidates = all.filter((t) => kinds.includes(t.kind) && inPackage(t));
  const bins = candidates.filter((t) => t.kind === "bin");
  if (bins.length === 1 && bins[0] !== undefined) {
    return bins[0];
  }
  if (candidates.length === 0) {
    throw new UserError(
      kinds.length === 1 && kinds[0] === "bin"
        ? "The project has no executable to run."
        : "The project has nothing to debug (no executables, examples or tests).",
    );
  }
  if (candidates.length === 1 && candidates[0] !== undefined) {
    return candidates[0];
  }
  const picked = await vscode.window.showQuickPick(
    candidates.map((t) => ({ label: describeTarget(t), description: t.kind, target: t })),
    { placeHolder: "Select what to run" },
  );
  if (picked === undefined) {
    throw new Cancelled();
  }
  return picked.target;
}

function samePath(a: string, b: string): boolean {
  const norm = (p: string) => (process.platform === "win32" ? path.resolve(p).toLowerCase() : path.resolve(p));
  return norm(a) === norm(b);
}

function isFile(p: string): boolean {
  try {
    return fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

function isDirectory(p: string): boolean {
  try {
    return fs.statSync(p).isDirectory();
  } catch {
    return false;
  }
}

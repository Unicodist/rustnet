// Building a target for debugging, in a task terminal, with its diagnostics
// in the Problems panel.

import * as vscode from "vscode";

import { describeTarget } from "./core/cargo";
import type { Diagnostic as CargoDiagnostic, TargetSelector } from "./core/cargo";
import { describeExit } from "./core/proc";
import type { Services } from "./services";
import { Cancelled, UserError } from "./services";
import { runInTaskTerminal } from "./taskRunner";
import type { Toolchain } from "./toolchains/toolchain";

/** Builds `selector` and returns the executable's host path. */
export async function buildForDebug(
  services: Services,
  toolchain: Toolchain,
  options: {
    scope: vscode.WorkspaceFolder | undefined;
    manifest: string;
    workspaceRoot: string;
    selector: TargetSelector;
    configuration: string;
    cargoArgs: readonly string[];
    token: vscode.CancellationToken;
  },
): Promise<string> {
  const label = `build ${describeTarget(options.selector)}`;
  const outcome = await runInTaskTerminal(
    label,
    options.scope,
    async (write, token) => {
      const result = await toolchain.build({
        manifest: options.manifest,
        workspaceRoot: options.workspaceRoot,
        selector: options.selector,
        configuration: options.configuration,
        cargoArgs: options.cargoArgs,
        write,
        token,
      });
      return { value: result, exitCode: result.exit.code ?? 1 };
    },
    options.token,
  );
  publishDiagnostics(services.diagnostics, outcome.result.diagnostics, outcome.resolveDiagnosticPath);
  if (options.token.isCancellationRequested) {
    throw new Cancelled();
  }
  if (outcome.exit.code !== 0) {
    throw new UserError(`The build failed (${describeExit(outcome.exit)}). See the terminal and the Problems panel.`, [
      { title: "Show Problems", run: () => vscode.commands.executeCommand("workbench.actions.view.problems") },
    ]);
  }
  if (outcome.executable === undefined) {
    throw new UserError(`The build succeeded but produced no executable for ${describeTarget(options.selector)}.`);
  }
  return outcome.executable;
}

/** Replaces the collection's contents with a build's diagnostics. */
export function publishDiagnostics(
  collection: vscode.DiagnosticCollection,
  diagnostics: readonly CargoDiagnostic[],
  resolvePath: (fileName: string) => string,
): void {
  const byFile = new Map<string, vscode.Diagnostic[]>();
  for (const diagnostic of diagnostics) {
    const primary = diagnostic.spans.find((s) => s.isPrimary);
    if (primary === undefined) {
      continue; // "aborting due to ..." and other summaries.
    }
    const file = resolvePath(primary.fileName);
    const result = new vscode.Diagnostic(toRange(primary), diagnostic.message, severity(diagnostic.level));
    result.source = "rustc";
    if (diagnostic.code !== undefined) {
      result.code = diagnostic.code;
    }
    const related: vscode.DiagnosticRelatedInformation[] = [];
    for (const span of diagnostic.spans) {
      if (span !== primary && span.label !== undefined) {
        related.push(
          new vscode.DiagnosticRelatedInformation(
            new vscode.Location(vscode.Uri.file(resolvePath(span.fileName)), toRange(span)),
            span.label,
          ),
        );
      }
    }
    for (const child of diagnostic.children) {
      const span = child.spans.find((s) => s.isPrimary) ?? child.spans[0];
      const location = new vscode.Location(
        vscode.Uri.file(span === undefined ? file : resolvePath(span.fileName)),
        toRange(span ?? primary),
      );
      related.push(new vscode.DiagnosticRelatedInformation(location, `${child.level}: ${child.message}`));
    }
    result.relatedInformation = related;
    const list = byFile.get(file) ?? [];
    list.push(result);
    byFile.set(file, list);
  }
  collection.clear();
  for (const [file, list] of byFile) {
    collection.set(vscode.Uri.file(file), list);
  }
}

function toRange(span: { lineStart: number; columnStart: number; lineEnd: number; columnEnd: number }): vscode.Range {
  return new vscode.Range(
    Math.max(span.lineStart - 1, 0),
    Math.max(span.columnStart - 1, 0),
    Math.max(span.lineEnd - 1, 0),
    Math.max(span.columnEnd - 1, 0),
  );
}

function severity(level: string): vscode.DiagnosticSeverity {
  if (level.startsWith("error")) {
    return vscode.DiagnosticSeverity.Error;
  }
  if (level === "warning") {
    return vscode.DiagnosticSeverity.Warning;
  }
  return level === "note" || level === "help" ? vscode.DiagnosticSeverity.Hint : vscode.DiagnosticSeverity.Information;
}

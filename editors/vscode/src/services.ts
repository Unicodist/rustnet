// Things shared across the extension.

import * as vscode from "vscode";

export interface Services {
  readonly output: vscode.LogOutputChannel;
  /** Per-user storage for derived files (debug image Dockerfile, copied formatters). */
  readonly storage: vscode.Uri;
  readonly diagnostics: vscode.DiagnosticCollection;
}

/** A button on an error notification. */
export interface ErrorAction {
  readonly title: string;
  run(): unknown;
}

/** An error to show to the user as it is, with optional buttons that fix it. */
export class UserError extends Error {
  constructor(
    message: string,
    readonly actions: readonly ErrorAction[] = [],
  ) {
    super(message);
  }
}

/** Raised when the user dismissed a prompt or cancelled; nothing to report. */
export class Cancelled extends Error {
  constructor() {
    super("cancelled");
  }
}

/** Shows an error (with its buttons) and logs it. */
export async function reportError(services: Services, error: unknown): Promise<void> {
  if (error instanceof Cancelled) {
    return;
  }
  const message = error instanceof Error ? error.message : String(error);
  services.output.error(message);
  const actions = error instanceof UserError ? error.actions : [];
  const titles = [...actions.map((a) => a.title), "Show Output"];
  const choice = await vscode.window.showErrorMessage(firstLine(message), ...titles);
  if (choice === "Show Output") {
    services.output.show(true);
  } else {
    await actions.find((a) => a.title === choice)?.run();
  }
}

function firstLine(message: string): string {
  const lines = message.split("\n");
  return lines.length > 1 ? `${lines[0]} (see the rustnet output for details)` : message;
}

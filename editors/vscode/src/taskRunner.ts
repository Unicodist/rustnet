// Running work in VS Code task terminals.

import * as vscode from "vscode";

/** Executes a task and resolves with its process's exit code (`undefined` when it had none). */
export async function runTaskToCompletion(task: vscode.Task): Promise<number | undefined> {
  return new Promise<number | undefined>((resolve, reject) => {
    let execution: vscode.TaskExecution | undefined;
    const disposables: vscode.Disposable[] = [];
    let settled = false;
    const finish = (code: number | undefined) => {
      if (settled) {
        return;
      }
      settled = true;
      for (const d of disposables) {
        d.dispose();
      }
      resolve(code);
    };
    disposables.push(
      vscode.tasks.onDidEndTaskProcess((e) => {
        if (e.execution === execution) {
          finish(e.exitCode);
        }
      }),
      vscode.tasks.onDidEndTask((e) => {
        // A task whose process never started (or a custom execution) ends without a process event.
        if (e.execution === execution) {
          setTimeout(() => finish(undefined), 0);
        }
      }),
    );
    vscode.tasks.executeTask(task).then(
      (e) => (execution = e),
      (e: unknown) => {
        for (const d of disposables) {
          d.dispose();
        }
        reject(e instanceof Error ? e : new Error(String(e)));
      },
    );
  });
}

let runs = 0;

/**
 * Runs `work` as a task whose terminal shows what it writes, so builds for
 * debugging appear in the Terminal panel like any other build. Closing the
 * terminal or pressing Ctrl+C cancels the token. Resolves with what `work`
 * returns.
 */
export function runInTaskTerminal<T>(
  label: string,
  scope: vscode.WorkspaceFolder | undefined,
  work: (write: (text: string) => void, token: vscode.CancellationToken) => Promise<{ value: T; exitCode: number }>,
  outerToken?: vscode.CancellationToken,
): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let opened = false;
    const execution = new vscode.CustomExecution(() => {
      opened = true;
      return Promise.resolve(new WorkTerminal(work, outerToken, resolve, reject));
    });
    // A unique definition, so a second build of the same target isn't refused as "already active".
    const task = new vscode.Task(
      { type: "rustnet", command: label, run: ++runs },
      scope ?? vscode.TaskScope.Workspace,
      label,
      "rustnet",
      execution,
    );
    task.presentationOptions = {
      reveal: vscode.TaskRevealKind.Always,
      clear: true,
      panel: vscode.TaskPanelKind.Dedicated,
    };
    task.group = vscode.TaskGroup.Build;
    let started: vscode.TaskExecution | undefined;
    const ended = vscode.tasks.onDidEndTask((e) => {
      if (e.execution === started) {
        ended.dispose();
        if (!opened) {
          reject(new Error(`VS Code did not run the task "${label}".`));
        }
      }
    });
    vscode.tasks.executeTask(task).then(
      (e) => (started = e),
      (e: unknown) => {
        ended.dispose();
        reject(e instanceof Error ? e : new Error(String(e)));
      },
    );
  });
}

class WorkTerminal<T> implements vscode.Pseudoterminal {
  private readonly writeEmitter = new vscode.EventEmitter<string>();
  private readonly closeEmitter = new vscode.EventEmitter<number>();
  readonly onDidWrite = this.writeEmitter.event;
  readonly onDidClose = this.closeEmitter.event;
  private readonly cancellation = new vscode.CancellationTokenSource();
  private outerSubscription: vscode.Disposable | undefined;

  constructor(
    private readonly work: (
      write: (text: string) => void,
      token: vscode.CancellationToken,
    ) => Promise<{ value: T; exitCode: number }>,
    outerToken: vscode.CancellationToken | undefined,
    private readonly resolve: (value: T) => void,
    private readonly reject: (error: Error) => void,
  ) {
    this.outerSubscription = outerToken?.onCancellationRequested(() => this.cancellation.cancel());
  }

  open(): void {
    const write = (text: string) => this.writeEmitter.fire(text.replace(/\r?\n/g, "\r\n"));
    this.work(write, this.cancellation.token).then(
      ({ value, exitCode }) => {
        this.finish();
        this.closeEmitter.fire(exitCode);
        this.resolve(value);
      },
      (e: unknown) => {
        this.finish();
        const error = e instanceof Error ? e : new Error(String(e));
        write(`\n${error.message}\n`);
        this.closeEmitter.fire(1);
        this.reject(error);
      },
    );
  }

  handleInput(data: string): void {
    if (data === "\x03") {
      this.cancellation.cancel();
    }
  }

  close(): void {
    this.cancellation.cancel();
  }

  private finish(): void {
    this.outerSubscription?.dispose();
    this.outerSubscription = undefined;
  }
}

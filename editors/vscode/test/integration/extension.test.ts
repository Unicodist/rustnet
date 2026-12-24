// Runs inside VS Code (npm run test:integration) with CodeLLDB installed and
// test/fixtures/hello open. RUSTNET_CLI names the rustnet executable to use;
// RUSTNET_TEST_CONTAINER=docker|podman also debugs in a container.

import * as assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";

import * as vscode from "vscode";

const EXTENSION_ID = "rustnet.rustnet-vscode";

function folder(): vscode.WorkspaceFolder {
  const first = vscode.workspace.workspaceFolders?.[0];
  assert.ok(first, "the fixture folder is open");
  return first;
}

async function configure(values: Record<string, unknown>): Promise<void> {
  const config = vscode.workspace.getConfiguration("rustnet");
  for (const [key, value] of Object.entries(values)) {
    await config.update(key, value, vscode.ConfigurationTarget.Global);
  }
}

/** Starts a rustnet configuration and waits for its CodeLLDB session to stop at line 4 and then end. */
async function debugToBreakpoint(config: vscode.DebugConfiguration, timeoutMs: number): Promise<{ total: string }> {
  const main = vscode.Uri.file(path.join(folder().uri.fsPath, "src", "main.rs"));
  const breakpoint = new vscode.SourceBreakpoint(new vscode.Location(main, new vscode.Position(3, 0)));
  vscode.debug.addBreakpoints([breakpoint]);
  const disposables: vscode.Disposable[] = [];
  try {
    return await new Promise<{ total: string }>((resolve, reject) => {
      const timer = setTimeout(() => {
        const terminals = vscode.window.terminals.map((t) => t.name).join(", ");
        const session = vscode.debug.activeDebugSession;
        reject(
          new Error(
            `the debug session did not finish in time (stopped at breakpoint: ${total ?? "no"}; ` +
              `active session: ${session === undefined ? "none" : `${session.type} ${session.name}`}; terminals: ${terminals})`,
          ),
        );
      }, timeoutMs);
      let total: string | undefined;
      let sessionStarted = false;
      const fail = (error: Error) => {
        clearTimeout(timer);
        reject(error);
      };
      disposables.push(
        vscode.debug.registerDebugAdapterTrackerFactory("lldb", {
          createDebugAdapterTracker(session) {
            sessionStarted = true;
            let startRequest: number | undefined;
            return {
              onWillReceiveMessage: (message: { command?: string; seq?: number }) => {
                console.log(`[dap ->] ${JSON.stringify(message)}`);
                if (message.command === "launch" || message.command === "attach") {
                  startRequest = message.seq;
                }
              },
              onError: (error: Error) => console.log(`[dap error] ${error.message}`),
              onExit: (code: number | undefined) => console.log(`[dap exit] ${String(code)}`),
              onDidSendMessage: (message: {
                type?: string;
                event?: string;
                request_seq?: number;
                success?: boolean;
                message?: string;
                body?: { threadId?: number; reason?: string };
              }) => {
                console.log(`[dap <-] ${JSON.stringify(message).slice(0, 500)}`);
                // VS Code reports no terminated session when a session fails to start.
                if (message.type === "response" && message.request_seq === startRequest && message.success === false) {
                  fail(new Error(`CodeLLDB could not start the session: ${message.message ?? "no message"}`));
                  return;
                }
                if (message.type !== "event" || message.event !== "stopped" || message.body?.reason !== "breakpoint") {
                  return;
                }
                const threadId = message.body.threadId ?? 1;
                void (async () => {
                  try {
                    const stack = (await session.customRequest("stackTrace", { threadId, levels: 1 })) as {
                      stackFrames: { id: number }[];
                    };
                    const frameId = stack.stackFrames[0]?.id;
                    const result = (await session.customRequest("evaluate", {
                      expression: "total",
                      frameId,
                      context: "watch",
                    })) as { result: string };
                    total = result.result;
                    vscode.debug.removeBreakpoints([breakpoint]);
                    await session.customRequest("continue", { threadId });
                  } catch (e) {
                    fail(e instanceof Error ? e : new Error(String(e)));
                  }
                })();
              },
            };
          },
        }),
        vscode.debug.onDidTerminateDebugSession((session) => {
          if (session.type === "lldb") {
            if (total === undefined) {
              fail(new Error("the session ended without stopping at the breakpoint"));
            } else {
              clearTimeout(timer);
              resolve({ total });
            }
          }
        }),
      );
      vscode.debug.startDebugging(folder(), config).then(() => {
        // By now rustnet has built the program and started CodeLLDB, or reported why it couldn't.
        if (!sessionStarted) {
          fail(new Error("rustnet did not start a CodeLLDB session; see the errors logged above"));
        }
      }, fail);
    });
  } finally {
    vscode.debug.removeBreakpoints([breakpoint]);
    for (const d of disposables) {
      d.dispose();
    }
  }
}

suite("rustnet extension", () => {
  suiteSetup(async function () {
    this.timeout(120_000);
    const cli = process.env.RUSTNET_CLI;
    assert.ok(cli !== undefined && fs.existsSync(cli), "RUSTNET_CLI names the rustnet executable");
    await configure({ "cli.path": cli, toolchain: "cli" });
    await vscode.extensions.getExtension(EXTENSION_ID)?.activate();
  });

  test("registers its commands", async () => {
    const commands = await vscode.commands.getCommands(true);
    for (const id of ["rustnet.selectToolchain", "rustnet.run", "rustnet.debug", "rustnet.build", "rustnet.test"]) {
      assert.ok(commands.includes(id), id);
    }
  });

  test("provides build, run, test and clean tasks that run the CLI", async () => {
    const tasks = await vscode.tasks.fetchTasks({ type: "rustnet" });
    const names = tasks.map((t) => t.name).sort();
    assert.deepEqual(names, ["build", "clean", "run", "test"]);
    const build = tasks.find((t) => t.name === "build");
    assert.ok(build?.execution instanceof vscode.ProcessExecution);
    assert.equal(build.execution.process, process.env.RUSTNET_CLI);
    assert.deepEqual(build.execution.args, ["build", path.join(folder().uri.fsPath, "Cargo.toml"), "-c", "Debug"]);
  });

  test("debugs with the CLI's Rust", async function () {
    this.timeout(300_000);
    const { total } = await debugToBreakpoint(
      { type: "rustnet", request: "launch", name: "cli", project: "${workspaceFolder}", bin: "hello" },
      280_000,
    );
    assert.equal(total, "10");
  });

  test("debugs in a container", async function () {
    const engine = process.env.RUSTNET_TEST_CONTAINER;
    if (engine === undefined) {
      this.skip();
    }
    this.timeout(1_800_000);
    await configure({
      "container.engine": engine,
      "container.image": process.env.RUSTNET_TEST_IMAGE ?? "docker.io/library/rust:1",
    });
    const { total } = await debugToBreakpoint(
      { type: "rustnet", request: "launch", name: "container", project: "${workspaceFolder}", toolchain: "container" },
      1_780_000,
    );
    assert.equal(total, "10");
  });
});

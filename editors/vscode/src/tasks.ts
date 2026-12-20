// The `rustnet` task type (build, run, test, clean) and the commands that run them.

import * as fs from "node:fs";
import * as path from "node:path";

import * as vscode from "vscode";

import { chooseTarget, resolveProject } from "./projects";
import type { Services } from "./services";
import * as settings from "./settings";
import { createToolchain, resolveKind, taskProcess } from "./toolchains";
import type { TaskCommand } from "./toolchains/toolchain";

export const TASK_TYPE = "rustnet";

interface RustnetTaskDefinition extends vscode.TaskDefinition {
  command: TaskCommand;
  project?: string;
  bin?: string;
  configuration?: string;
  args?: string[];
  toolchain?: string;
}

const COMMANDS: readonly TaskCommand[] = ["build", "run", "test", "clean"];

export class RustnetTaskProvider implements vscode.TaskProvider {
  constructor(private readonly services: Services) {}

  async provideTasks(): Promise<vscode.Task[]> {
    const tasks: vscode.Task[] = [];
    for (const folder of vscode.workspace.workspaceFolders ?? []) {
      if (!fs.existsSync(path.join(folder.uri.fsPath, "Cargo.toml"))) {
        continue;
      }
      for (const command of COMMANDS) {
        try {
          tasks.push(await createTask({ type: TASK_TYPE, command }, folder));
        } catch (e) {
          this.services.output.warn(
            `rustnet ${command} task unavailable: ${e instanceof Error ? e.message : String(e)}`,
          );
          break;
        }
      }
    }
    return tasks;
  }

  async resolveTask(task: vscode.Task): Promise<vscode.Task | undefined> {
    const definition = task.definition as RustnetTaskDefinition;
    if (!COMMANDS.includes(definition.command)) {
      return undefined; // rustnet's own internal tasks run as they are.
    }
    const scope = typeof task.scope === "object" ? task.scope : undefined;
    return createTask(definition, scope, task);
  }
}

/** A task for a definition, with its process worked out for the current toolchain. */
export async function createTask(
  definition: RustnetTaskDefinition,
  scope: vscode.WorkspaceFolder | undefined,
  template?: vscode.Task,
): Promise<vscode.Task> {
  const base = scope?.uri.fsPath ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? process.cwd();
  const project = path.resolve(base, substitute(definition.project ?? ".", scope));
  const manifest = project.endsWith(".toml") ? project : path.join(project, "Cargo.toml");
  const kind = resolveKind(definition.toolchain, scope);
  const spec = await taskProcess(kind, scope, {
    command: definition.command,
    manifest,
    bin: definition.bin,
    configuration: definition.configuration ?? settings.configuration(scope),
    args: (definition.args ?? []).map((a) => substitute(a, scope)),
  });
  const execution = new vscode.ProcessExecution(spec.command, spec.args, { cwd: spec.cwd });
  const name = template?.name ?? definition.command;
  const task = new vscode.Task(definition, scope ?? vscode.TaskScope.Workspace, name, TASK_TYPE, execution, [
    "$rustnet",
  ]);
  if (definition.command === "build") {
    task.group = vscode.TaskGroup.Build;
  } else if (definition.command === "test") {
    task.group = vscode.TaskGroup.Test;
  } else if (definition.command === "clean") {
    task.group = vscode.TaskGroup.Clean;
  }
  if (definition.command === "run") {
    task.isBackground = false;
    task.presentationOptions = { focus: true };
  }
  return task;
}

/** `${workspaceFolder}` in task values (VS Code substitutes them only in tasks.json). */
function substitute(value: string, scope: vscode.WorkspaceFolder | undefined): string {
  return scope === undefined ? value : value.replace(/\$\{workspaceFolder\}/g, scope.uri.fsPath);
}

/** The Run, Build and Test commands: pick the project (and executable), then run the task. */
export async function runCommandTask(services: Services, command: TaskCommand): Promise<void> {
  const project = await resolveProject(undefined, undefined);
  const scope = project.scope;
  const definition: RustnetTaskDefinition = {
    type: TASK_TYPE,
    command,
    project: project.manifest,
  };
  if (command === "run") {
    const kind = resolveKind(undefined, scope);
    // Reading the project needs the toolchain; that also gets installing or pulling out of the way first.
    const toolchain = await createToolchain(kind, services, scope, project.manifest, path.dirname(project.manifest));
    const metadata = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Window, title: "rustnet: reading the project" },
      (_, token) => toolchain.metadata(project.manifest, token),
    );
    const target = await chooseTarget(metadata, project.manifest, {}, ["bin"]);
    definition.bin = target.name;
  }
  const task = await createTask(definition, scope);
  await vscode.tasks.executeTask(task);
}

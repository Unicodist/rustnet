// The status bar item showing (and switching) the toolchain.

import * as vscode from "vscode";

import { shortImageName } from "./toolchains/container";
import * as settings from "./settings";

export class ToolchainStatus implements vscode.Disposable {
  private readonly item = vscode.window.createStatusBarItem("rustnet.toolchain", vscode.StatusBarAlignment.Left, 0);
  private readonly subscriptions: vscode.Disposable[] = [];

  constructor() {
    this.item.name = "rustnet Toolchain";
    this.item.command = "rustnet.selectToolchain";
    this.subscriptions.push(
      vscode.workspace.onDidChangeConfiguration((e) => {
        if (e.affectsConfiguration("rustnet")) {
          this.update();
        }
      }),
      vscode.window.onDidChangeActiveTextEditor(() => this.update()),
    );
    this.update();
  }

  private update(): void {
    const uri = vscode.window.activeTextEditor?.document.uri;
    const scope = uri === undefined ? undefined : vscode.workspace.getWorkspaceFolder(uri);
    const kind = settings.toolchainKind(scope);
    if (kind === "container") {
      const container = settings.containerSettings(scope);
      const engine = container.engine === "podman" ? "Podman" : "Docker";
      this.item.text = `$(package) rustnet: ${engine}`;
      this.item.tooltip = `rustnet builds, runs and debugs in ${engine} with ${shortImageName(container.image)}. Click to change.`;
    } else {
      this.item.text = "$(tools) rustnet: CLI";
      this.item.tooltip = "rustnet builds, runs and debugs with the rustnet CLI's Rust. Click to change.";
    }
    this.item.show();
  }

  dispose(): void {
    this.item.dispose();
    for (const subscription of this.subscriptions) {
      subscription.dispose();
    }
  }
}

/** Lets the user pick the CLI's Rust, Docker or Podman. */
export async function selectToolchain(): Promise<void> {
  const current = settings.toolchainKind();
  const engine = settings.containerSettings().engine;
  const items: (vscode.QuickPickItem & { apply: () => Promise<void> })[] = [
    {
      label: "$(tools) rustnet CLI",
      description: current === "cli" ? "current" : undefined,
      detail: "Your own Rust if you have it, otherwise the CLI's private copy.",
      apply: () => settings.setToolchainKind("cli"),
    },
    {
      label: "$(package) Docker container",
      description: current === "container" && engine === "docker" ? "current" : undefined,
      detail: `Build, run and debug inside ${shortImageName(settings.containerSettings().image)} with Docker.`,
      apply: async () => {
        await settings.setContainerEngine("docker");
        await settings.setToolchainKind("container");
      },
    },
    {
      label: "$(package) Podman container",
      description: current === "container" && engine === "podman" ? "current" : undefined,
      detail: `Build, run and debug inside ${shortImageName(settings.containerSettings().image)} with Podman.`,
      apply: async () => {
        await settings.setContainerEngine("podman");
        await settings.setToolchainKind("container");
      },
    },
  ];
  const picked = await vscode.window.showQuickPick(items, {
    placeHolder: "Where should rustnet build, run and debug?",
  });
  await picked?.apply();
}

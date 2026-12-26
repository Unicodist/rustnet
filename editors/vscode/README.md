# rustnet for Visual Studio Code

Run and debug [rustnet](https://github.com/Unicodist/rustnet) apps from VS Code, the way the C# Dev Kit runs .NET
apps. You choose where your code builds and runs:

- **rustnet CLI**: the Rust that the `rustnet` command uses. That is your own Rust install if you have one, otherwise
  the private copy the CLI installs for itself (nothing else on the machine changes).
- **Container**: Rust inside a Docker or Podman container. Nothing but the container engine is needed on your machine,
  and the build matches the Linux image you deploy.

Debugging goes through [CodeLLDB](https://marketplace.visualstudio.com/items?itemName=vadimcn.vscode-lldb), which VS
Code installs with this extension. Breakpoints, stepping, watches and Rust's pretty-printers for `String`, `Vec`,
`HashMap` and friends work with both toolchains.

## Do I need this to debug Rust?

Plain Rust projects can already be debugged with CodeLLDB when Rust is installed. This extension adds what CodeLLDB
can't do on its own:

- it finds the rustnet CLI's private Rust (which isn't on `PATH`), so machines that only have `npm i -g @rustnet/cli`
  can debug,
- it builds and runs the program **inside a container** and attaches the debugger to it there,
- it gives rustnet projects `dotnet`-style Run, Debug, Build and Test commands and tasks.

## Getting started

1. Install the rustnet CLI: `npm install -g @rustnet/cli` (or `cargo install --path crates/cli` from the repository).
2. Open a folder with a rustnet project (`rustnet new console -n HelloApp`).
3. Pick the toolchain from the status bar item (**rustnet: CLI**, **rustnet: Docker** or **rustnet: Podman**), or with
   **rustnet: Select Toolchain**.
4. Press **F5** with a Rust file open, or run **rustnet: Debug Project**. **Ctrl+F5** runs without debugging.

The first container debug session derives a debugging image from your Rust image (adding `lldb-server`), which takes
a minute once per image.

## Launch configurations

Add a `rustnet` configuration to `.vscode/launch.json` to pick the target, arguments or toolchain:

```jsonc
{
  "type": "rustnet",
  "request": "launch",
  "name": "Debug HelloApp",
  "project": "${workspaceFolder}", // folder or Cargo.toml
  "bin": "hello-app", // or "example", "test" (integration test), or "lib": true for unit tests
  "args": ["--port", "8080"],
  "env": { "DOTNET_ENVIRONMENT": "Development" }, // read by the generic host
  "configuration": "Debug", // Release, or a custom cargo profile
  "cargoArgs": ["--features", "tracing"],
  "toolchain": "container", // overrides rustnet.toolchain
  "lldb": { "terminal": "integrated" }, // any other CodeLLDB attributes
}
```

Without a `bin`, rustnet debugs the project's only executable, or asks which one.

## Settings

| Setting                        | Default                    | What it does                                                              |
| ------------------------------ | -------------------------- | ------------------------------------------------------------------------- |
| `rustnet.toolchain`            | `cli`                      | `cli` or `container`.                                                     |
| `rustnet.cli.path`             | (search `PATH`)            | The `rustnet` executable.                                                 |
| `rustnet.container.engine`     | `docker`                   | `docker` or `podman`.                                                     |
| `rustnet.container.enginePath` | (search `PATH`)            | The `docker`/`podman` executable.                                         |
| `rustnet.container.image`      | `docker.io/library/rust:1` | The Rust image. Use a full name so Podman doesn't ask for a registry.     |
| `rustnet.container.runArgs`    | `[]`                       | Extra `run` arguments, such as `["-p", "8080:8080"]` to reach a web app.  |
| `rustnet.container.buildArgs`  | `[]`                       | Extra `build` arguments for the debugging image, such as a proxy setting. |
| `rustnet.container.env`        | `{}`                       | Environment variables inside the container.                               |
| `rustnet.configuration`        | `Debug`                    | The configuration for Run, Debug, Build and Test.                         |

## Tasks

The `rustnet` task type runs `build`, `run`, `test` and `clean` with the selected toolchain, and appears under
**Terminal > Run Task**:

```jsonc
{ "type": "rustnet", "command": "run", "args": ["--port", "8080"], "configuration": "Release" }
```

## How container debugging works

- Your project's folder is mounted into the container at the same path on Linux and macOS (under `/workspaces/` on
  Windows), so file paths in build output and debug info match your editor's.
- Container builds go to `target/rustnet-container`, next to (not mixed with) your host builds. Cargo's download cache
  is a shared `rustnet-cargo-home` volume; on Linux with a rootful engine, builds run as your user (so you own the
  output) and the cache lives in `target/rustnet-container/cargo-home` instead. A toolchain pinned with
  `rust-toolchain.toml` is then installed into `target/rustnet-container/rustup-home`, since the image's own rustup
  folder belongs to root.
- For debugging, the program starts in a container under `lldb-server`, in a terminal named after the session, and
  CodeLLDB connects to it through a port published on `127.0.0.1` only. The container is removed when the session
  ends; **Restart** reconnects to a fresh run of the same build. Start the session again (F5) to rebuild.
- **rustnet: Remove Container Images, Caches and Debug Containers** removes everything rustnet created in the engine.

The debugging image needs a package manager to install `lldb` (`apt-get`, `apk`, `dnf`, `microdnf` or `zypper`), or
an image that already has `lldb-server`.

## Requirements

- VS Code 1.90 or newer, and CodeLLDB (installed automatically).
  CodeLLDB downloads its debugger from GitHub when it first starts, so the first debug session needs a connection.
- For the CLI toolchain: a rustnet CLI that has `rustnet sdk env` (added together with this extension).
  On Linux and macOS, Rust also needs the system's C linker (`build-essential`, or Xcode's Command Line Tools).
- For containers: Docker or Podman, running.

## Building the extension

```sh
cd editors/vscode
npm ci
npm test            # unit tests
npm run lint
npm run package     # rustnet-vscode.vsix
code --install-extension rustnet-vscode.vsix
```

`npm run test:integration` runs the extension in VS Code (set `RUSTNET_CLI` to a `rustnet` executable) with the
CodeLLDB version that `test/integration/codelldb.mjs` pins, and
`RUSTNET_E2E_IMAGE=docker.io/library/rust:1 npm run test:e2e` checks container debugging against Docker and the
host's `lldb`. The extension is not published to the Marketplace.

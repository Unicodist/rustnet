# rustnet CLI

The command-line tool for [rustnet](https://github.com/Unicodist/rustnet), the
.NET-style framework for Rust. It works like the `dotnet` CLI.

```sh
npm install -g @rustnet/cli

rustnet new console -n HelloApp
cd HelloApp
rustnet run
```

You don't need to install Rust first. If the machine already has Rust (`cargo`
on `PATH`, or in `~/.cargo`), rustnet uses it and never changes it. If not,
the first command that needs it installs a private copy of the stable Rust
toolchain inside this npm package's own folder. That copy changes nothing else
on the machine: no `PATH` or shell profile edits, and its download cache lives
in the same folder. `npm uninstall -g @rustnet/cli` removes it all.

## Commands

| Command | What it does | dotnet equivalent |
|---|---|---|
| `rustnet new <template>` | Create a project: `console`, `classlib`, `worker`, `web`, `webapi`, `desktop` or `gitignore`. `rustnet new list` shows them. | `dotnet new` |
| `rustnet build` | Build the project. | `dotnet build` |
| `rustnet run [-- <args>]` | Build and run the project. | `dotnet run` |
| `rustnet test [--filter <text>]` | Build and run the tests. | `dotnet test` |
| `rustnet publish [-o <dir>]` | Build in Release and copy the executables to a folder. | `dotnet publish` |
| `rustnet pack [-o <dir>]` | Package a library as a `.crate` file. | `dotnet pack` |
| `rustnet clean` | Delete build output. | `dotnet clean` |
| `rustnet restore` | Download the project's packages. | `dotnet restore` |
| `rustnet format [--verify-no-changes]` | Format the code. | `dotnet format` |
| `rustnet add package <name> [-v <version>]` | Add a crates.io crate, or a .NET package rustnet implements (`System.IO`, `Microsoft.Extensions.Options`, ...). | `dotnet add package` |
| `rustnet remove package <name>` | Remove a package. | `dotnet remove package` |
| `rustnet list package` | List packages with requested and resolved versions. | `dotnet list package` |
| `rustnet add/remove/list reference <path>` | Manage project-to-project references. | `dotnet add reference` |
| `rustnet dev-certs https [--trust]` | Create (and trust) the certificate web apps use for `https://localhost`. `--check` and `--clean` too. | `dotnet dev-certs https` |
| `rustnet sdk check/install/update/uninstall` | Show or manage the Rust toolchain rustnet uses. | `dotnet sdk check` |
| `rustnet sdk env` | Print, as JSON, where that toolchain is and the environment its tools need (for editors). | — |
| `rustnet --info` | Show version and toolchain information. | `dotnet --info` |

Build commands take the dotnet options: `-c Debug|Release`, `-r <runtime>`
(a .NET runtime identifier like `linux-x64`, `win-arm64` or `osx-arm64`, or a
Rust target triple), `-v q|m|n|d|diag` and `--no-restore`. Arguments after
`--` go to the app (`run`), the test harness (`test`) or cargo (the others).

## Settings

| Environment variable | Effect |
|---|---|
| `RUSTNET_NO_AUTO_INSTALL=1` | Never install Rust automatically; report that it is missing instead. |
| `RUSTNET_TOOLCHAIN_DIR=<dir>` | Install the private Rust toolchain in a `rustnet-toolchain` folder inside `<dir>` instead. |
| `RUSTNET_BINARY_PATH=<file>` | Run this `rustnet` executable instead of the bundled one. |

If the npm folder is not writable (a global install owned by root), the
private toolchain goes in your user data folder instead (`~/.local/share/rustnet`,
`~/Library/Application Support/rustnet` or `%LOCALAPPDATA%\rustnet`). Run
`rustnet sdk uninstall` before uninstalling the CLI to remove it.

After updating the CLI, a machine without its own Rust downloads the private
toolchain again the first time it needs it.

## Platforms

Windows (x64, arm64), macOS (x64, Apple silicon) and Linux (x64, arm64; any
libc, since the executables are static). Windows machines without Visual
Studio's C++ build tools get the Rust toolchain that ships its own linker.

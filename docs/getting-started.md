# Using rustnet from source (no npm)

This guide uses rustnet straight from a clone of this repository, for example in a VS Code devcontainer, without the
npm package. The paths assume the repository is at `/workspaces/rustnet` (the devcontainer default). Change that if
yours is different.

## 0. Overview

- **There's no `.devcontainer/` folder** in the repository. Any devcontainer works if it has Rust (step 1).
- **The CLI installs from source:** `cargo install --path crates/cli`. You don't need npm for this.
- **New projects can point at your local checkout** with `rustnet new ... --rustnet-path /workspaces/rustnet`.
  Without that flag they pull rustnet from GitHub instead.

## 1. Make sure the container has Rust

Check this in the devcontainer terminal:

```sh
cargo --version   # needs Rust 1.85+ (edition 2024)
```

If it's missing, add the Rust feature to your `devcontainer.json` and rebuild the container:

```jsonc
{
  "image": "mcr.microsoft.com/devcontainers/base:ubuntu",
  "features": {
    "ghcr.io/devcontainers/features/rust:1": {},
    "ghcr.io/devcontainers/features/node:1": {} // only needed to build the VS Code extension (step 6)
  },
  "customizations": {
    "vscode": { "extensions": ["rust-lang.rust-analyzer", "vadimcn.vscode-lldb"] }
  }
}
```

If you'd rather not touch the config, you can run `curl https://sh.rustup.rs -sSf | sh -s -- -y` in the container
instead. That install is lost when the container is rebuilt.

## 2. Install the `rustnet` CLI from the repo

```sh
cd /workspaces/rustnet
cargo install --path crates/cli --locked   # puts `rustnet` in ~/.cargo/bin
rustnet --info                             # should say "Source: your own installation"
```

Because Rust is already installed, the CLI uses it as is and never downloads its own toolchain. Run the same
`cargo install` again after you pull new commits to update it.

## 3. Create a project

**Important:** don't create apps *inside* the rustnet repo folder. The repo is a Cargo workspace, so a project nested
in it fails with "current package believes it's in a workspace when it's not". Use a sibling folder:

```sh
mkdir -p ~/apps && cd ~/apps
rustnet new list                                           # console, classlib, worker, web, webapi, desktop, gitignore
rustnet new console -n HelloApp --rustnet-path /workspaces/rustnet
rustnet new worker  -n HelloHost --rustnet-path /workspaces/rustnet
```

`~/apps` is lost when the container is rebuilt. To keep the projects, put them in the repo but outside the
workspace. Create the project, then add an empty `[workspace]` table at the bottom of its `Cargo.toml`, and add
`playground/` to `.git/info/exclude` so git ignores it:

```sh
cd /workspaces/rustnet
echo "playground/" >> .git/info/exclude
rustnet new worker -n HelloHost -o playground/HelloHost --rustnet-path .
printf '\n[workspace]\n' >> playground/HelloHost/Cargo.toml
cd playground/HelloHost && rustnet restore
```

The generated `Cargo.toml` then has:

```toml
[dependencies]
rustnet = { path = "/workspaces/rustnet/crates/rustnet", features = ["hosting"] }
```

So edits you make to the framework show up in your app on the next build.

## 4. Everyday commands (same as `dotnet`)

| dotnet | rustnet |
|---|---|
| `dotnet new console -n X` | `rustnet new console -n X --rustnet-path <repo>` |
| `dotnet build` / `run` / `test` | `rustnet build` / `run` / `test` |
| `dotnet run -- --Greeter:Name=Bob` | `rustnet run -- --Greeter:Name=Bob` |
| `dotnet run --environment Development` | `rustnet run -- --environment Development` |
| `dotnet add package Microsoft.Extensions.Logging.Console` | `rustnet add package Microsoft.Extensions.Logging.Console` (turns on that rustnet feature) |
| `dotnet add package Newtonsoft.Json` | `rustnet add package serde --features derive` (any crates.io crate); `JsonSerializer` is in `rustnet::system::text::json` |
| `dotnet publish -c Release` | `rustnet publish` |
| `dotnet clean` / `format` | `rustnet clean` / `format` |

`rustnet <command> --help` lists every option.

## 5. Example: DI + configuration + options + logging + generic host

Start from `rustnet new worker -n HelloHost --rustnet-path /workspaces/rustnet`, then
`rustnet add package serde --features derive`, and replace the files below.

**appsettings.json**

```json
{
  "Logging": { "LogLevel": { "Default": "Information", "Microsoft.Hosting.Lifetime": "Information" } },
  "Greeter": { "Name": "World", "IntervalSeconds": 2 }
}
```

**src/greeter.rs**: an options class, a service interface and its implementation

```rust
use rustnet::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Bound from the "Greeter" section of appsettings.json.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct GreeterOptions {
    pub name: String,
    pub interval_seconds: u64,
}

/// `public interface IGreeter`
pub trait IGreeter: Send + Sync {
    fn greet(&self) -> Result<String>;
}

/// `class Greeter(IOptions<GreeterOptions> options) : IGreeter`
#[derive(Injectable)]
#[injectable(implements(dyn IGreeter))]
pub struct Greeter {
    options: Arc<dyn IOptions<GreeterOptions>>,
}

impl IGreeter for Greeter {
    fn greet(&self) -> Result<String> {
        Ok(format!("Hello, {}!", self.options.value()?.name))
    }
}
```

**src/worker.rs**: a `BackgroundService` with constructor injection

```rust
use crate::greeter::{GreeterOptions, IGreeter};
use rustnet::microsoft::extensions::hosting::*;
use rustnet::microsoft::extensions::logging::*;
use rustnet::prelude::*;
use std::sync::Arc;
use std::time::Duration;

#[derive(Injectable)]
pub struct Worker {
    logger: Logger<Worker>,
    greeter: Arc<dyn IGreeter>,
    options: Arc<dyn IOptions<GreeterOptions>>,
    #[inject(default)]
    base: BackgroundServiceBase,
}

impl BackgroundService for Worker {
    fn base(&self) -> &BackgroundServiceBase {
        &self.base
    }

    async fn execute_async(self: Arc<Self>, stopping_token: CancellationToken) -> Result<()> {
        let interval = Duration::from_secs(self.options.value()?.interval_seconds.max(1));
        while !stopping_token.is_cancellation_requested() {
            log_information!(self.logger, "{Greeting} at {Time}", self.greeter.greet()?, DateTimeOffset::now());
            if Task::delay_with_token(interval, &stopping_token).await.is_err() {
                break;
            }
        }
        Ok(())
    }
}
```

**src/main.rs**: the `Program.cs`

```rust
mod greeter;
mod worker;

use greeter::{Greeter, GreeterOptions, IGreeter};
use rustnet::microsoft::extensions::hosting::*;
use rustnet::prelude::*;

fn main() -> Result<()> {
    // var builder = Host.CreateApplicationBuilder(args);
    // Loads appsettings.json, appsettings.{Environment}.json, env vars and args,
    // and sets up console logging from the "Logging" section.
    let mut builder = Host::create_application_builder_with_args(std::env::args().skip(1));

    // services.AddOptions<GreeterOptions>().BindConfiguration("Greeter").Validate(...).ValidateOnStart();
    builder
        .services
        .add_options::<GreeterOptions>()
        .bind_configuration("Greeter")
        .validate_with_message(|o| !o.name.is_empty(), "Greeter:Name is required.")
        .validate_on_start();

    // services.AddSingleton<IGreeter, Greeter>(); services.AddHostedService<Worker>();
    builder
        .services
        .add_singleton::<dyn IGreeter, Greeter>()
        .add_hosted_service::<worker::Worker>();

    let host = builder.build()?;
    host.run() // Ctrl+C stops it gracefully
}
```

Run it:

```text
$ rustnet run
info: Microsoft.Hosting.Lifetime[0]
      Application started. Press Ctrl+C to shut down.
info: Microsoft.Hosting.Lifetime[0]
      Hosting environment: Production
info: hello_host::worker::Worker[0]
      Hello, World! at 12/20/2026 08:43:41 +00:00

$ rustnet run -- --Greeter:Name=Devcontainer     # command line overrides appsettings
      Hello, Devcontainer! at ...

$ rustnet run -- --Greeter:Name=                 # validate_on_start fails fast
      Hosting failed to start
      Microsoft.Extensions.Options.OptionsValidationException: Greeter:Name is required.
```

Environment variables also work, like in .NET: `GREETER__NAME=Bob rustnet run`.

There are more samples in `crates/rustnet/examples/`. Run them from the repo with, for example,
`cargo run --example configuration`, `cargo run --example logging --features logging-console`,
`cargo run --example worker_service --features hosting`, `cargo run --example web_api --features aspnetcore`,
`cargo run --example web_api_controllers --features aspnetcore` for the same API with controllers,
`cargo run --example web_api_auth --features aspnetcore-jwt-bearer`,
`cargo run --example web_api_sign_in --features aspnetcore` for a website whose users sign in,
or `cargo run --example web_api_cookies --features aspnetcore`.

### Testing a web API

`WebApplicationFactory` starts an application from its own `main` function, in memory, as in .NET. Add it for
tests only with `rustnet add package Microsoft.AspNetCore.Mvc.Testing --dev`, then write tests at the end of
`src/main.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use rustnet::system::net::http::json::HttpClientJsonExtensions;

    #[tokio::test]
    async fn forecasts_five_days() -> Result<()> {
        let factory = WebApplicationFactory::new(main);
        let client = factory.create_client()?;
        let forecast: Vec<serde_json::Value> = client.get_from_json_async("/weatherforecast").await?;
        assert_eq!(forecast.len(), 5);
        Ok(())
    }
}
```

This one also needs `cargo add --dev serde_json` and `cargo add --dev tokio --features macros,rt`.
`crates/rustnet/examples/web_api_testing.rs` shows how to replace services and settings.

## 6. HTTPS on localhost

A web app (`rustnet new webapi`) serves HTTPS on any `https://` address. On `localhost` it uses a development
certificate, which you create once per machine:

```sh
rustnet dev-certs https --trust
rustnet run -- --urls "https://localhost:5001;http://localhost:5000"
```

`--trust` makes browsers and other programs of your user accept it. On Linux it also prints the `SSL_CERT_DIR` line that
curl, OpenSSL and rustnet apps need in your shell's profile. In a devcontainer the certificate is trusted
inside the container only. To avoid the warning of the browser on your own machine, copy `localhost.pem` out of the
container with `rustnet dev-certs https --export-path localhost.pem` and trust it there.

In production, point the app at your own certificate in `appsettings.json`:

```json
{
  "Kestrel": {
    "Endpoints": {
      "Https": {
        "Url": "https://*:443",
        "Certificate": { "Path": "fullchain.pem", "KeyPath": "privkey.pem" }
      }
    }
  }
}
```

## 7. Optional: the VS Code extension (F5 debugging)

The extension lives in `editors/vscode`. Build it, together with a CLI from the same checkout (the extension calls
`rustnet sdk env`):

```sh
cd /workspaces/rustnet
cargo install --path crates/cli --locked                      # CLI with `rustnet sdk env`
cd editors/vscode
npm ci && npm run package                                     # -> rustnet-vscode.vsix
code --install-extension rustnet-vscode.vsix                  # installs into the devcontainer's VS Code server
```

Then open your app folder, keep the toolchain on **rustnet: CLI** in the status bar, and press **F5** with a `.rs`
file open. CodeLLDB (`vadimcn.vscode-lldb`) is installed with it automatically. Inside a devcontainer, use the CLI
toolchain, not the "container" one: that one needs Docker running inside the devcontainer. You don't need the
extension at all: `rustnet run` in the terminal plus rust-analyzer works fine.

## Troubleshooting

- *"current package believes it's in a workspace"*: the project is inside the repo folder. Move it out, or add
  `[workspace]` to its `Cargo.toml` (see step 3).
- *`bind_configuration` not found / "doesn't satisfy Serialize"*: options types need both `Serialize` and
  `Deserialize`.
- *`rustnet add package rustnet`* without `--rustnet-path` adds the git version. Pass
  `--rustnet-path /workspaces/rustnet` to keep it local.
- After `git pull` in the repo, run `cargo install --path crates/cli --locked` again to update the CLI.

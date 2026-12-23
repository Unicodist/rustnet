# Changelog

## 0.1.0

- Run, debug, build and test rustnet projects with the rustnet CLI's Rust or in a Rust container (Docker or Podman).
- `rustnet` launch configurations (bins, examples, integration tests, unit tests) handed to CodeLLDB, with Rust's
  pretty-printers loaded from the toolchain.
- Container debugging through `lldb-server` in a derived debugging image, with Restart support.
- `rustnet` task type, status bar toolchain picker, build diagnostics in the Problems panel.

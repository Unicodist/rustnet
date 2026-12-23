import { defineConfig } from "@vscode/test-cli";

export default defineConfig({
  files: "out/test/integration/**/*.test.js",
  workspaceFolder: "test/fixtures/hello",
  mocha: { timeout: 60000 },
  env: { RUSTNET_LOG_TO_CONSOLE: "1" },
  // CodeLLDB is a declared dependency; install it so the extension activates.
  installExtensions: ["vadimcn.vscode-lldb"],
});

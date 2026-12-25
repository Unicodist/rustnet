import * as path from "node:path";

import { defineConfig } from "@vscode/test-cli";

import { codelldbPackage } from "./test/integration/codelldb.mjs";

const codelldb = codelldbPackage(path.join(import.meta.dirname, ".vscode-test"));

export default defineConfig({
  files: "out/test/integration/**/*.test.js",
  workspaceFolder: "test/fixtures/hello",
  mocha: { timeout: 60000 },
  env: { RUSTNET_LOG_TO_CONSOLE: "1" },
  // CodeLLDB is a declared dependency, so the extension only activates with it installed. Install the
  // complete package instead of the Marketplace's (see codelldb.mjs). The path is relative because
  // vscode-test doesn't quote it for the shell on Windows.
  skipExtensionDependencies: true,
  installExtensions: [path.relative(process.cwd(), codelldb)],
});

// Fetches the complete CodeLLDB package for the tests that run inside VS Code.
//
// The CodeLLDB on the Marketplace holds no debugger. It downloads one from
// GitHub when it first starts, once, and a debug session that needs it is
// dropped when that download fails. Installing the complete package up front,
// with retries, keeps a network failure from looking like a rustnet bug.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";

const VERSION = "1.12.3";

/** SHA-256 of each platform's package (`<process.platform>-<process.arch>`) of VERSION. */
const PACKAGES = {
  "darwin-arm64": "2f114a990e1b368dd1dbd33c80c0e719767af2d228391ec0df0571c957f9ac91",
  "darwin-x64": "e25cc716b94c62c07fec268ff2785d2b797245b160502baef8b9c970a0c4d8e8",
  "linux-arm64": "0887f67d440554617894266f80706b700907c36b95e6e49d23b95a0e05318101",
  "linux-x64": "1cd7f386598022b51a5b93b9ffa23e812b23f519cfe1833384ec4bef4bfd1be1",
  "win32-x64": "a916e509308dac817732f63ca604a8b93ed29cd16f38a2fa9f0b64ed58e8f51a",
};

/** Returns the path of this platform's CodeLLDB package, downloading it into `dir` unless it is there. */
export function codelldbPackage(dir) {
  const platform = `${process.platform}-${process.arch}`;
  const sha256 = PACKAGES[platform];
  if (sha256 === undefined) {
    throw new Error(`These tests have no CodeLLDB package for ${platform}`);
  }
  const file = path.join(dir, `codelldb-${VERSION}-${platform}.vsix`);
  if (!fs.existsSync(file) || digest(file) !== sha256) {
    fs.mkdirSync(dir, { recursive: true });
    download(`https://github.com/vadimcn/codelldb/releases/download/v${VERSION}/codelldb-${platform}.vsix`, file);
    const actual = digest(file);
    if (actual !== sha256) {
      throw new Error(`${file} has the SHA-256 ${actual} instead of ${sha256}`);
    }
  }
  return file;
}

/** Downloads with curl, which every supported system has: it retries, and uses the system's proxy settings. */
function download(url, file) {
  const retries = ["--retry", "5", "--retry-all-errors", "--connect-timeout", "20"];
  // Gives up on a stalled download, not on a slow one.
  const stalled = ["--speed-limit", "1024", "--speed-time", "30"];
  execFileSync("curl", ["--fail", "--location", "--silent", "--show-error", ...retries, ...stalled, "-o", file, url], {
    // vscode-test's own output goes to stdout.
    stdio: ["ignore", "ignore", "inherit"],
  });
}

function digest(file) {
  return createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}

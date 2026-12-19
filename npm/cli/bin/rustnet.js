#!/usr/bin/env node
// Launches the native `rustnet` executable from the platform package that
// npm installed alongside this one (`<this package>-<platform>-<arch>`, an
// optional dependency limited to that OS and CPU), passing every argument,
// stdio stream and exit status through.
"use strict";

const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const { name: packageName, version } = require("../package.json");
const platformKey = `${process.platform}-${process.arch}`;
const platformPackage = `${packageName}-${platformKey}`;
const executable = process.platform === "win32" ? "rustnet.exe" : "rustnet";

function findExecutable() {
  const override = process.env.RUSTNET_BINARY_PATH;
  if (override) {
    return override;
  }
  let packageJson;
  try {
    packageJson = require.resolve(`${platformPackage}/package.json`);
  } catch {
    return null;
  }
  const candidate = path.join(path.dirname(packageJson), "bin", executable);
  return fs.existsSync(candidate) ? candidate : null;
}

const binary = findExecutable();
if (!binary) {
  const supported = Object.keys(require("../package.json").optionalDependencies || {})
    .map((dependency) => dependency.slice(packageName.length + 1))
    .join(", ");
  process.stderr.write(
    `error: ${packageName}@${version} has no executable for this platform (${platformKey}).\n` +
      (supported.includes(platformKey)
        ? `The optional package ${platformPackage} was not installed. Reinstall without --omit=optional ` +
          `or --no-optional, for example: npm install -g ${packageName}\n`
        : `Supported platforms: ${supported}.\n`),
  );
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: "inherit", windowsHide: false });

// Ctrl+C reaches the child directly (same console); stay alive until it exits
// so the shell gets its exit status rather than ours.
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP", "SIGBREAK"]) {
  try {
    process.on(signal, () => {
      if (child.exitCode === null && signal !== "SIGINT" && signal !== "SIGBREAK") {
        child.kill(signal);
      }
    });
  } catch {
    // The signal doesn't exist on this platform.
  }
}

child.on("error", (error) => {
  process.stderr.write(`error: could not start ${binary}: ${error.message}\n`);
  process.exit(1);
});

child.on("exit", (code, signal) => {
  if (signal) {
    // Die the same way so the parent shell sees the signal.
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 1);
});

#!/usr/bin/env node
// Assembles the npm packages for the rustnet CLI from built executables:
//
//   <out>/<platform>/  one package per platform (`@rustnet/cli-linux-x64`, ...)
//                      holding bin/rustnet[.exe], limited by `os` and `cpu`
//   <out>/cli/         the main package (`@rustnet/cli`) with the launcher,
//                      depending on every platform package as optional, so
//                      npm installs only the one matching the machine
//
// Usage:
//   node npm/scripts/build-packages.mjs --version 0.1.0-beta.1 --artifacts <dir> --out <dir>
//        [--name @rustnet/cli] [--allow-missing]
//
// <artifacts>/<platform>/rustnet[.exe] are the executables (platform names as
// in npm/platforms.json). Every platform is required unless --allow-missing
// is given (for local testing); missing ones are then left out entirely.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const npmDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(npmDir, "..");

const { values } = parseArgs({
  options: {
    version: { type: "string" },
    artifacts: { type: "string" },
    out: { type: "string" },
    name: { type: "string", default: "@rustnet/cli" },
    "allow-missing": { type: "boolean", default: false },
  },
  strict: true,
});

function fail(message) {
  console.error(`error: ${message}`);
  process.exit(1);
}

for (const required of ["version", "artifacts", "out"]) {
  if (!values[required]) fail(`--${required} is required`);
}
const { version, name } = values;
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/.test(version)) {
  fail(`--version ${version} is not a semantic version`);
}
if (!/^(@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*$/.test(name)) {
  fail(`--name ${name} is not a valid npm package name`);
}

// The packages must ship the version the executables report.
const cargoToml = fs.readFileSync(path.join(repoRoot, "crates", "cli", "Cargo.toml"), "utf8");
const crateVersion = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
if (!crateVersion) fail("could not read the version from crates/cli/Cargo.toml");
if (version.split("+")[0] !== crateVersion) {
  fail(`--version ${version} does not match the version ${crateVersion} in crates/cli/Cargo.toml`);
}

// `npm publish` puts a version on the `latest` dist-tag by default. Send
// prereleases to a tag named after their first identifier instead (`beta` for
// 0.1.0-beta.1), so `npm install @rustnet/cli` keeps resolving to stable.
const prerelease = version.split("+")[0].match(/-(.+)$/)?.[1];
const prereleaseName = prerelease?.split(".")[0];
const distTag = prerelease && (/^[a-z][a-z0-9-]*$/i.test(prereleaseName) ? prereleaseName : "next");

const platforms = JSON.parse(fs.readFileSync(path.join(npmDir, "platforms.json"), "utf8"));
const mainTemplate = JSON.parse(fs.readFileSync(path.join(npmDir, "cli", "package.json"), "utf8"));
const out = path.resolve(values.out);
fs.rmSync(out, { recursive: true, force: true });

const license = fs.readFileSync(path.join(repoRoot, "LICENSE"));
const shared = {
  version,
  license: mainTemplate.license,
  repository: mainTemplate.repository,
  homepage: mainTemplate.homepage,
  bugs: mainTemplate.bugs,
  publishConfig: { access: "public", ...(distTag && { tag: distTag }) },
};

const built = [];
for (const platform of platforms) {
  const executable = platform.os === "win32" ? "rustnet.exe" : "rustnet";
  const source = path.resolve(values.artifacts, platform.platform, executable);
  if (!fs.existsSync(source)) {
    if (values["allow-missing"]) {
      console.warn(`skipping ${platform.platform}: ${source} does not exist`);
      continue;
    }
    fail(`missing executable ${source}`);
  }
  const packageName = `${name}-${platform.platform}`;
  const dir = path.join(out, platform.platform);
  fs.mkdirSync(path.join(dir, "bin"), { recursive: true });
  const destination = path.join(dir, "bin", executable);
  fs.copyFileSync(source, destination);
  fs.chmodSync(destination, 0o755);
  fs.writeFileSync(path.join(dir, "LICENSE"), license);
  writeJson(path.join(dir, "package.json"), {
    name: packageName,
    ...shared,
    description: `The ${platform.platform} executable of ${name}. Install ${name} instead of this package.`,
    repository: { ...shared.repository, directory: "npm/cli" },
    os: [platform.os],
    cpu: [platform.cpu],
    files: ["bin"],
    preferUnplugged: true,
  });
  fs.writeFileSync(
    path.join(dir, "README.md"),
    `# ${packageName}\n\nThe \`rustnet\` executable for ${platform.platform} (${platform.target}). ` +
      `Install [\`${name}\`](https://www.npmjs.com/package/${name}) instead; npm picks this package when it fits.\n`,
  );
  built.push(packageName);
}
if (built.length === 0) fail("no executables found");

const main = {
  ...mainTemplate,
  name,
  version,
  publishConfig: shared.publishConfig,
  optionalDependencies: Object.fromEntries(built.map((p) => [p, version])),
};
const mainDir = path.join(out, "cli");
fs.mkdirSync(path.join(mainDir, "bin"), { recursive: true });
fs.copyFileSync(path.join(npmDir, "cli", "bin", "rustnet.js"), path.join(mainDir, "bin", "rustnet.js"));
fs.chmodSync(path.join(mainDir, "bin", "rustnet.js"), 0o755);
fs.copyFileSync(path.join(npmDir, "README.md"), path.join(mainDir, "README.md"));
fs.writeFileSync(path.join(mainDir, "LICENSE"), license);
writeJson(path.join(mainDir, "package.json"), main);

console.log(`Assembled ${name}@${version} with ${built.length} platform package(s) in ${out}`);
for (const p of built) console.log(`  ${p}`);

function writeJson(file, value) {
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

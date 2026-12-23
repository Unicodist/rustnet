import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import { containerPathFor, mountRoot, PathMapper } from "../../src/core/paths";

describe("containerPathFor", () => {
  it("keeps POSIX paths as they are", () => {
    assert.equal(containerPathFor("/home/ash/app", "linux"), "/home/ash/app");
    assert.equal(containerPathFor("/Users/ash/app/", "darwin"), "/Users/ash/app");
    assert.equal(containerPathFor("/", "linux"), "/");
  });

  it("puts Windows folders under /workspaces", () => {
    assert.equal(containerPathFor("C:\\Users\\Ash\\My App", "win32"), "/workspaces/My-App");
    assert.equal(containerPathFor("D:\\src\\hello.world\\", "win32"), "/workspaces/hello.world");
    assert.equal(containerPathFor("C:\\", "win32"), "/workspaces/project");
  });
});

describe("PathMapper", () => {
  const windows = new PathMapper([{ host: "C:\\src\\app", container: "/workspaces/app" }], "win32");
  const linux = new PathMapper([{ host: "/src/app", container: "/src/app" }], "linux");

  it("maps host paths into the container", () => {
    assert.equal(windows.toContainer("C:\\src\\app"), "/workspaces/app");
    assert.equal(windows.toContainer("c:\\SRC\\app\\src\\main.rs"), "/workspaces/app/src/main.rs");
    assert.equal(windows.toContainer("C:\\src\\other"), undefined);
    assert.equal(windows.toContainer("D:\\src\\app"), undefined);
    assert.equal(linux.toContainer("/src/app/target/x"), "/src/app/target/x");
    assert.equal(linux.toContainer("/src/application"), undefined);
    assert.equal(linux.toContainer("/src/app/..foo"), "/src/app/..foo");
  });

  it("maps container paths back to the host", () => {
    assert.equal(
      windows.toHost("/workspaces/app/target/rustnet-container/debug/app"),
      "C:\\src\\app\\target\\rustnet-container\\debug\\app",
    );
    assert.equal(windows.toHost("/workspaces/app"), "C:\\src\\app");
    assert.equal(windows.toHost("/usr/local/cargo/registry/x.rs"), "/usr/local/cargo/registry/x.rs");
    assert.equal(windows.toHost("src/main.rs"), "src/main.rs");
    assert.equal(linux.toHost("/src/app/src/main.rs"), "/src/app/src/main.rs");
  });

  it("needs a source map only where paths differ", () => {
    assert.deepEqual(windows.sourceMap(), { "/workspaces/app": "C:\\src\\app" });
    assert.deepEqual(linux.sourceMap(), {});
  });
});

describe("mountRoot", () => {
  it("mounts the cargo workspace when it encloses the folder", () => {
    assert.equal(mountRoot("/src/ws/app", "/src/ws"), "/src/ws");
    assert.equal(mountRoot("/src/ws", "/src/ws"), "/src/ws");
    assert.equal(mountRoot("/src/ws", "/src/ws/inner"), "/src/ws");
    assert.equal(mountRoot("/src/ws", undefined), "/src/ws");
    assert.equal(mountRoot("/src/a", "/other"), "/src/a");
  });
});

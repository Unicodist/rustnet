import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import { describeConfiguration, describeRunArgs } from "../../src/core/redact";

describe("logged commands", () => {
  it("name a debug configuration's environment variables without their values", () => {
    const config = { type: "lldb", args: ["--x"], env: { URL: "postgres://app:secret@host/db" } };
    assert.equal(describeConfiguration(config), '{"type":"lldb","args":["--x"],"env":{"URL":"***"}}');
    assert.equal(config.env.URL, "postgres://app:secret@host/db");
    assert.equal(describeConfiguration({ type: "lldb" }), '{"type":"lldb"}');
  });

  it("name a container's environment variables without their values", () => {
    const args = ["run", "-e", "A=s=1", "--env", "B=s", "--env=C=s", "-eD=s", "-e", "E", "-v", "/a:/b", "img", "--x=1"];
    assert.equal(describeRunArgs(args), "run -e A=*** --env B=*** --env=C=*** -eD=*** -e E -v /a:/b img --x=1");
  });
});

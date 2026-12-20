import * as assert from "node:assert/strict";
import { describe, it } from "node:test";

import { capture, captureOk, describeCommand, ProcessFailedError, run, SpawnError } from "../../src/core/proc";

const node = process.execPath;

describe("processes", () => {
  it("capture output and exit codes", async () => {
    const result = await capture({
      command: node,
      args: ["-e", "console.log('out'); console.error('err'); process.exit(3)"],
    });
    assert.deepEqual(result, { code: 3, signal: null, stdout: "out\n", stderr: "err\n" });
  });

  it("fail with the output when the exit code isn't 0", async () => {
    await assert.rejects(captureOk({ command: node, args: ["-e", "console.error('boom'); process.exit(2)"] }), (e) => {
      assert.ok(e instanceof ProcessFailedError);
      assert.match(e.message, /exit code 2/);
      assert.match(e.message, /boom/);
      return true;
    });
  });

  it("report a missing executable", async () => {
    await assert.rejects(capture({ command: "rustnet-surely-missing-executable", args: [] }), (e) => {
      assert.ok(e instanceof SpawnError);
      assert.match(e.message, /was not found/);
      return true;
    });
  });

  it("are killed when cancelled", async () => {
    let cancel: () => void = () => undefined;
    const token = {
      isCancellationRequested: false,
      onCancellationRequested(listener: () => void) {
        cancel = listener;
        return { dispose: () => undefined };
      },
    };
    let cancelled = false;
    const exit = run(
      { command: node, args: ["-e", "setTimeout(() => {}, 60000)"] },
      { token, onCancel: () => (cancelled = true) },
    );
    setTimeout(() => cancel(), 100);
    const result = await exit;
    assert.equal(cancelled, true);
    assert.notEqual(result.code, 0);
  });

  it("quote command lines for messages", () => {
    assert.equal(describeCommand({ command: "docker", args: ["run", "-e", "A=b c"] }), 'docker run -e "A=b c"');
  });
});

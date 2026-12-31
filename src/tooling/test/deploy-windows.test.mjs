import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { installFiles, verifyFiles } from "../deploy-windows.mjs";
import { checkRelease } from "../windows-release.mjs";

function fixture(t) {
  const root = fs.mkdtempSync(join(tmpdir(), "hud deploy test "));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const output = join(root, "target", "release");
  const installed = join(root, "installed");
  fs.mkdirSync(output, { recursive: true });
  fs.mkdirSync(installed);
  const exe = "D:\\HUD\\Agent HUD.exe";
  for (const name of [
    "agent-hud-engine.exe",
    "agent-hud-acp.exe",
    "agent-hud-mcp.exe",
    "Agent HUD.exe",
  ]) {
    fs.writeFileSync(
      join(output, name),
      name === "Agent HUD.exe"
        ? createHash("sha256").update(exe).digest("hex")
        : name,
    );
    fs.writeFileSync(join(installed, name), "old " + name);
  }
  fs.writeFileSync(join(installed, "settings.json"), "unchanged");
  const files = checkRelease(root, { AGENT_HUD_INSTALL_EXE: exe }, "desktop");
  assert.equal(files.length, 4);
  assert.equal(files.at(-1).name, "Agent HUD.exe");
  return { installed, files };
}

test("the full set is verified, unrelated files survive and a stale helper fails verification", (t) => {
  const { installed, files } = fixture(t);
  installFiles(files, installed);
  verifyFiles(files, installed);
  assert.equal(
    fs.readFileSync(join(installed, "settings.json"), "utf8"),
    "unchanged",
  );
  assert.equal(fs.readdirSync(installed).length, 5);
  fs.writeFileSync(join(installed, "agent-hud-mcp.exe"), "old");
  assert.throws(() => verifyFiles(files, installed), /agent-hud-mcp/);
});

test("missing release file leaves the installation intact", (t) => {
  const { installed, files } = fixture(t);
  fs.unlinkSync(files.at(-1).source);
  assert.throws(() => installFiles(files, installed), { code: "ENOENT" });
  for (const { name } of files)
    assert.equal(fs.readFileSync(join(installed, name), "utf8"), "old " + name);
});

test("a locked file rolls back earlier replacements and removes newly added files", (t) => {
  const { installed, files } = fixture(t);
  const added = join(installed, files[0].name);
  fs.unlinkSync(added);
  const rename = fs.renameSync;
  t.mock.method(fs, "renameSync", (from, to) => {
    if (from === join(installed, files[2].name)) throw new Error("locked");
    return rename(from, to);
  });
  assert.throws(() => installFiles(files, installed), /locked/);
  assert.equal(fs.existsSync(added), false);
  for (const { name } of files.slice(1))
    assert.equal(fs.readFileSync(join(installed, name), "utf8"), "old " + name);
});

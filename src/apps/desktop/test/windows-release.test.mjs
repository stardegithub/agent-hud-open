import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  checkRelease,
  releaseEnv,
  windowsInstallExe,
} from "../../../tooling/windows-release.mjs";

test("a local release requires a fixed hook owner, distinct from NSIS", (t) => {
  const root = mkdtempSync(join(tmpdir(), "hook owner "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const exe = "D:\\应用\\Agent HUD\\Agent HUD.exe";
  assert.throws(
    () => windowsInstallExe(root, {}, false),
    /AGENT_HUD_INSTALL_EXE/,
  );
  writeFileSync(
    join(root, ".env.install.local"),
    "AGENT_HUD_INSTALL_EXE='" + exe + "'\n",
  );
  assert.equal(windowsInstallExe(root, {}, false), exe);
  assert.equal(
    windowsInstallExe(root, {}, true),
    "%LOCALAPPDATA%\\Agent HUD\\Agent HUD.exe",
  );
  const override = { AGENT_HUD_INSTALL_EXE: "D:/Shared/Agent HUD.exe" };
  assert.equal(
    windowsInstallExe(root, override, false),
    "D:\\Shared\\Agent HUD.exe",
  );
  for (const value of [
    "",
    "Agent HUD.exe",
    "D:Agent HUD.exe",
    "D:\\x\\..\\Agent HUD.exe",
    "D:\\Target\\release\\Agent HUD.exe",
    "D:\\Apps\\different.exe",
    "D:\\Apps\\Agent HUD.exe ",
  ]) {
    assert.throws(
      () => windowsInstallExe(root, { AGENT_HUD_INSTALL_EXE: value }, false),
      /AGENT_HUD_INSTALL_EXE/,
    );
  }
});

test("desktop release checks the configured owner in the actual executable", (t) => {
  const root = mkdtempSync(join(tmpdir(), "verify owner "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const output = join(root, "target", "release");
  mkdirSync(output, { recursive: true });
  for (const name of ["engine", "acp", "mcp"])
    writeFileSync(join(output, "agent-hud-" + name + ".exe"), "helper");
  const env = { AGENT_HUD_INSTALL_EXE: "D:\\应用\\Agent HUD.exe" };
  const file = join(output, "Agent HUD.exe");
  writeFileSync(file, "no owner");
  assert.throws(() => checkRelease(root, env, "desktop"), /hook owner/);
  writeFileSync(
    file,
    createHash("sha256").update(env.AGENT_HUD_INSTALL_EXE).digest("hex"),
  );
  checkRelease(root, env, "desktop");
  env.AGENT_HUD_INSTALL_EXE = "D:\\Elsewhere\\Agent HUD.exe";
  assert.throws(() => checkRelease(root, env, "desktop"), /hook owner/);
});

test("Windows release maps native and Rust paths without dropping flags", () => {
  const root = join(tmpdir(), "example project");
  const env = { CL: "/nologo", CARGO_ENCODED_RUSTFLAGS: "-C\x1fopt-level=2" };
  const release = releaseEnv(root, env, "x86_64-pc-windows-msvc");
  assert.ok(release.CL.includes("/nologo /experimental:deterministic"));
  assert.ok(release.CL.includes('"/pathmap:' + root + '=/source"'));
  const flags = release.CARGO_ENCODED_RUSTFLAGS.split("\x1f");
  assert.deepEqual(flags.slice(0, 2), ["-C", "opt-level=2"]);
  assert.ok(flags.includes("--remap-path-prefix=" + root + "=/source"));
  assert.equal(env.CL, "/nologo");
});

test("release rejects local paths in narrow and wide strings", (t) => {
  const root = mkdtempSync(join(tmpdir(), "release paths "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const output = join(root, "target", "release");
  mkdirSync(output, { recursive: true });
  const file = join(output, "agent-hud-engine.exe");
  for (const encoding of ["utf8", "utf16le"]) {
    writeFileSync(
      file,
      Buffer.concat([Buffer.of(1), Buffer.from(root, encoding)]),
    );
    assert.throws(() => checkRelease(root, {}, "engine"), /local build path/);
  }
  writeFileSync(file, "/source/src/lib.rs");
  checkRelease(root, {}, "engine");
});

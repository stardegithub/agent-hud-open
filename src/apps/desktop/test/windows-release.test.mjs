import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { checkRelease, releaseEnv } from "../../../tooling/windows-release.mjs";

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

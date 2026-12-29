import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

function buildPaths(root, env) {
  const home = homedir();
  return [
    [home, "/home"],
    [resolve(root, env.CARGO_HOME || join(home, ".cargo")), "/cargo"],
    [resolve(root, env.RUSTUP_HOME || join(home, ".rustup")), "/rustup"],
    [root, "/source"],
    [resolve(root, env.CARGO_TARGET_DIR || "target"), "/build"],
  ];
}

export function releaseEnv(root, env, target) {
  const flags =
    env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") ??
    env.RUSTFLAGS?.trim().split(/\s+/) ??
    [];
  for (const [path, label] of buildPaths(root, env)) {
    for (const prefix of new Set([path, path.replaceAll("\\", "/")])) {
      flags.push("--remap-path-prefix=" + prefix + "=" + label);
    }
  }
  const release = {
    ...env,
    CARGO_ENCODED_RUSTFLAGS: flags.filter(Boolean).join("\x1f"),
  };
  // MSVC embeds __FILE__ in native dependencies independently of rustc.
  if (target.endsWith("-msvc")) {
    const maps = buildPaths(root, env).map(
      ([path, label]) => '"/pathmap:' + path + "=" + label + '"',
    );
    release.CL = [env.CL, "/experimental:deterministic", ...maps]
      .filter(Boolean)
      .join(" ");
  }
  return release;
}

export function checkRelease(root, env, component) {
  const target = resolve(root, env.CARGO_TARGET_DIR || "target");
  const output = join(target, env.CARGO_BUILD_TARGET || "", "release");
  const names = ["agent-hud-engine.exe"];
  if (component === "desktop")
    names.push("Agent HUD.exe", "agent-hud-acp.exe", "agent-hud-mcp.exe");
  const markers = buildPaths(root, env)
    .flatMap(([path]) => [path, path.replaceAll("\\", "/")])
    .flatMap((path) => [Buffer.from(path), Buffer.from(path, "utf16le")]);
  for (const name of names) {
    const bytes = readFileSync(join(output, name));
    if (markers.some((marker) => bytes.includes(marker)))
      throw new Error(name + " contains a local build path.");
  }
}

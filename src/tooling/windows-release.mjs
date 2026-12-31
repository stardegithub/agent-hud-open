import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve, win32 } from "node:path";
import { parseEnv } from "node:util";

const userInstall = "%LOCALAPPDATA%\\Agent HUD\\Agent HUD.exe";

// NSIS installs for the current user. A local ZIP must name its final copy.
export function windowsInstallExe(root, env, bundle) {
  let value = env.AGENT_HUD_INSTALL_EXE;
  if (value === undefined) {
    const file = join(root, ".env.install.local");
    if (bundle) value = userInstall;
    else if (existsSync(file))
      value = parseEnv(readFileSync(file, "utf8")).AGENT_HUD_INSTALL_EXE;
  }
  if (value === userInstall) return value;
  const path = value?.replaceAll("/", "\\");
  if (
    !path ||
    !/^[a-z]:\\/i.test(path) ||
    win32.normalize(path) !== path ||
    win32.basename(path) !== "Agent HUD.exe" ||
    /[<>:"|?*\x00-\x1f]|[. ]\\|\\target\\/i.test(path.slice(2))
  )
    throw new Error(
      "Set AGENT_HUD_INSTALL_EXE to an absolute Agent HUD.exe path outside target in the environment or .env.install.local. For a standard per-user installer use --bundle.",
    );
  return path;
}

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
    names.push("agent-hud-acp.exe", "agent-hud-mcp.exe", "Agent HUD.exe");
  const files = [];
  const markers = buildPaths(root, env)
    .flatMap(([path]) => [path, path.replaceAll("\\", "/")])
    .flatMap((path) => [Buffer.from(path), Buffer.from(path, "utf16le")]);
  for (const name of names) {
    const bytes = readFileSync(join(output, name));
    if (markers.some((marker) => bytes.includes(marker)))
      throw new Error(name + " contains a local build path.");
    if (name === "Agent HUD.exe") {
      const path = windowsInstallExe(root, env, false);
      const marker =
        path === userInstall
          ? "Agent HUD\\Agent HUD.exe"
          : createHash("sha256").update(path).digest("hex");
      if (!bytes.includes(marker))
        throw new Error(
          "Agent HUD.exe does not match the selected hook owner.",
        );
    }
    files.push({
      name,
      source: join(output, name),
      hash: createHash("sha256").update(bytes).digest("hex"),
    });
  }
  return files;
}

// Local Windows installs use the same four binaries that passed the release checks.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, parse, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { checkRelease, windowsInstallExe } from "./windows-release.mjs";

function digest(path) {
  if (!fs.lstatSync(path).isFile())
    throw new Error("Expected a regular file: " + basename(path));
  return createHash("sha256").update(fs.readFileSync(path)).digest("hex");
}

export function verifyFiles(files, installed) {
  for (const { name, hash } of files) {
    if (digest(join(installed, name)) !== hash)
      throw new Error("Installed file does not match this build: " + name);
  }
}

export function installFiles(files, installed) {
  // Renaming needs a single volume. Keep rollback files only during replacement.
  const base =
    parse(tmpdir()).root.toLowerCase() === parse(installed).root.toLowerCase()
      ? tmpdir()
      : installed;
  const stage = fs.mkdtempSync(join(base, "agent-hud-deploy-"));
  const changed = [];
  let keep = false;
  try {
    for (const { source, name, hash } of files) {
      const staged = join(stage, name);
      fs.copyFileSync(source, staged, fs.constants.COPYFILE_EXCL);
      if (digest(staged) !== hash)
        throw new Error("Build changed during staging: " + name);
      const target = join(installed, name);
      if (
        fs.lstatSync(target, { throwIfNoEntry: false }) &&
        digest(target) === hash
      )
        continue;
      changed.push({
        target,
        staged,
        previous: join(stage, name + ".previous"),
      });
    }
    for (const file of changed) {
      if (fs.existsSync(file.target)) {
        fs.renameSync(file.target, file.previous);
        file.moved = true;
      }
      fs.renameSync(file.staged, file.target);
      file.written = true;
    }
    verifyFiles(files, installed);
  } catch (error) {
    const errors = [error];
    for (const file of changed.reverse()) {
      try {
        if (file.written) fs.renameSync(file.target, file.staged);
        if (file.moved) fs.renameSync(file.previous, file.target);
      } catch (restoreError) {
        errors.push(restoreError);
      }
    }
    if (errors.length > 1) {
      keep = true;
      throw new AggregateError(
        errors,
        "Rollback incomplete. Recovery files: " + stage,
      );
    }
    throw error;
  } finally {
    if (!keep)
      fs.rmSync(stage, { recursive: true, force: true, maxRetries: 3 });
  }
}

function installedProcesses(exe) {
  const query = String.raw`
    $ErrorActionPreference = 'Stop'
    $apps = Get-CimInstance Win32_Process -Filter "Name='Agent HUD.exe'" |
      Where-Object { $_.ExecutablePath -eq $env:AGENT_HUD_INSTALL_EXE }
    $folder = Split-Path -Parent $env:AGENT_HUD_INSTALL_EXE
    $files = 'Agent HUD.exe','agent-hud-engine.exe','agent-hud-mcp.exe' |
      ForEach-Object { Get-Item -LiteralPath (Join-Path $folder $_) -ErrorAction SilentlyContinue }
    $latest = $files | ForEach-Object { $_.CreationTime; $_.LastWriteTime } |
      Sort-Object -Descending | Select-Object -First 1
    $desktop = @($apps | Where-Object { $_.CommandLine -notmatch '--mcp\b' })
    $older = @($apps | Where-Object { $_.CommandLine -match '--mcp\b' -and $_.CreationDate -lt $latest })
    @{ running = ($desktop.Count -gt 0); older = $older.Count } | ConvertTo-Json -Compress
  `;
  return JSON.parse(
    execFileSync(
      "powershell.exe",
      ["-NoProfile", "-NonInteractive", "-Command", query],
      {
        env: { ...process.env, AGENT_HUD_INSTALL_EXE: exe },
        encoding: "utf8",
        windowsHide: true,
      },
    ).trim(),
  );
}

function main() {
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const verify = process.argv[2] === "--verify";
  if (process.platform !== "win32" || process.argv.length !== (verify ? 3 : 2))
    throw new Error("Use deploy:windows or verify:windows on Windows.");
  const exe = windowsInstallExe(root, process.env, false);
  if (!isAbsolute(exe))
    throw new Error("Local deployment requires a fixed absolute install path.");
  const installed = dirname(exe);
  const files = checkRelease(root, process.env, "desktop");
  const { running, older } = installedProcesses(exe);
  if (!verify) {
    if (running)
      throw new Error("Quit Agent HUD from its tray before deployment.");
    fs.mkdirSync(installed, { recursive: true });
    installFiles(files, installed);
    console.log(
      "Verified all four files. Start the installed Agent HUD, reconnect existing MCP clients and run pnpm run verify:windows.",
    );
    return;
  }
  verifyFiles(files, installed);
  if (!running)
    throw new Error("Start the installed Agent HUD before checking MCP.");
  execFileSync(
    process.execPath,
    [join(root, "src/apps/mcp/check-installed.mjs"), exe],
    { stdio: "inherit", windowsHide: true, timeout: 45000 },
  );
  console.log("All four files match. The new MCP connection passed.");
  if (older > 0) {
    console.warn(
      "MCP connections started before the installed files were updated: " +
        older +
        ". Reconnect those clients separately. This check did not restart them.",
    );
  }
}

if (
  process.argv[1] &&
  pathToFileURL(resolve(process.argv[1])).href === import.meta.url
)
  main();

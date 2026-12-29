# Build from source

**Requirements:** Node.js 24+, pnpm, a current Rust toolchain (1.90+), and [Tauri's prerequisites](https://v2.tauri.app/start/prerequisites/) for your system.

```sh
git clone https://github.com/jazzenchen/agent-hud-open.git
cd agent-hud-open
pnpm install
pnpm run check
pnpm run build:macos -- --bundle
```

Use `build:windows` or `build:linux` on those systems; each command builds only for the system it runs on. Tauri writes the app under `target/release/bundle`. To try the app without any agents, start it with `--demo`, which opens it on sample data.

**A patched Tao.** On macOS the HUD has to be a panel that never takes focus from the app you are using, and upstream Tao cannot create one yet ([tao#414](https://github.com/tauri-apps/tao/issues/414)). Until it can, the workspace takes `tao` from [a public fork](https://github.com/jazzenchen/tao/tree/agent-hud/nonactivating-panel) with one small commit on top of 0.37.1, pinned by revision in `Cargo.toml`; Cargo fetches it from GitHub on the first build. What the commit changes, and how to move it to a new Tao release: [Tao patch](tao-panel-patch.md).

**Preview.** This build is checked against the native Swift app, [agent-hud-native-open](https://github.com/jazzenchen/agent-hud-native-open) (formerly agent-hud-open), behavior by behavior, in the [parity ledger](parity/README.md). 

**Windows releases.** For a fixed folder, set `AGENT_HUD_INSTALL_EXE='D:\Apps\Agent HUD\Agent HUD.exe'` in the ignored root file `.env.install.local` with your exact final path, then run `pnpm run build:windows`. The process environment takes priority. A missing path, a relative path or a path under `target` fails the release. Direct Cargo and Tauri releases require an explicit environment variable. Windows embeds a SHA-256 digest for a custom path.

For a per-user NSIS installer, `pnpm run build:windows -- --bundle` ignores the local path file and uses `%LOCALAPPDATA%\Agent HUD\Agent HUD.exe` unless the build environment specifies another destination.

Back up the installation and preferences, quit the old HUD and deploy the desktop, engine, MCP and ACP programs together. Launch the installed copy and complete [Windows machine acceptance](platform-builds.md#windows-machine-acceptance). A development build may omit the path. On other systems, set `AGENT_HUD_INSTALL_EXE` to the absolute installed executable at build time (inside the application bundle on macOS).

Keep one installed copy. Other copies, builds under `target/`, disk images and translocated apps cannot manage hooks. A change of path updates the commands in the clients' settings during hook installation. Review the new commands in Codex before testing approvals.

<details>
<summary><strong>Development</strong></summary>

| Command | Purpose |
| --- | --- |
| `pnpm run check` | Build the interface and MCP server, check the platform boundary and the parity ledger, type-check Rust |
| `pnpm test` | Run both Rust workspaces and the Node.js suites |
| `pnpm run test:core` | Run the main Rust workspace |
| `pnpm run test:acp` | Run the ACP helper's tests, a Cargo workspace of its own |
| `pnpm run test:node` | Test the UI, desktop scripts, MCP, installer and client plugins |
| `pnpm run test:browser` | Run Playwright regressions in [headless Chromium](development.md#run-the-workspace) |
| `pnpm run dev` | Run the interface in a browser at `http://127.0.0.1:1420` on live data (run `pnpm run engine:build` first) |
| `pnpm run build:macos` / `build:windows` / `build:linux` | Build the app for the system you are on |
| `pnpm --silent run mcp` | Run the MCP server over stdio |

The workspace layout, the MCP client configuration and the other commands are in [development](development.md). Code goes where [Contributing](../CONTRIBUTING.md) says: core computes, the interface displays, and each system's code stays in its own files.

</details>

# 从源码构建

**环境要求：** Node.js 24+、pnpm、较新的 Rust 工具链（1.90+），以及你所在系统的 [Tauri 前置依赖](https://v2.tauri.app/start/prerequisites/)。

```sh
git clone https://github.com/jazzenchen/agent-hud-open.git
cd agent-hud-open
pnpm install
pnpm run check
pnpm run build:macos -- --bundle
```

在 Windows 或 Linux 上改用 `build:windows` 或 `build:linux`；每条命令只为它所在的系统构建。Tauri 把应用写在 `target/release/bundle` 下。想在没有安装任何 agent 时试用，用 `--demo` 启动，它会用示例数据打开应用。

**修改过的 Tao。** HUD 在 macOS 上必须是一个不抢焦点的面板，不会把你正在用的应用切到后台；上游 Tao 目前还创建不了这种窗口（[tao#414](https://github.com/tauri-apps/tao/issues/414)）。在上游支持之前，工作区从[一个公开的分支](https://github.com/jazzenchen/tao/tree/agent-hud/nonactivating-panel)取 `tao`：在 0.37.1 之上只多一个小提交，在 `Cargo.toml` 里按提交固定，首次构建时由 Cargo 从 GitHub 拉取。改了什么、以后怎样换到新的 Tao 版本，见 [Tao 补丁](tao-panel-patch.md)。

**预览版。** 这个构建正逐项对照原生 Swift 版 [agent-hud-native-open](https://github.com/jazzenchen/agent-hud-native-open)（原 agent-hud-open）的行为，见[对齐清单](parity/README.md)。

## Windows 发布与升级

- 本地固定目录部署时，在仓库根目录创建 Git 忽略的 `.env.install.local`，只写一行 `AGENT_HUD_INSTALL_EXE='D:\Apps\Agent HUD\Agent HUD.exe'`，替换为最终路径并保持大小写一致。运行 `pnpm run build:windows`。进程环境变量优先，缺少路径、使用相对路径或指向 `target` 会使发布失败。直接调用 Cargo 或 Tauri 时需显式传入变量。
- 生成当前用户的 NSIS 安装包时，运行 `pnpm run build:windows -- --bundle`。它忽略本地路径文件，默认绑定 `%LOCALAPPDATA%\Agent HUD\Agent HUD.exe`，自定义目录需在构建进程中显式设置 `AGENT_HUD_INSTALL_EXE`。

发布脚本校验 Windows 主程序的安装位置标记与四个程序的构建路径。自定义安装路径以 SHA-256 摘要写入主程序。`pnpm run build:windows` 只生成构建产物。其他位置的副本不能接管客户端配置。

固定目录升级按以下顺序执行。

1. 从托盘退出 HUD，运行 `pnpm run deploy:windows`。命令先构建，再整套部署 `agent-hud-engine.exe`、`agent-hud-acp.exe`、`agent-hud-mcp.exe` 和 `Agent HUD.exe`，不改用户设置。缺件或校验失败会阻止部署，替换中途出错会尝试回滚。
2. 从固定目录启动 HUD，在各客户端重新连接 Agent HUD MCP。已打开的连接可能继续使用旧程序和旧工具列表。
3. 在同一构建环境运行 `pnpm run verify:windows`，逐个核对四个文件的 SHA-256，并通过新建的 MCP 连接调用 `list_sessions`。如果有连接早于安装文件启动，会单独提示数量。检查不会强制断开其他客户端，运行中的对话可能需要在客户端内手动重连。

启动后通过 `hud_snapshot` 核对 `connection.clientHooks` 的 `installable`、`enabled` 和实际使用的客户端状态。关闭自动配置时，缺少的组件需在设置里手动安装。用 Codex 的 `hooks/list` 确认信任，在人工审核模式下用无副作用的命令验证审批往返。用 Cursor 真实读取一个测试文件，核对同一轮的工具事件、结束回调和 Token 入账。单独验证 Grok Build 收发，详见[实机验收](platform-builds.md#windows-machine-acceptance)。

Grok Build 需要分别验证有 JSONL 记录的项目和只有会话 SQLite 索引的项目。发送带不同标记的消息，在第一轮执行时排入第二轮。按消息 ID 调用 `get_message`，逐条核对回复正文和会话 ID，再次读取应为 `read`。保留客户端原始文件，勿删除 JSONL 来模拟缺失。

调试构建可以不指定安装位置。其他系统仍通过 `AGENT_HUD_INSTALL_EXE` 指定绝对路径，macOS 使用应用包内的可执行文件。

<details>
<summary><strong>开发</strong></summary>

| 命令 | 用途 |
| --- | --- |
| `pnpm run check` | 构建界面与 MCP 服务，检查平台边界与对齐清单，对 Rust 做类型检查 |
| `pnpm test` | 运行两个 Rust 工作区和全部 Node.js 测试 |
| `pnpm run test:core` | 运行 Rust 主工作区的测试 |
| `pnpm run test:acp` | 运行 ACP 辅助程序的测试（它是单独的 Cargo 工作区） |
| `pnpm run test:node` | 测试界面、桌面脚本、MCP、安装器和客户端插件 |
| `pnpm run test:browser` | 用 [无头 Chromium](development.md#run-the-workspace) 运行 Playwright 回归测试 |
| `pnpm run dev` | 在浏览器中以实时数据运行界面，地址 `http://127.0.0.1:1420`（先运行 `pnpm run engine:build`） |
| `pnpm run build:macos` / `build:windows` / `build:linux` | 为当前系统构建应用 |
| `pnpm --silent run mcp` | 通过 stdio 运行 MCP 服务 |

工作区结构、MCP 客户端配置与其他命令见[开发文档](development.md)。代码放在哪里，按[贡献指南](../CONTRIBUTING.md)：核心负责计算，界面只负责显示，每个系统的代码留在各自的文件里。

</details>

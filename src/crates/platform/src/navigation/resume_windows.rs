//! Windows session links and interactive CLI resumes. Only the selected
//! session supplies the UUID and folder. No prompt or shell command is run.
use super::is_uuid;
use crate::{delivery, os};
use agent_hud_agents::antigravity::acp;
use serde_json::{json, Value};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn register(provider: &mut agent_hud_core::ProviderDiscovery) {
    if matches!(provider.id.as_str(), "cursor" | "codex" | "antigravity") {
        provider.session_route = Some(route);
    }
}

fn route(session: &Value) -> Option<Value> {
    let source = session["source"].as_str()?;
    let key = session["id"].as_str()?;
    let client = session["client"].as_str();
    let log = session["logPath"].as_str().map(Path::new);
    let (kind, id) = match source {
        "cursor" => {
            let id = key.strip_prefix("cursor:")?;
            if log.is_some_and(|path| path.ends_with("state.vscdb")) {
                ("cursor-desktop", id)
            } else {
                ("cursor-cli", id)
            }
        }
        "codex" if client == Some("Codex CLI") => ("codex-cli", key),
        "antigravity"
            if client == Some("Antigravity CLI")
                && log.is_some_and(|path| {
                    path.components()
                        .any(|part| part.as_os_str() == acp::CLI_FOLDER)
                }) =>
        {
            ("antigravity-cli", key.strip_prefix("antigravity:")?)
        }
        _ => return None,
    };
    if !is_uuid(id) || session["archived"] == true || !session["parentId"].is_null() {
        return None;
    }
    if kind != "cursor-desktop" {
        // Transcript-only rows can lose their folder on reindex. The CLI's
        // conversation database still has it. Read that only on a click.
        let recoverable = kind == "antigravity-cli" && session["cwd"].is_null();
        if session["state"] != "idle" || (!recoverable && folder(session).is_none()) {
            return None;
        }
    }
    Some(json!({"kind":kind, "id":id}))
}

fn folder(session: &Value) -> Option<&Path> {
    local_folder(session["cwd"].as_str()?)
}

fn local_folder(cwd: &str) -> Option<&Path> {
    let path = Path::new(cwd.strip_prefix(r"\\?\").unwrap_or(cwd));
    // Only local drive paths are passed to the terminal.
    matches!(path.components().next()?, std::path::Component::Prefix(prefix)
        if matches!(prefix.kind(), std::path::Prefix::Disk(_)) && path.is_absolute())
    .then_some(path)
}

pub(crate) fn open(home: &Path, session: &Value) -> Option<Result<bool, String>> {
    let target = &session["navigationTarget"];
    let kind = target["kind"].as_str()?;
    if !matches!(kind, "cursor-cli" | "codex-cli" | "antigravity-cli") {
        return None;
    }
    if route(session).as_ref() != Some(target) {
        return Some(Ok(false));
    }
    let id = target["id"].as_str()?;
    Some(resume(home, kind, id, folder(session)))
}

fn gemini_home(home: &Path) -> PathBuf {
    std::env::var_os("GEMINI_CLI_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".gemini"))
}

fn resume(home: &Path, kind: &str, id: &str, cwd: Option<&Path>) -> Result<bool, String> {
    let title = format!("Agent HUD - {kind} - {id}");
    if raise_terminal(&title) {
        return Ok(true);
    }
    let recovered;
    let cwd = if let Some(path) = cwd {
        path
    } else if kind == "antigravity-cli" {
        recovered = delivery::acp::AcpDriver::root_folder(&gemini_home(home), acp::CLI_FOLDER, id);
        let Some(path) = recovered
            .as_ref()
            .and_then(|p| p.to_str())
            .and_then(local_folder)
        else {
            return Ok(false);
        };
        path
    } else {
        return Ok(false);
    };
    if !cwd.is_dir() {
        return Ok(false);
    }
    let config = delivery::StartConfig::find(home);
    let command = match kind {
        "codex-cli" => {
            if delivery::codex_thread_open(&config.codex_data, id)
                || delivery::codex_thread_archived(&config.codex_data, id)
            {
                return Ok(false);
            }
            config.codex().map(Command::new)
        }
        "antigravity-cli" => {
            let data = gemini_home(home).join(acp::CLI_FOLDER);
            let lock = data.join("presence").join(format!("{id}.lock"));
            if !data
                .join("conversations")
                .join(format!("{id}.db"))
                .is_file()
                || fs::File::open(lock).is_ok_and(|file| file.try_lock_shared().is_err())
            {
                return Ok(false);
            }
            delivery::installed_agy(&config).map(Command::new)
        }
        "cursor-cli" => cursor_cli(home, id),
        _ => return Ok(false),
    };
    let Some(mut command) = command else {
        return Ok(false);
    };
    let program = Path::new(command.get_program());
    if !program.is_absolute()
        || !program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Ok(false);
    }
    let flag = match kind {
        "codex-cli" => "resume",
        "antigravity-cli" => "--conversation",
        _ => "--resume",
    };
    command.args([flag, id]);
    launch(home, command, cwd, &title)
}

/// Standalone CLI or Cursor's bundled worker, with a saved chat for the UUID.
fn cursor_cli(home: &Path, id: &str) -> Option<Command> {
    let stores = fs::read_dir(home.join(".cursor/chats")).ok()?;
    if !stores
        .flatten()
        .any(|workspace| workspace.path().join(id).join("store.db").is_file())
    {
        return None;
    }
    let env = std::env::vars().collect();
    let programs = crate::installs::programs(home, &env, "cursor-agent");
    if let Some(program) = programs.found.iter().find(|p| {
        p.path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }) {
        return Some(Command::new(&program.path));
    }
    let worker = os::app_support(home, &env)
        .join("Cursor/User/globalStorage/anysphere.cursor-agent-worker/agent-cli")
        .join(".local/share/cursor-agent/versions");
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Local"));
    [local.join("cursor-agent/versions"), worker]
        .iter()
        .find_map(|versions| cursor_package(versions))
}

fn cursor_package(versions: &Path) -> Option<Command> {
    let folder = fs::read_dir(versions)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(|c: char| c.is_ascii_digit())
        })
        .map(|entry| entry.path())
        .filter(|path| path.join("node.exe").is_file() && path.join("index.js").is_file())
        .max()?;
    let mut command = Command::new(folder.join("node.exe"));
    command.arg(folder.join("index.js"));
    Some(command)
}

fn raise_terminal(title: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let class = "CASCADIA_HOSTING_WINDOW_CLASS\0"
        .encode_utf16()
        .collect::<Vec<_>>();
    let name = title.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    // SAFETY: both strings are NUL terminated and remain live for the call.
    let window = unsafe { FindWindowW(class.as_ptr(), name.as_ptr()) };
    !window.is_null() && os::bring_window_forward(window)
}

fn launch(home: &Path, mut cli: Command, cwd: &Path, title: &str) -> Result<bool, String> {
    let terminal = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Local"))
        .join("Microsoft/WindowsApps/wt.exe");
    // Windows Terminal parses semicolons as extra commands, even inside arguments.
    let safe = [cwd.as_os_str(), cli.get_program()]
        .into_iter()
        .chain(cli.get_args())
        .all(|arg| !arg.to_string_lossy().contains([';', '"', '\r', '\n']));
    if safe && terminal.is_file() {
        let mut wt = Command::new(terminal);
        wt.args([
            "-w",
            "new",
            "new-tab",
            "--title",
            title,
            "--suppressApplicationTitle",
            "-d",
        ])
        .arg(cwd)
        .arg(cli.get_program())
        .args(cli.get_args());
        os::configure_command(&mut wt);
        if os::spawn(&mut wt).is_ok() {
            return Ok(true);
        }
    }
    use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
    cli.current_dir(cwd).creation_flags(CREATE_NEW_CONSOLE);
    os::spawn(&mut cli)
        .map(|_| true)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "12345678-1234-1234-1234-123456789abc";

    #[test]
    fn cursor_desktop_uses_the_composer_id_even_without_a_folder() {
        let session = json!({"source":"cursor", "id":format!("cursor:{ID}"),
            "logPath":r"C:\Users\me\Cursor\User\globalStorage\state.vscdb"});
        let target = route(&session).unwrap();
        assert_eq!(
            crate::session_url(&target),
            Some(format!("cursor://anysphere.cursor-deeplink/agent?id={ID}"))
        );
        let malformed = json!({"kind":"cursor-desktop","id":format!("{ID}&other=1")});
        assert!(crate::session_url(&malformed).is_none());
    }

    #[test]
    fn only_idle_cli_rows_with_a_local_workspace_can_resume() {
        let mut row = json!({"source":"codex","id":ID,"client":"Codex CLI",
            "cwd":r"\\?\E:\项目 name","state":"idle"});
        assert_eq!(route(&row), Some(json!({"kind":"codex-cli","id":ID})));
        assert_eq!(folder(&row), Some(Path::new(r"E:\项目 name")));
        for (key, value) in [
            ("client", json!("Codex Desktop")),
            ("parentId", json!("parent")),
            ("archived", json!(true)),
            ("cwd", json!("project")),
            ("cwd", json!(r"\\host\share")),
            ("state", json!("running")),
            ("state", json!("waiting")),
            ("id", json!(format!("{ID};cmd"))),
        ] {
            let mut invalid = row.clone();
            invalid[key] = value;
            assert_eq!(route(&invalid), None, "{key}");
        }
        row["navigationTarget"] = json!({"kind":"cursor-cli","id":ID});
        assert_eq!(open(Path::new("."), &row), Some(Ok(false)));
    }

    #[test]
    fn antigravity_keeps_hud_managed_sessions_separate() {
        let mut session = json!({"source":"antigravity","id":format!("antigravity:{ID}"),
            "client":"Antigravity CLI","state":"idle","cwd":r"E:\project",
            "logPath":r"C:\.gemini\antigravity-cli\brain\example\logs\transcript.jsonl"});
        assert_eq!(
            route(&session),
            Some(json!({"kind":"antigravity-cli","id":ID}))
        );
        session["logPath"] = json!(r"C:\.gemini\antigravity-agent-hud\conversations\example.db");
        assert_eq!(route(&session), None);
    }

    #[test]
    fn only_an_idle_antigravity_cli_row_can_recover_a_missing_folder() {
        let mut row = json!({"source":"antigravity","id":format!("antigravity:{ID}"),
            "client":"Antigravity CLI","state":"idle","cwd":null,
            "logPath":format!(r"C:\.gemini\antigravity-cli\brain\{ID}\logs\transcript_full.jsonl")});
        assert_eq!(route(&row).unwrap()["kind"], "antigravity-cli");
        row["state"] = json!("running");
        assert!(route(&row).is_none());
        row["state"] = json!("idle");
        row["cwd"] = json!(r"\\host\share");
        assert!(route(&row).is_none());
        assert!(route(&json!({"source":"cursor","id":format!("cursor:{ID}"),
            "state":"idle","cwd":null}))
        .is_none());
    }

    #[test]
    fn cursor_hook_and_turn_log_use_the_same_cli_id() {
        let mut row = json!({"source":"cursor","id":format!("cursor:{ID}"),
            "state":"idle","cwd":r"D:\work","logPath":null});
        let expected = json!({"kind":"cursor-cli","id":ID});
        assert_eq!(route(&row).as_ref(), Some(&expected));
        row["logPath"] = json!(r"C:\.agenthud\data\clients\cursor\turns.jsonl");
        assert_eq!(route(&row).as_ref(), Some(&expected));
    }

    #[test]
    fn cursor_package_uses_the_latest_complete_install() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["2026.01-a", "2026.02-b", "2026.03-c", ".extract-123"] {
            let root = tmp.path().join(name);
            fs::create_dir(&root).unwrap();
            fs::write(root.join("node.exe"), []).unwrap();
            if name != "2026.03-c" {
                fs::write(root.join("index.js"), []).unwrap();
            }
        }
        let command = cursor_package(tmp.path()).unwrap();
        assert_eq!(command.get_program(), tmp.path().join("2026.02-b/node.exe"));
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [tmp.path().join("2026.02-b/index.js")]
        );
    }
}

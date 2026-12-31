//! Only an opted-in launch may add missing integrations. Refresh and the
//! check after a targeted fix always inspect the other clients read-only.
use agent_hud_runtime::brand::model::{self as brand, Fitting};
use agent_hud_runtime::l10n::tr;
use serde_json::{json, Value};
use std::sync::{Mutex, PoisonError, RwLock};
use tauri::{Emitter, Manager};
mod configuration;
#[path = "launch_check/tools.rs"]
mod tools;
static CONFIGURATION: RwLock<()> = RwLock::new(());
use tools::tools;

/// The last check's result, as Settings shows it.
#[derive(Default)]
pub struct LaunchCheck(Mutex<Option<Value>>);

/// How one fitting of one brand stands.
enum Outcome {
    /// It was there already.
    There,
    /// It was missing or older and went in now.
    Added,
    /// Optional and not yet installed.
    Missing,
    /// Ours but older than this copy, left as it is until the person asks.
    Older(String),
    /// The person turned it off in the client.
    Off(String),
    /// The app has no hook executable. Retrying in Settings cannot fix it.
    Unavailable(String),
    /// It is not there, and why.
    Failed(String),
    /// In place, but sessions running now cannot use it, and why: nothing
    /// here fixes that.
    Cut(String),
}

impl Outcome {
    fn of(result: Result<bool, String>) -> Self {
        match result {
            Ok(false) => Self::There,
            Ok(true) => Self::Added,
            Err(error) => Self::Failed(error),
        }
    }
    fn row(self, brand: &brand::Brand, fitting: Fitting) -> Value {
        let (state, note, fix) = match self {
            Self::There => ("there", None, None),
            Self::Added => ("added", None, None),
            Self::Missing => ("missing", None, Some("install")),
            Self::Older(note) => ("older", Some(note), Some("update")),
            Self::Off(note) => ("off", Some(note), Some("enable")),
            Self::Failed(error) => ("failed", Some(error), Some("install")),
            Self::Unavailable(note) => ("failed", Some(note), None),
            Self::Cut(note) => ("cut", Some(note), None),
        };
        // What running sessions need to take it, once it went in or changed.
        let after = matches!(state, "added" | "older").then(|| after(brand.id, fitting));
        json!({"brand": brand.id, "name": brand.name, "fitting": fitting,
            "state": state, "note": note, "fix": fix, "after": after})
    }
}

/// What the person does for running sessions to take a fitting that went in
/// or changed.
fn after(brand: &str, fitting: Fitting) -> String {
    match (brand, fitting) {
        ("claude", Fitting::Plugin) => {
            tr!("Claude Code sessions already running use it once you run /reload-plugins in them, or start them again.")
        }
        ("deepseek", Fitting::Plugin) => tr!("Restart DeepSeek Harness to load it."),
        (brand, Fitting::Hooks) if agent_hud_runtime::hooks::asks_again(brand) => {
            agent_hud_runtime::hooks::setup_step(brand).unwrap_or_default()
        }
        _ => tr!("Sessions already running take it after they restart."),
    }
}

/// Runs the check in the background and tells the Settings window when it
/// is done.
pub(crate) fn run(app: &tauri::AppHandle) {
    run_check(app, false);
}

pub(crate) fn at_startup(app: &tauri::AppHandle) {
    run_check(app, true);
}

fn run_check(app: &tauri::AppHandle, startup: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let report = check(&app, !startup);
        keep(&app, report.result);
        // The daemon should see the new client configuration on first read.
        // No HUD lock is held while waiting for the app-server.
        if startup && report.codex_enabled {
            agent_hud_runtime::restore_codex_sharing();
        }
    });
}

struct Report {
    result: Value,
    codex_enabled: bool,
}

// Pausing automatic hook and MCP edits must not change the separate
// preference for sharing live Codex turns.
fn clients(
    enabled: impl Fn(&str) -> bool,
    paused: impl Fn(&str) -> bool,
) -> (Vec<&'static brand::Brand>, bool) {
    let mut active: Vec<_> = brand::ALL
        .iter()
        .copied()
        .filter(|b| enabled(b.id))
        .collect();
    let codex = active.iter().any(|b| b.id == "codex");
    active.retain(|b| !paused(b.id));
    (active, codex)
}

fn keep(app: &tauri::AppHandle, result: Value) {
    *app.state::<LaunchCheck>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(result.clone());
    let _ = app.emit("agents:launch-check", result);
}

/// 演示模式使用示例状态，不读取本机组件。
fn stands(demo: bool, look: impl FnOnce() -> Outcome) -> Outcome {
    if demo {
        Outcome::There
    } else {
        look()
    }
}

pub(crate) fn paused(id: &str) -> bool {
    agent_hud_runtime::local_tools_directory()
        .is_ok_and(|d| agent_hud_runtime::hooks::paused(&d, id))
}

fn check(app: &tauri::AppHandle, recheck: bool) -> Report {
    let _guard = CONFIGURATION
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    let demo = crate::demo::leaves_clients_alone(app).is_err();
    let rows = agent_hud_runtime::brand_rows(&json!({})).unwrap_or(Value::Null);
    let here = |id: &str| {
        let row = rows
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["id"] == id);
        row.is_some_and(|row| row["here"] == true)
    };
    let service = app.try_state::<super::service::Service>();
    let auto_configure = !demo
        && !recheck
        && service.as_ref().is_some_and(|service| {
            service
                .backend
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .runtime
                .auto_configure_integrations()
        });
    let data = agent_hud_runtime::local_tools_directory().ok();
    // Resolve switches before locking hooks: snapshot reads take the backend first.
    let (active, codex_enabled) = clients(
        |id| {
            here(id)
                && service.as_ref().is_none_or(|service| {
                    let backend = service
                        .backend
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    backend.runtime.agent_on(id)
                })
        },
        |id| {
            data.as_ref()
                .is_some_and(|d| agent_hud_runtime::hooks::paused(d, id))
        },
    );
    let hooks = service.as_ref().filter(|_| !demo).map(|service| {
        let _action = service
            .hook_actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut hooks = service.hooks.lock().unwrap_or_else(PoisonError::into_inner);
        if !auto_configure {
            hooks.refresh_status();
        }
        hooks.status(true)
    });
    let mut all = Vec::new();
    for brand in active {
        for fitting in agent_hud_runtime::brand_fittings(brand) {
            let outcome = stands(demo, || match fitting {
                Fitting::Hooks | Fitting::Observer => hooks_outcome(hooks.as_ref(), brand),
                Fitting::Plugin if auto_configure => plugin(app, brand.id),
                Fitting::Plugin => inspect_plugin(app, brand.id),
                Fitting::Tools => tools(app, brand, auto_configure),
            });
            if !demo
                && brand.id == "codex"
                && fitting == Fitting::Hooks
                && matches!(outcome, Outcome::There)
            {
                if let Some(service) = service.as_ref() {
                    service
                        .backend
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .runtime
                        .check_hook_review(recheck);
                }
            }
            all.push(outcome.row(brand, fitting));
        }
    }
    let brands = summary(&all);
    Report {
        result: json!({"at": chrono::Utc::now().to_rfc3339(), "rows": all, "brands": brands}),
        codex_enabled: !demo && codex_enabled,
    }
}

/// For each brand with something wrong, the one row its page shows, with
/// the one button: older first, then failed; last a note that running
/// sessions cannot use one, which has no button. Disabled items are left alone.
fn summary(rows: &[Value]) -> Vec<Value> {
    let mut brands: Vec<Value> = Vec::new();
    // A disabled component keeps its Enable button without flagging the brand.
    let rank = |state: &Value| match state.as_str() {
        Some("older") => 1,
        Some("failed") => 2,
        Some("cut") => 3,
        _ => 4,
    };
    for row in rows.iter().filter(|row| rank(&row["state"]) < 4) {
        match brands.iter_mut().find(|kept| kept["brand"] == row["brand"]) {
            Some(kept) if rank(&row["state"]) < rank(&kept["state"]) => *kept = row.clone(),
            Some(_) => {}
            None => brands.push(row.clone()),
        }
    }
    brands
}

/// 未安装是正常状态。配置解析失败时保留实际的错误信息。
fn hooks_outcome(status: Option<&Value>, brand: &brand::Brand) -> Outcome {
    let Some(status) = status else {
        return Outcome::Failed(tr!("Agent HUD's hooks are not running"));
    };
    let mut rows = status["clients"].as_array().into_iter().flatten();
    let row = rows.find(|row| row["source"] == brand.id);
    let notice = |row: Option<&Value>| {
        row.and_then(|row| row["notice"].as_str())
            .or(status["notice"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| tr!("The hooks are not in its settings"))
    };
    if status["installable"] == false {
        return Outcome::Unavailable(notice(None));
    }
    match row {
        Some(row) if row["installed"] == true => Outcome::There,
        Some(row)
            if row["state"] == "missing" && row["notice"].is_null() && status["notice"].is_null() =>
        {
            Outcome::Missing
        }
        // Left as they are: updating them has the client ask for a review.
        Some(row)
            if row["state"] == "older" && agent_hud_runtime::hooks::asks_again(brand.id) =>
        {
            Outcome::Older(tr!(
                "Agent HUD's hooks in {{name}} are from an older version. Updating them makes {{name}} ask you to review them again before it runs them.",
                name = brand.name
            ))
        }
        Some(row) if row["state"] == "older" => Outcome::Older(notice(Some(row))),
        row => Outcome::Failed(notice(row)),
    }
}

fn inspect_plugin(app: &tauri::AppHandle, brand: &str) -> Outcome {
    match brand {
        "claude" => {
            let status = match super::claude_plugin::act(app, "status") {
                Ok(status) => status,
                Err(error) => return Outcome::Failed(error),
            };
            if status["enabled"] == false {
                return Outcome::Off(tr!("Claude Code has Agent HUD's plugin turned off, so messages to Claude Code sessions do not arrive. Turn it on in Claude Code's plugins."));
            }
            match status["fix"].as_str() {
                _ if status["installed"] != true => Outcome::Missing,
                Some("enable") => Outcome::Off(tr!("Turned off")),
                Some("update") => Outcome::Older(tr!(
                    "Claude Code runs an older Agent HUD plugin than this version's."
                )),
                _ => Outcome::There,
            }
        }
        "deepseek" => match super::deepseek_plugin::act(app, "status") {
            Err(error) => Outcome::Failed(error),
            Ok(status) if status["installed"] != true => Outcome::Missing,
            Ok(_) if super::deepseek_plugin::unloaded(app) => Outcome::Cut(tr!("DeepSeek Harness is open but has not loaded Agent HUD's plugin, so its sessions can't receive messages. Restart DeepSeek Harness. If this stays, it keeps its data in a folder Agent HUD doesn't know.")),
            Ok(_) => Outcome::There,
        },
        _ => Outcome::Failed(tr!("Agent HUD has no plugin for this agent")),
    }
}

fn plugin(app: &tauri::AppHandle, brand: &str) -> Outcome {
    match brand {
        "claude" => {
            if super::claude_plugin::standing(app).1 {
                return Outcome::Off(tr!("Claude Code has Agent HUD's plugin turned off, so messages to Claude Code sessions do not arrive. Turn it on in Claude Code's plugins."));
            }
            let outcome = Outcome::of(super::claude_plugin::ensure(app));
            match (&outcome, super::claude_plugin::standing(app).0.as_deref()) {
                (Outcome::Failed(_), _) => outcome,
                (_, Some("update")) => Outcome::Older(tr!(
                    "Claude Code runs an older Agent HUD plugin than this version's."
                )),
                _ => outcome,
            }
        }
        "deepseek" => match Outcome::of(super::deepseek_plugin::ensure(app)) {
            Outcome::There if super::deepseek_plugin::unloaded(app) => Outcome::Cut(tr!("DeepSeek Harness is open but has not loaded Agent HUD's plugin, so its sessions can't receive messages. Restart DeepSeek Harness. If this stays, it keeps its data in a folder Agent HUD doesn't know.")),
            outcome => outcome,
        },
        _ => Outcome::Failed(tr!("Agent HUD has no plugin for this agent")),
    }
}

/// Runs the fix a row offers (`fix`) for one fitting of one brand, as the
/// person asked with its button.
fn fix(app: &tauri::AppHandle, brand: &str, fitting: Fitting, fix: &str) -> Result<(), String> {
    crate::demo::leaves_clients_alone(app)?;
    let selected = brand::by_id(brand).ok_or("Unknown agent")?;
    if !agent_hud_runtime::brand_fittings(selected).contains(&fitting) {
        return Err("Unsupported integration for this agent".into());
    }
    if agent_hud_runtime::hooks::paused(&agent_hud_runtime::local_tools_directory()?, brand) {
        return Err("Resume this agent in Hooks & Plugins first".into());
    }
    match (fitting, fix) {
        (Fitting::Plugin, _) if brand == "claude" => {
            super::claude_plugin::act(app, fix).map(|_| ())
        }
        (Fitting::Plugin, _) if brand == "deepseek" => {
            super::deepseek_plugin::ensure(app).map(|_| ())
        }
        (Fitting::Tools, "enable") => super::mcp_clients::turn_on(app, brand),
        (Fitting::Tools, _) => super::mcp_clients::ensure(app, brand).map(|registration| {
            // The check after it reads whether a running Harness loaded them.
            if registration == super::mcp_clients::Registration::Added && brand == "deepseek" {
                super::deepseek_plugin::tools_cut(app, true);
            }
        }),
        (Fitting::Hooks | Fitting::Observer, _) => {
            let service = app
                .try_state::<super::service::Service>()
                .ok_or_else(|| tr!("Agent HUD's hooks are not running"))?;
            let mut hooks = service.hooks.lock().unwrap_or_else(PoisonError::into_inner);
            if fitting == Fitting::Hooks {
                hooks.update_client(brand)
            } else {
                hooks.configure_agent(brand, true)
            }
        }
        _ => Err("Unknown fix".into()),
    }
}

/// The last check's result (`status`), a new check (`run`), or one row's
/// fix and then a new check (`fix`, naming `brand`, `fitting` and the
/// row's `fix`), for the Settings window alone: null while the first check
/// is still running. A fix answers the check with what running sessions need
/// to take it (`after`).
#[tauri::command]
pub async fn native_launch_check(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    action: String,
    brand: Option<String>,
    fitting: Option<Fitting>,
    fix: Option<String>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("The launch check is shown in Settings".into());
    }
    let mut after_fix = None;
    match action.as_str() {
        "inventory" | "inspect" | "restore" | "repair" => {
            return tauri::async_runtime::spawn_blocking(move || {
                if action == "inventory" {
                    return configuration::inventory(&app).map(Value::Array);
                }
                if action == "inspect" {
                    let _guard = CONFIGURATION.read().unwrap_or_else(PoisonError::into_inner);
                    return configuration::handle(&app, &action, brand.as_deref());
                }
                let _guard = CONFIGURATION
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                let result = configuration::handle(&app, &action, brand.as_deref());
                *app.state::<LaunchCheck>()
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                result
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "status" => {}
        "run" | "fix" => {
            let again = app.clone();
            let result = tauri::async_runtime::spawn_blocking(move || {
                if action == "fix" {
                    let brand = brand.ok_or("A fix names its brand")?;
                    let fitting = fitting.ok_or("A fix names its fitting")?;
                    let what = fix.ok_or("A fix names what it does")?;
                    self::fix(&again, &brand, fitting, &what)?;
                    return Ok::<_, String>((
                        check(&again, true).result,
                        Some(after(&brand, fitting)),
                    ));
                }
                Ok((check(&again, true).result, None))
            })
            .await
            .map_err(|error| error.to_string())??;
            after_fix = result.1;
            keep(&app, result.0);
        }
        _ => return Err("Unknown launch check action".into()),
    }
    let kept = app.state::<LaunchCheck>();
    let result = kept
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let mut result = result.unwrap_or(Value::Null);
    if let (Some(after), Some(result)) = (after_fix, result.as_object_mut()) {
        result.insert("after".into(), json!(after));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pausing_hook_and_mcp_edits_does_not_disable_codex_sharing() {
        let codex = |id: &str| id == "codex";
        let (updates, sharing) = clients(codex, |_| false);
        assert!(sharing && updates.len() == 1);
        let (updates, sharing) = clients(codex, codex);
        assert!(sharing && updates.is_empty());
        let (_, sharing) = clients(|id| id == "claude", |_| false);
        assert!(!sharing);
    }

    #[test]
    fn a_missing_executable_never_offers_an_install_button() {
        let brand = brand::by_id("codex").unwrap();
        let status = json!({"installable":false, "notice":"No executable"});
        let row = hooks_outcome(Some(&status), brand).row(brand, Fitting::Hooks);
        assert_eq!(row["note"], "No executable");
        assert_eq!(row["state"], "failed");
        assert!(row["fix"].is_null() && row["after"].is_null());
        let missing = json!({"installable":true,"clients":[]});
        let row = hooks_outcome(Some(&missing), brand).row(brand, Fitting::Hooks);
        assert_eq!(row["fix"], "install");
    }

    #[test]
    fn a_brand_shows_its_one_row_older_first_and_what_the_person_turned_off_is_no_problem() {
        let row = |brand: &str, state: &str| json!({"brand": brand, "state": state});
        let rows = [
            row("codex", "there"),
            row("codex", "failed"),
            row("codex", "older"),
            row("claude", "added"),
            row("claude", "off"),
            row("kimi", "there"),
        ];
        let brands = summary(&rows);
        // Claude's plugin, turned off by the person, is not flagged.
        assert_eq!(brands.len(), 1);
        assert_eq!(brands[0]["state"], "older");
    }

    #[test]
    fn missing_hooks_are_optional_and_offer_manual_install() {
        let codex = brand::by_id("codex").unwrap();
        let status = json!({"clients":[{"source":"codex","installed":false,"state":"missing"}]});
        let row = hooks_outcome(Some(&status), codex).row(codex, Fitting::Hooks);
        assert_eq!(row["state"], "missing");
        assert_eq!(row["fix"], "install");
        assert!(summary(&[row]).is_empty());
        let mut failed = status;
        failed["notice"] = json!("Could not save the configuration");
        assert!(matches!(
            hooks_outcome(Some(&failed), codex),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn the_demo_shows_every_fitting_in_place_and_looks_into_no_client() {
        let shown = stands(true, || panic!("the demo looked into a client"));
        assert!(matches!(shown, Outcome::There));
        let found = stands(false, || Outcome::Missing);
        assert!(matches!(found, Outcome::Missing));
    }
}

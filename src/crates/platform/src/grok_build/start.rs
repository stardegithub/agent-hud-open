//! Create local conversations only on the already running desktop.
use super::pipe::{self, Client};
use crate::delivery::{
    models::{Model, Models},
    Failure, Provider, Result, StartReceipt, StartRequest,
};
use agent_hud_agents::brand::Means;
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn available(home: &Path) -> bool {
    super::daemon_dir(home).is_some_and(|dir| pipe::available(&dir)) && desktop_id().is_ok()
}

pub(super) fn desktop_id() -> Result<String> {
    let id = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .and_then(|dir| std::fs::read_to_string(dir.join("Cursor/molten/client-instance-id")).ok())
        .and_then(|text| uuid::Uuid::parse_str(text.trim()).ok())
        .filter(|id| !id.is_nil());
    id.map(|id| id.to_string()).ok_or_else(|| {
        Failure::Unavailable("Open the signed-in Cursor desktop to initialize its client ID".into())
    })
}

fn profile(home: &Path) -> Result<std::path::PathBuf> {
    super::daemon_dir(home)
        .ok_or_else(|| Failure::Unavailable("Grok Build profile is unavailable".into()))
}

fn catalog(data: &Value) -> Result<Models> {
    let models: Vec<_> = data["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["modelId"].as_str().filter(|s| !s.is_empty())?;
            Some(Model {
                id: id.to_owned(),
                name: row["displayName"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id)
                    .to_owned(),
                quota: None,
                supported_reasoning_efforts: None,
                default_reasoning_effort: None,
            })
        })
        .collect();
    if models.is_empty() {
        return Err(Failure::Unavailable("Grok Build returned no models".into()));
    }
    Ok(Models {
        provider: Provider::Cursor,
        default: data["defaultModelId"].as_str().map(str::to_owned),
        default_reasoning_effort: None,
        aliases: false,
        models,
    })
}

pub(crate) fn models(home: &Path) -> Result<Models> {
    let dir = profile(home)?;
    pipe::blocking(async {
        let mut client = Client::connect(&dir).await?;
        catalog(&client.call("ListModels", json!({})).await?)
    })
}

async fn requested_model(client: &mut Client, asked: &str) -> Result<Value> {
    let data = client.call("ListModels", json!({})).await?;
    let id = catalog(&data)?
        .resolve(asked)
        .ok_or_else(|| Failure::InvalidInput(format!("Unknown Grok Build model {asked}")))?;
    let max_mode = data["models"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| row["modelId"] == id && row["maxModeOnly"] == true);
    let mut resolved = client
        .call("ResolveModel", json!({"modelId":id,"maxMode":max_mode}))
        .await?;
    if resolved["requestedModel"]["modelId"] != id {
        return Err(Failure::Rejected(format!(
            "Grok Build could not select {id}"
        )));
    }
    Ok(resolved["requestedModel"].take())
}

pub(super) const HUD_INTERACTION_POLICY: u8 = 3;

fn create_request(session: &str, desktop: &str, folder: &Path) -> Result<Value> {
    let path = folder
        .to_str()
        .filter(|_| folder.is_absolute() && folder.is_dir())
        .ok_or_else(|| {
            Failure::InvalidInput("Grok Build requires an existing local project folder".into())
        })?;
    Ok(
        json!({"sessionId":session,"clientInstanceId":desktop,"local":{},
        "sessionOptions":{"workspacePaths":[path],"interactionPolicy":HUD_INTERACTION_POLICY}}),
    )
}

/// Windows Cursor uses the host shell for ASK_EVERY_TIME. Each command still needs approval.
fn permissions(session: &str, desktop: &str) -> Value {
    const ASK_EVERY_TIME: u8 = 3;
    const WORKSPACE: u8 = 2;
    const INSECURE_NONE: u8 = 1;
    json!({"sessionId":session,"clientInstanceId":desktop,"permissions":{
        "approvalMode":ASK_EVERY_TIME,"readBoundary":WORKSPACE,
        "userConfiguredPolicy":{"type":INSECURE_NONE,"readBoundary":WORKSPACE},
        "promptWorkspaceWrites":true,"smartAllowlistEnabled":false
    }})
}

pub(super) async fn push_permissions(client: &mut Client, session: &str, desktop: &str) -> bool {
    let pushed = client
        .call(
            "PushAgentHostSessionPermissions",
            permissions(session, desktop),
        )
        .await;
    matches!(pushed, Ok(response) if response["accepted"] == true)
}

pub(crate) fn start(home: &Path, folder: &Path, request: &StartRequest) -> Result<StartReceipt> {
    let session = uuid::Uuid::new_v4().to_string();
    let desktop = desktop_id()?;
    let create = create_request(&session, &desktop, folder)?;
    let dir = profile(home)?;
    let mut client_data = json!({"sessionId":session,"clientInstanceId":desktop,
        "messageId":request.request_id,"text":request.text});
    // Resolve before creating anything. An invalid model must not leave an empty conversation.
    let result = pipe::blocking(async {
        let mut client = Client::connect(&dir).await?;
        if let Some(model) = request.model.as_deref() {
            client_data["requestedModel"] = requested_model(&mut client, model).await?;
        }
        client.call("CreateSession", create).await?;
        if !push_permissions(&mut client, &session, &desktop).await {
            return Ok(Err(Failure::Rejected(
                "Cursor did not confirm session permissions. The first message was not sent."
                    .into(),
            )));
        }
        Ok(client.call("SendMessage", client_data).await)
    })?;
    let mut receipt = StartReceipt::blank(Provider::Cursor, request.request_id.clone());
    receipt.session_id = Some(format!("cursor:{session}"));
    receipt.channel = Some(Means::Queue);
    // Creation was confirmed. Preserve its id even if the first message lost its acknowledgement.
    match result {
        Ok(response) if response["turnId"].as_str().is_some_and(|s| !s.is_empty()) => {
            receipt.state = "started".into();
        }
        Err(Failure::Rejected(reason)) => {
            receipt.state = "rejected".into();
            receipt.reason = Some(format!(
                "Grok Build created the conversation but refused its first message ({reason})"
            ));
        }
        _ => {
            receipt.state = "uncertain".into();
            receipt.reason = Some(
                "Grok Build created the conversation. First message delivery is unconfirmed."
                    .into(),
            );
        }
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "read-only check against a running Grok Build desktop"]
    fn grok_build_desktop_offers_models_and_starts() {
        let home = crate::os::home_dir().unwrap();
        assert!(available(&home));
        let catalog = models(&home).unwrap();
        assert!(!catalog.models.is_empty());
        println!(
            "Grok Build desktop returned {} models",
            catalog.models.len()
        );
    }

    #[test]
    fn catalog_accepts_only_offered_models_and_reports_the_desktop_default() {
        let list = catalog(&json!({"defaultModelId":"default","models":[
            {"modelId":"default"},{"modelId":"second","displayName":"Test Model"},{}
        ]}))
        .unwrap();
        assert_eq!(list.default.as_deref(), Some("default"));
        assert_eq!(list.models.len(), 2);
        assert_eq!(list.resolve("Test Model").as_deref(), Some("second"));
        assert_eq!(list.resolve("unknown"), None);
        assert!(catalog(&json!({})).is_err());
    }

    #[test]
    fn local_start_passes_the_exact_folder_and_rejects_missing_paths() {
        let base = std::env::temp_dir();
        let request = create_request("session", "desktop", &base).unwrap();
        let push = permissions("session", "desktop");
        assert_eq!(request["clientInstanceId"], "desktop");
        assert_eq!(request["clientInstanceId"], push["clientInstanceId"]);
        assert_eq!(request["sessionId"], push["sessionId"]);
        assert_eq!(push["permissions"]["approvalMode"], 3);
        assert_eq!(push["permissions"]["userConfiguredPolicy"]["type"], 1);
        assert_eq!(push["permissions"]["readBoundary"], 2);
        assert_eq!(push["permissions"]["promptWorkspaceWrites"], true);
        assert_eq!(request["sessionOptions"]["interactionPolicy"], 3);
        assert_eq!(request["sessionOptions"]["workspacePaths"], json!([base]));
        assert!(request["local"].is_object());
        assert!(request.get("cloud").is_none());
        assert!(create_request("session", "desktop", Path::new(".")).is_err());
        assert!(create_request(
            "session",
            "desktop",
            &base.join(uuid::Uuid::new_v4().to_string())
        )
        .is_err());
    }
}

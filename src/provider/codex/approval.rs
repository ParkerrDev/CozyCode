//! The three approval protocols have different result shapes. Never convert
//! an unknown request into an executable action or grant a session-wide rule.
use super::field;
use crate::{Result, check, questions::Question, rpc::invalid};
use serde_json::{Value, json};

pub(super) const MCP: &str = "mcpServer/elicitation/request";
const PERMISSIONS: &str = "item/permissions/requestApproval";
const EXEC: &str = "item/commandExecution/requestApproval";
const FILE: &str = "item/fileChange/requestApproval";

pub(super) enum Reply {
    Decision,
    Tool,
    /// An empty form without a named tool or a matching provider turn.
    Confirmation,
    Turn(Value),
}

impl Reply {
    pub(super) fn permitted_by_sudo(&self) -> bool {
        match self {
            Self::Decision | Self::Tool | Self::Turn(_) => true,
            Self::Confirmation => false,
        }
    }

    pub(super) fn result(&self, approved: bool) -> Value {
        let action = if approved { "accept" } else { "decline" };
        match self {
            Self::Decision => json!({"decision":action}),
            Self::Tool | Self::Confirmation => {
                json!({"action":action, "content":approved.then(||json!({})), "_meta":null})
            }
            Self::Turn(profile) => json!({
                "scope":"turn", "permissions": if approved {profile.clone()} else { json!({}) }
            }),
        }
    }
}

fn tool(data: &Value) -> Result<String> {
    let server = field(data, "/params/serverName")?;
    let message = field(data, "/params/message")?;
    // Only empty confirmation forms. A form asking for input, an identity
    // challenge or a URL cannot be answered by a click on Allow once.
    let schema = data.pointer("/params/requestedSchema");
    check(
        field(data, "/params/mode")? == "form"
            && schema.and_then(|v| v.get("type")).and_then(Value::as_str) == Some("object")
            && schema
                .and_then(|v| v.get("properties"))
                .and_then(Value::as_object)
                .is_some_and(serde_json::Map::is_empty)
            && schema
                .and_then(|v| v.get("required"))
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
        "This connector requires a different form of approval",
    )?;
    let mut text = format!("{server}\n{message}");
    if let Some(meta) = data.pointer("/params/_meta").filter(|v| !v.is_null()) {
        if let Some(kind) = meta.get("codex_approval_kind") {
            check(kind == "mcp_tool_call", "Unknown approval type")?;
            let name = field(meta, "/tool_name")?;
            text = format!("{server} · {name}\n{message}");
        }
        if let Some(args) = meta
            .get("tool_params")
            .filter(|v| !v.is_null() && **v != json!({}))
        {
            text.push('\n');
            text.push_str(&serde_json::to_string_pretty(args)?);
        }
    }
    Ok(text)
}

fn requested(data: &Value) -> Result<(String, Reply)> {
    let fields = data
        .pointer("/params/permissions")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("Missing permissions"))?;
    let mut granted = serde_json::Map::new();
    for (key, value) in fields {
        check(
            matches!(key.as_str(), "network" | "fileSystem"),
            "Unknown permission",
        )?;
        if !value.is_null() {
            check(value.is_object(), "Invalid permissions")?;
            granted.insert(key.clone(), value.clone());
        }
    }
    check(!granted.is_empty(), "Empty permissions")?;
    let cwd = field(data, "/params/cwd")?;
    let details = serde_json::to_string_pretty(&granted)?;
    Ok((
        format!("Allow for this turn\n{cwd}\n{details}"),
        Reply::Turn(Value::Object(granted)),
    ))
}

fn command(data: &Value) -> Result<String> {
    let command = field(data, "/params/command").unwrap_or_default();
    let cwd = field(data, "/params/cwd").unwrap_or_default();
    let details = [
        "/params/networkApprovalContext",
        "/params/additionalPermissions",
    ]
    .into_iter()
    .filter_map(|p| data.pointer(p))
    .filter(|v| !v.is_null())
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    check(
        !command.is_empty() || !details.is_empty(),
        "Missing command details",
    )?;
    if let Some(choices) = data
        .pointer("/params/availableDecisions")
        .and_then(Value::as_array)
    {
        check(
            choices.iter().any(|v| v == "accept"),
            "One-time approval unavailable",
        )?;
    }
    let action = if command.is_empty() {
        "Allow access"
    } else {
        "Run command"
    };
    Ok(format!("{action}\n{command}\n{cwd}\n{details}"))
}

pub(super) fn parse(data: &Value, method: &str) -> Result<(Question, Reply)> {
    let why = field(data, "/params/reason").unwrap_or_default();
    let (body, reply) = match method {
        MCP => {
            let body = tool(data)?;
            let bound = data.pointer("/params/turnId").is_some_and(Value::is_string);
            let named = data
                .pointer("/params/_meta/codex_approval_kind")
                .is_some_and(|kind| kind == "mcp_tool_call");
            let reply = if bound && named {
                Reply::Tool
            } else {
                Reply::Confirmation
            };
            (body, reply)
        }
        PERMISSIONS => requested(data)?,
        EXEC => (command(data)?, Reply::Decision),
        FILE => {
            let path = field(data, "/params/grantRoot").unwrap_or_default();
            check(!path.is_empty() || !why.is_empty(), "Missing file details")?;
            (format!("Allow file changes\n{path}"), Reply::Decision)
        }
        _ => return Err(invalid("Unknown request")),
    };
    let q = Question {
        question: format!("{}\n{why}", body.trim()).trim().to_owned(),
        approval: true,
        ..Question::default()
    };
    q.validate()?;
    Ok((q, reply))
}

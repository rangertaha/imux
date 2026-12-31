//! What an agent needs to know of a session in one call, and the reach
//! of every method rather than only the tools': `session_overview` (its
//! panes, what each runs, which failed, its notices, services and agents),
//! `list_methods` and `call_method` (the host's methods and every
//! service's), `list_services`, `start_service` and `stop_service`, and
//! the sessions and panes as MCP resources, to attach as context.

use std::path::Path;

use serde_json::{Value, json};

use crate::client;
use crate::paths;
use crate::proto::Control;

/// What a session is now, as an agent starts on it: the session, its
/// panes (each with what runs in it, its folder, whether its shell runs a
/// command and how the last ended, whether it failed), the panes with
/// errors, the notices not seen, the services (each with what the kernel
/// measured), and the agents when the agents extension runs.
pub(super) fn overview(dir: &Path, args: &Value) -> Result<String, String> {
    let socket = super::socket(dir, args)?;
    let info = client::info(&socket).map_err(|err| absent(&socket, &err))?;
    let panes = client::control(&socket, Control::Panes)?;
    let panes: Vec<Value> = panes
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let status = &row["status"];
            json!({
                "pane": row["pane"],
                "title": row["title"],
                "description": row["description"],
                "kind": row["kind"],
                "workspace": row["workspace"],
                "focused": row["focused"],
                "program": status["program"],
                "running": status["running"],
                "cwd": status["cwd"],
                "idle_ms": status["idle_ms"],
                "exited": status["exited"],
                "exit_code": status["exit_code"],
                "shell": shell_of(&status["shell"]),
            })
        })
        .collect();
    let errors = client::control(&socket, crate::host::control_of("pane.errors", &json!({}))?)
        .unwrap_or(Value::Null);
    let notices = client::control(&socket, Control::Notices).unwrap_or(Value::Null);
    let unseen: Vec<&Value> = notices["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|notice| notice["seen"] != true)
        .collect();
    let services = services(&socket).unwrap_or_default();
    let agents = client::control(
        &socket,
        Control::Call {
            method: "agent.list".to_owned(),
            params: json!({}),
        },
    )
    .ok();
    Ok(json!({
        "session": info.name,
        "clients": info.clients,
        "size": info.size,
        "panes": panes,
        "errors": errors,
        "notices_unseen": unseen,
        "services": services,
        "agents": agents,
        "hint": "run_shell_command runs a command and answers with its output and exit code; read_pane reads a pane; list_methods lists every method call_method reaches",
    })
    .to_string())
}

/// A pane's shell as the overview gives it: whether it is hooked, runs a
/// command, how many ended and how the last did; not the rows its
/// commands are at (what waits read).
fn shell_of(shell: &Value) -> Value {
    let mut shell = shell.clone();
    if let Some(fields) = shell.as_object_mut() {
        for row in [
            "recent",
            "line_rows",
            "prompt_row",
            "cursor_row",
            "alternate",
        ] {
            fields.remove(row);
        }
    }
    shell
}

/// Why the session at `socket` cannot be reached, as every pane tool
/// says it: none of that name running, or what went wrong.
fn absent(socket: &Path, err: &std::io::Error) -> String {
    let name = socket
        .file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match err.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            client::no_session(&name)
        }
        _ => format!("session {name}: {err}"),
    }
}

/// The services, as an agent reads them: each extension (started or not)
/// and each other service joined, with what the kernel measured.
fn services(socket: &Path) -> Result<Vec<Value>, String> {
    let answer = client::control(socket, Control::Services)?;
    let joined = answer["services"].as_array().cloned().unwrap_or_default();
    let meter = |name: &Value| {
        joined
            .iter()
            .find(|about| about["name"] == *name)
            .map(|about| about["meter"].clone())
    };
    let mut listed: Vec<Value> = answer["extensions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|extension| {
            json!({
                "name": extension["name"],
                "kind": if crate::ext::own(extension["name"].as_str().unwrap_or("")).is_some() { "imux" } else { "extension" },
                "description": extension["description"],
                "role": extension["role"],
                "enabled": extension["autostart"],
                "started": extension["started"],
                "running": extension["running"],
                "meter": meter(&extension["name"]),
            })
        })
        .collect();
    // The services joined that no extension is: the session's own, a
    // Rune plugin's, a program's that joined by itself.
    for about in &joined {
        if listed.iter().any(|known| known["name"] == about["name"]) {
            continue;
        }
        let kind = if about["remote"] == true {
            "program"
        } else if about["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|cap| cap == "rune"))
        {
            "plugin"
        } else {
            // The session's own (chat, scripts): it runs as long as the
            // session, neither started nor stopped.
            "session"
        };
        listed.push(json!({
            "name": about["name"],
            "kind": kind,
            "switchable": kind != "session",
            "role": about["role"],
            "started": true,
            "running": true,
            "methods": about["methods"],
            "topics": about["topics"],
            "meter": about["meter"],
        }));
    }
    Ok(listed)
}

/// `list_services`.
pub(super) fn list_services(dir: &Path, args: &Value) -> Result<String, String> {
    let socket = super::socket(dir, args)?;
    Ok(json!(services(&socket)?).to_string())
}

/// `start_service` and `stop_service`: in this session, until it ends.
pub(super) fn switch_service(dir: &Path, args: &Value, on: bool) -> Result<String, String> {
    let name = imux_kernel::params::text(args, "name")?.ok_or("name: the service's")?;
    let mut asked = Control::Run { name, on: Some(on) };
    // A service's panes opened or closed with it: not while another
    // agent's command runs in one.
    super::shell::may_write(&super::socket(dir, args)?, &mut asked)?;
    let answer = super::control(dir, args, asked)?;
    Ok(answer.to_string())
}

/// `list_methods`: the host's methods, with the role each needs, what it
/// takes and gives; and each service's, by who provides them.
pub(super) fn list_methods(dir: &Path, args: &Value) -> Result<String, String> {
    let host: Vec<Value> = crate::api::METHODS
        .iter()
        .map(|method| {
            json!({
                "method": method.name,
                "role": method.role.name(),
                "params": method.params,
                "result": method.result,
                "about": method.about,
            })
        })
        .collect();
    // A session named is one there is; none named and none running, the
    // host's own are still listed.
    let answer =
        super::socket(dir, args).and_then(|socket| client::control(&socket, Control::Services));
    let named = args.get("session").is_some_and(|name| !name.is_null());
    let provided: Vec<Value> = if named { Some(answer?) } else { answer.ok() }
        .and_then(|answer| answer["services"].as_array().cloned())
        .into_iter()
        .flatten()
        .flat_map(|about| {
            let by = about["name"].clone();
            about["methods"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(move |method| json!({ "method": method, "provided_by": by }))
        })
        .collect();
    Ok(json!({ "session": host, "services": provided }).to_string())
}

/// `call_method {method, params?}`: any method, the session's or a
/// service's, as `imux call` calls it.
pub(super) fn call_method(dir: &Path, args: &Value) -> Result<String, String> {
    let method =
        imux_kernel::params::text(args, "method")?.ok_or("method: its name (list_methods)")?;
    let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    let mut call = Control::Call { method, params };
    // Writing to a pane another agent's command runs in, by its method's
    // name as by the tool's: refused alike.
    super::shell::may_write(&super::socket(dir, args)?, &mut call)?;
    let answer = super::control(dir, args, call)?;
    Ok(answer.to_string())
}

/// The resources: each session's overview, as context to attach.
pub(super) fn resources(dir: &Path) -> Value {
    let listed: Vec<Value> = paths::sessions(dir)
        .into_iter()
        .map(|name| {
            json!({
                "uri": format!("imux://session/{name}"),
                "name": format!("session {name}"),
                "title": format!("imux session {name}: its panes, services and agents"),
                "mimeType": "application/json",
            })
        })
        .collect();
    json!({ "resources": listed })
}

/// The resource templates: a session, a pane's text.
pub(super) fn templates() -> Value {
    json!({ "resourceTemplates": [
        {
            "uriTemplate": "imux://session/{session}",
            "name": "session",
            "title": "An imux session's overview",
            "mimeType": "application/json",
        },
        {
            "uriTemplate": "imux://session/{session}/pane/{pane}",
            "name": "pane",
            "title": "What a pane shows, with its last 200 lines of scrollback",
            "mimeType": "text/plain",
        },
    ]})
}

/// Resource `uri` read.
pub(super) fn read(dir: &Path, uri: &str) -> Result<Value, String> {
    let rest = uri
        .strip_prefix("imux://session/")
        .ok_or_else(|| format!("{uri}: not an imux resource (imux://session/NAME)"))?;
    let (session, pane) = match rest.split_once("/pane/") {
        Some((session, pane)) => (
            session,
            Some(
                pane.parse::<u32>()
                    .map_err(|_| format!("{uri}: a pane is a number"))?,
            ),
        ),
        None => (rest, None),
    };
    let args = json!({ "session": session });
    let (text, mime) = match pane {
        None => (overview(dir, &args)?, "application/json"),
        Some(pane) => {
            let answer = super::control(
                dir,
                &args,
                Control::Read {
                    pane: Some(pane),
                    scrollback: 200,
                },
            )?;
            (
                super::shape::lines(answer["text"].as_str().unwrap_or(""), 400),
                "text/plain",
            )
        }
    };
    Ok(json!({ "contents": [{ "uri": uri, "mimeType": mime, "text": text }] }))
}

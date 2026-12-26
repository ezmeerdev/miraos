//! Coding agent sessions. Each agent runs `mira-island hook <agent> <event>`,
//! which leaves a tiny status file that the island reads. Only the state, the
//! project folder name and the tool name are stored, never prompts or code.

use serde_json::{Map, Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Antigravity,
}

pub const AGENTS: [Agent; 3] = [Agent::Claude, Agent::Codex, Agent::Antigravity];

impl Agent {
    pub fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Antigravity => "antigravity",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::Codex => "Codex",
            Agent::Antigravity => "Antigravity",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        AGENTS.into_iter().find(|a| a.id() == s)
    }
}

/// Ordered by how much it deserves attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Idle,
    Done,
    Working,
    Waiting,
}

impl State {
    fn id(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Done => "done",
            State::Working => "working",
            State::Waiting => "waiting",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [State::Idle, State::Done, State::Working, State::Waiting]
            .into_iter()
            .find(|v| v.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Idle => "Ready",
            State::Done => "Done",
            State::Working => "Working",
            State::Waiting => "Needs you",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub agent: Agent,
    pub state: State,
    pub project: String,
    pub tool: String,
    /// Seconds since the last event.
    pub age: u64,
}

/// A missed "stop" event must not leave an agent busy for ever.
const STALE: Duration = Duration::from_secs(15 * 60);
const FORGET: Duration = Duration::from_secs(8 * 60 * 60);

pub fn status_dir() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("MiraIsland")
            .join("agents"),
    )
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Records one hook event. `event` is the state to show, or `end`.
pub fn record(dir: &Path, agent: &str, event: &str, payload: &str) -> io::Result<()> {
    let Some(agent) = Agent::parse(agent) else {
        return Ok(());
    };
    let v: Value =
        serde_json::from_str(payload.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    let text = |keys: &[&str]| keys.iter().find_map(|k| v.get(k).and_then(Value::as_str));

    let id: String = text(&["session_id", "conversationId"])
        .unwrap_or("default")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(64)
        .collect();
    let file = dir.join(format!("{}-{id}.status", agent.id()));
    let Some(state) = State::parse(event) else {
        return std::fs::remove_file(file).or(Ok(()));
    };

    // Antigravity's workspace is the project; its cwd may be a subfolder.
    let path = v
        .get("workspacePaths")
        .and_then(|p| p.get(0))
        .and_then(Value::as_str)
        .or_else(|| text(&["cwd"]))
        .unwrap_or("");
    let project = path
        .rsplit(['/', '\\'])
        .find(|p| !p.is_empty())
        .unwrap_or("");
    let tool = text(&["tool_name"])
        .or_else(|| v.get("toolCall")?.get("name")?.as_str())
        .unwrap_or("");

    std::fs::create_dir_all(dir)?;
    std::fs::write(
        file,
        format!(
            "{}\n{}\n{}\n",
            state.id(),
            clean(project, 60),
            clean(tool, 40)
        ),
    )
}

/// All known sessions, most urgent and most recent first.
pub fn load(dir: &Path, now: SystemTime) -> Vec<Session> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "status") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(agent) = name.split_once('-').and_then(|(a, _)| Agent::parse(a)) else {
            continue;
        };
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        let age = now.duration_since(modified).unwrap_or_default();
        if age > FORGET {
            let _ = std::fs::remove_file(path);
            continue;
        }
        let Ok(body) = std::fs::read_to_string(path) else {
            continue;
        };
        let mut lines = body.lines();
        let Some(mut state) = lines.next().and_then(State::parse) else {
            continue;
        };
        if state >= State::Working && age > STALE {
            state = State::Idle;
        }
        out.push(Session {
            agent,
            state,
            project: lines.next().unwrap_or("").to_string(),
            tool: lines.next().unwrap_or("").to_string(),
            age: age.as_secs(),
        });
    }
    out.sort_by(|a, b| b.state.cmp(&a.state).then(a.age.cmp(&b.age)));
    out
}

// ---- Connecting the agents ----------------------------------------------

const MARK: &str = "mira-island";

fn command(exe: &str, agent: Agent, state: &str) -> String {
    format!("\"{}\" hook {} {state}", exe.replace('\\', "/"), agent.id())
}

/// Adds (or with `exe == None` removes) our entries, leaving everything else.
fn edit_config(agent: Agent, config: &mut Value, exe: Option<&str>) -> Option<()> {
    let root = config.as_object_mut()?;
    if agent == Agent::Antigravity {
        root.remove(MARK);
        if let Some(exe) = exe {
            let run = |s: &str| json!({ "type": "command", "command": command(exe, agent, s), "timeout": 5 });
            root.insert(
                MARK.into(),
                json!({
                    "PreInvocation": [run("working")],
                    "PostToolUse": [{ "matcher": "*", "hooks": [run("working")] }],
                    "Stop": [run("done")],
                }),
            );
        }
        return Some(());
    }

    let mut events = vec![
        ("SessionStart", "idle"),
        ("UserPromptSubmit", "working"),
        ("PreToolUse", "working"),
        ("PostToolUse", "working"),
        ("PermissionRequest", "waiting"),
        ("Stop", "done"),
    ];
    if agent == Agent::Claude {
        events.push(("SessionEnd", "end"));
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()?;
    for (event, state) in events {
        let list = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()?;
        list.retain(|group| !group.to_string().contains(MARK));
        if let Some(exe) = exe {
            list.push(json!({
                "hooks": [{ "type": "command", "command": command(exe, agent, state), "timeout": 5 }]
            }));
        }
    }
    hooks.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
    if hooks.is_empty() {
        root.remove("hooks");
    }
    Some(())
}

fn config_path(home: &Path, agent: Agent) -> (PathBuf, PathBuf) {
    let (dir, file) = match agent {
        Agent::Claude => (".claude", ".claude/settings.json"),
        Agent::Codex => (".codex", ".codex/hooks.json"),
        Agent::Antigravity => (".gemini", ".gemini/config/hooks.json"),
    };
    (home.join(dir), home.join(file))
}

/// Connects or disconnects every installed agent and reports what happened.
pub fn connect(home: &Path, exe: Option<&str>) -> String {
    let mut report = String::new();
    for agent in AGENTS {
        let (dir, path) = config_path(home, agent);
        let line = if !dir.is_dir() {
            "not installed".to_string()
        } else {
            match update_file(agent, &path, exe) {
                Ok(()) if exe.is_some() => "connected".into(),
                Ok(()) => "disconnected".into(),
                Err(e) => format!("left unchanged: {e}"),
            }
        };
        report += &format!("{}: {line}\n", agent.name());
    }
    report
}

fn update_file(agent: Agent, path: &Path, exe: Option<&str>) -> io::Result<()> {
    let invalid = || io::Error::other("the settings file is not in the expected JSON format");
    let old = match std::fs::read_to_string(path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if old.is_none() && exe.is_none() {
        return Ok(());
    }
    let body = old.as_deref().unwrap_or("").trim_start_matches('\u{feff}');
    let mut config: Value = if body.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(body).map_err(|_| invalid())?
    };
    edit_config(agent, &mut config, exe).ok_or_else(invalid)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Keep the file as it was before we first touched it.
    let backup = path.with_extension("json.mira-backup");
    if let Some(old) = old
        && !backup.exists()
    {
        std::fs::write(backup, old)?;
    }
    let temp = path.with_extension("json.mira-new");
    std::fs::write(&temp, serde_json::to_string_pretty(&config)?)?;
    std::fs::rename(temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mira-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn events_become_sessions_and_end() {
        let dir = temp("events");
        record(
            &dir,
            "claude",
            "working",
            r#"{"session_id":"a","cwd":"C:\\x\\shop","tool_name":"Bash","prompt":"secret"}"#,
        )
        .unwrap();
        record(&dir, "antigravity", "waiting", r#"{"conversationId":"b","workspacePaths":["/w/site"],"toolCall":{"name":"run_command"}}"#).unwrap();
        let all = load(&dir, SystemTime::now());
        assert_eq!(all[0].project, "site");
        assert_eq!(all[0].tool, "run_command");
        assert_eq!(
            (all[1].agent, all[1].state, all[1].project.as_str()),
            (Agent::Claude, State::Working, "shop")
        );
        assert!(
            !std::fs::read_to_string(dir.join("claude-a.status"))
                .unwrap()
                .contains("secret")
        );

        let later = SystemTime::now() + STALE + Duration::from_secs(5);
        assert!(load(&dir, later).iter().all(|s| s.state == State::Idle));
        record(&dir, "claude", "end", r#"{"session_id":"a"}"#).unwrap();
        assert_eq!(load(&dir, SystemTime::now()).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connect_keeps_existing_settings_and_undoes_cleanly() {
        let home = temp("connect");
        for d in [".claude", ".codex", ".gemini"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let settings = home.join(".claude/settings.json");
        let original = json!({"theme":"dark","hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}]}});
        std::fs::write(&settings, original.to_string()).unwrap();
        let read = |p: &Path| -> Value {
            serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
        };

        connect(&home, Some(r"C:\a b\mira-island.exe"));
        connect(&home, Some(r"C:\a b\mira-island.exe"));
        let now = read(&settings);
        assert_eq!(now["theme"], "dark");
        assert_eq!(now["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(
            now["hooks"]["Stop"][1]["hooks"][0]["command"],
            "\"C:/a b/mira-island.exe\" hook claude done"
        );
        assert!(read(&home.join(".gemini/config/hooks.json"))[MARK]["Stop"].is_array());
        assert!(read(&home.join(".codex/hooks.json"))["hooks"]["PermissionRequest"].is_array());

        connect(&home, None);
        assert_eq!(read(&settings), original);

        std::fs::write(&settings, "{ broken").unwrap();
        assert!(connect(&home, Some("x/mira-island.exe")).contains("Claude: left unchanged"));
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{ broken");
        std::fs::remove_dir_all(home).unwrap();
    }
}

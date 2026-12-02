//! Claude Code ao vivo: os hooks do Claude Code mandam cada evento para a ilha.
//!
//! A ilha escuta no socket Unix `$XDG_RUNTIME_DIR/dynamic-island-claude.sock` (só o seu
//! usuário acessa). Cada conexão traz um JSON, o mesmo que o Claude Code passa para o
//! hook na entrada padrão. `tools/claude-hook.sh` faz esse envio e
//! `tools/install-claude-hooks.sh` instala os hooks em `~/.claude/settings.json`.
//!
//! Eventos usados: `SessionStart`, `UserPromptSubmit` (começou a trabalhar),
//! `PreToolUse` (qual ferramenta está usando), `Notification` (precisa de você),
//! `Stop` (terminou) e `SessionEnd`.

use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

const MAX_BODY: u64 = 1024 * 1024;
/// Sessão sem evento por esse tempo sai da lista.
const FORGET_MS: i64 = 3 * 3600 * 1000;
/// Só avisa que terminou se trabalhou pelo menos isso (respostas rápidas não notificam).
const NOTIFY_DONE_AFTER_MS: i64 = 30_000;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    dir.join("dynamic-island-claude.sock")
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

fn short(s: &str, n: usize) -> String {
    let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= n {
        one_line
    } else {
        format!("{}…", one_line.chars().take(n - 1).collect::<String>())
    }
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// Fase e texto curto da ferramenta: ("EDIT", "Edit · main.rs").
fn describe_tool(tool: &str, input: &Value) -> (&'static str, String) {
    let s = |k: &str| input[k].as_str().unwrap_or("");
    match tool {
        "Read" => ("READ", format!("Lendo {}", file_name(s("file_path")))),
        "Grep" => ("READ", format!("Procurando “{}”", short(s("pattern"), 40))),
        "Glob" | "LS" => ("READ", format!("Listando {}", short(if s("pattern").is_empty() { s("path") } else { s("pattern") }, 40))),
        "Edit" | "MultiEdit" => ("EDIT", format!("Editando {}", file_name(s("file_path")))),
        "Write" => ("EDIT", format!("Escrevendo {}", file_name(s("file_path")))),
        "NotebookEdit" => ("EDIT", format!("Editando {}", file_name(s("notebook_path")))),
        "Bash" => {
            let cmd = s("command");
            let phase = if ["test", "pytest", "jest", "vitest", "cargo check", "cargo build", "npm run", "playwright", "mvn", "gradle"]
                .iter()
                .any(|k| cmd.contains(k))
            {
                "TEST"
            } else {
                "RUN"
            };
            let label = if s("description").is_empty() { short(cmd, 60) } else { short(s("description"), 60) };
            (phase, label)
        }
        "WebFetch" | "WebSearch" => ("WEB", if s("query").is_empty() { short(s("url"), 50) } else { format!("Pesquisando “{}”", short(s("query"), 40)) }),
        "Task" | "Agent" => ("TASK", format!("Subagente: {}", short(s("description"), 50))),
        "TodoWrite" => ("PLAN", "Atualizando a lista de tarefas".into()),
        other => ("RUN", short(other, 40)),
    }
}

#[derive(Clone)]
struct Session {
    id: String,
    project: String,
    /// idle, working, waiting, done
    status: &'static str,
    prompt: String,
    phase: &'static str,
    tool: String,
    tools: u32,
    started: i64,
    finished: Option<i64>,
    message: String,
    updated: i64,
    /// fases por onde passou nesta rodada
    phases: Vec<&'static str>,
}

/// Aviso para a notificação do sistema.
pub struct Alert {
    pub summary: String,
    pub body: String,
}

#[derive(Clone, Default)]
pub struct Claude {
    sessions: Arc<Mutex<Vec<Session>>>,
}

impl Claude {
    pub fn start(alert: impl Fn(Alert) + Send + 'static) -> Claude {
        let claude = Claude::default();
        let path = socket_path();
        // socket velho de uma ilha que caiu
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("dynamic-island: não consegui abrir {} ({e}); Claude Code desligado", path.display());
                return claude;
            }
        };
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        let me = claude.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut body = Vec::new();
                if stream.take(MAX_BODY).read_to_end(&mut body).is_err() {
                    continue;
                }
                if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                    if let Some(a) = me.event(&v) {
                        alert(a);
                    }
                }
            }
        });
        claude
    }

    fn event(&self, v: &Value) -> Option<Alert> {
        let kind = v["hook_event_name"].as_str()?;
        let id: String = v["session_id"].as_str()?.chars().take(80).collect();
        let now = now_ms();
        let cwd = v["cwd"].as_str().unwrap_or("");
        let mut list = self.sessions.lock().unwrap();
        list.retain(|s| now - s.updated < FORGET_MS);
        if kind == "SessionEnd" {
            list.retain(|s| s.id != id);
            return None;
        }
        let pos = match list.iter().position(|s| s.id == id) {
            Some(p) => p,
            None => {
                list.push(Session {
                    id: id.clone(),
                    project: String::new(),
                    status: "idle",
                    prompt: String::new(),
                    phase: "",
                    tool: String::new(),
                    tools: 0,
                    started: now,
                    finished: None,
                    message: String::new(),
                    updated: now,
                    phases: Vec::new(),
                });
                list.len() - 1
            }
        };
        let s = &mut list[pos];
        if !cwd.is_empty() {
            s.project = short(&file_name(cwd.trim_end_matches('/')), 40);
        }
        s.updated = now;
        match kind {
            "SessionStart" => {}
            "UserPromptSubmit" => {
                s.status = "working";
                s.prompt = short(v["prompt"].as_str().unwrap_or(""), 220);
                s.started = now;
                s.finished = None;
                s.tools = 0;
                s.tool.clear();
                s.phase = "";
                s.phases.clear();
                s.message.clear();
            }
            "PreToolUse" => {
                let (phase, label) = describe_tool(v["tool_name"].as_str().unwrap_or(""), &v["tool_input"]);
                if s.status != "working" {
                    s.status = "working";
                    if s.finished.is_some() {
                        s.started = now;
                        s.finished = None;
                    }
                }
                s.phase = phase;
                s.tool = label;
                s.tools += 1;
                if !s.phases.contains(&phase) {
                    s.phases.push(phase);
                }
                s.message.clear();
            }
            "PostToolUse" => {
                // a permissão foi dada (ou nem precisou): volta a trabalhar
                if s.status == "waiting" {
                    s.status = "working";
                    s.message.clear();
                }
            }
            "Notification" => {
                let msg = short(v["message"].as_str().unwrap_or("Claude precisa de você"), 160);
                // "esperando sua resposta" depois de terminar não é pedido novo
                if s.status == "done" && msg.to_lowercase().contains("waiting for your input") {
                    return None;
                }
                s.status = "waiting";
                s.message = msg.clone();
                let project = s.project.clone();
                return Some(Alert { summary: format!("Claude precisa de você · {project}"), body: msg });
            }
            "Stop" => {
                s.status = "done";
                s.finished = Some(now);
                s.phase = "DONE";
                let took = now - s.started;
                if took >= NOTIFY_DONE_AFTER_MS {
                    let mins = took / 60_000;
                    let dur = if mins > 0 { format!("{mins} min") } else { format!("{} s", took / 1000) };
                    let body = if s.prompt.is_empty() { format!("Em {dur} · {} ferramentas", s.tools) } else { format!("{}\nEm {dur} · {} ferramentas", short(&s.prompt, 90), s.tools) };
                    return Some(Alert { summary: format!("Claude terminou · {}", s.project), body });
                }
            }
            _ => {}
        }
        None
    }

    pub fn snapshot_json(&self) -> String {
        let now = now_ms();
        let mut list = self.sessions.lock().unwrap().clone();
        list.retain(|s| now - s.updated < FORGET_MS);
        // precisa de você, trabalhando, terminou; depois a mais recente
        let rank = |s: &Session| match s.status {
            "waiting" => 0,
            "working" => 1,
            "done" => 2,
            _ => 3,
        };
        list.sort_by_key(|s| (rank(s), std::cmp::Reverse(s.updated)));
        let sessions: Vec<Value> = list
            .iter()
            .map(|s| {
                json!({ "id": s.id, "project": s.project, "status": s.status, "prompt": s.prompt,
                        "phase": s.phase, "phases": s.phases, "tool": s.tool, "tools": s.tools,
                        "started": s.started, "finished": s.finished, "message": s.message, "updated": s.updated })
            })
            .collect();
        json!({ "sessions": sessions, "socket": socket_path().display().to_string() }).to_string()
    }
}

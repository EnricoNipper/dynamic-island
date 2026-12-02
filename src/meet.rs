//! Ponte com a extensão do Chrome que lê o Google Meet e o Google Chat.
//!
//! A ilha escuta em `127.0.0.1:47823`. Rotas (todas `POST`):
//! - `/meet`: estado da call do Meet; a resposta traz os comandos do Meet.
//! - `/gchat`: estado do Google Chat (conversas e mensagens da conversa aberta).
//! - `/poll`: a extensão pergunta, uma vez por segundo, se há comandos da ilha.
//! - `/gmail`: e-mails não lidos dos marcadores escolhidos (feed Atom do Gmail).
//! - `/probe`: estrutura da página do Chat, para ajustar os seletores (vai para
//!   `$XDG_RUNTIME_DIR/island-gchat-probe.json`).
//!
//! Só aceitamos pedidos com o `Origin` da nossa extensão: páginas da web não conseguem
//! forjar esse cabeçalho.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const ADDR: &str = "127.0.0.1:47823";
/// ID fixo da extensão (vem do campo `key` em `chrome-extension/manifest.json`).
pub const EXTENSION_ORIGIN: &str = "chrome-extension://klopfhghminldaidgleabcoaoobfnhac";
const MAX_BODY: usize = 1024 * 1024;
/// Sem notícias da extensão por esse tempo, consideramos que não há call.
const STALE: Duration = Duration::from_secs(5);

/// Estado que a extensão manda. Os campos são validados aqui antes de ir para a interface.
#[derive(Deserialize, Serialize, Clone, Default)]
pub struct MeetState {
    pub phase: String,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub joined_at: Option<f64>,
    #[serde(default)]
    pub mic_muted: Option<bool>,
    #[serde(default)]
    pub cam_off: Option<bool>,
    #[serde(default)]
    pub participants: Option<u32>,
    #[serde(default)]
    pub names: Vec<String>,
}

impl MeetState {
    fn sanitized(mut self) -> Self {
        if !matches!(self.phase.as_str(), "call" | "lobby") {
            return MeetState { phase: "none".into(), ..Default::default() };
        }
        let cut = |s: String, n: usize| s.chars().take(n).collect::<String>();
        self.code = self.code.map(|s| cut(s, 20));
        self.title = self.title.map(|s| cut(s, 120));
        self.names = self.names.into_iter().take(12).map(|s| cut(s, 60)).collect();
        self
    }
}

#[derive(Default)]
struct Shared {
    state: Option<(MeetState, Instant)>,
    commands: Vec<String>,
    /// A extensão já falou com a ilha alguma vez (para a interface saber se está instalada).
    seen: bool,
    /// Último estado do Google Chat (JSON já validado) e quando chegou.
    gchat: Option<(serde_json::Value, Instant)>,
    gchat_commands: Vec<serde_json::Value>,
    /// Último estado que a extensão informou em /poll (registrado no log quando muda).
    ext_status: String,
    /// Gmail: marcadores com os e-mails não lidos, ids já vistos e e-mails novos a avisar.
    gmail: Option<(serde_json::Value, Instant)>,
    gmail_seen: std::collections::HashSet<String>,
    gmail_new: Vec<GmailNew>,
    gmail_refresh: bool,
}

/// E-mail novo num marcador, para a notificação do sistema.
pub struct GmailNew {
    pub label: String,
    pub title: String,
    pub author: String,
    pub link: String,
}

/// Marcadores do Gmail lidos pela ilha (`"gmail": { "labels": [...] }` no config.json).
pub fn gmail_labels() -> Vec<String> {
    let v: serde_json::Value = std::fs::read_to_string(crate::calendar::config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let list: Vec<String> = v["gmail"]["labels"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(|s| s.chars().take(80).collect()).take(12).collect())
        .unwrap_or_default();
    if list.is_empty() {
        ["github/deploy", "github/atribuicao", "github/review", "github/mencao"].map(String::from).to_vec()
    } else {
        list
    }
}

#[derive(Clone, Default)]
pub struct Meet(Arc<Mutex<Shared>>);

impl Meet {
    /// Comando vindo da interface da ilha.
    pub fn command(&self, cmd: &str) {
        if matches!(cmd, "mic" | "cam" | "leave" | "show") {
            let mut s = self.0.lock().unwrap();
            if s.commands.len() < 16 {
                s.commands.push(cmd.to_string());
            }
        }
    }

    /// Comando para o Google Chat: `open` (id), `send` (id, texto), `show` ou `probe`.
    pub fn gchat_command(&self, cmd: serde_json::Value) {
        let mut s = self.0.lock().unwrap();
        if s.gchat_commands.len() < 16 {
            s.gchat_commands.push(cmd);
        }
    }

    /// Estado do Google Chat em JSON para a interface.
    pub fn gchat_json(&self) -> String {
        let s = self.0.lock().unwrap();
        match &s.gchat {
            Some((v, at)) if at.elapsed() < Duration::from_secs(90) => {
                let mut v = v.clone();
                v["connected"] = true.into();
                v.to_string()
            }
            _ => serde_json::json!({ "connected": false, "extension": s.seen }).to_string(),
        }
    }

    /// Estado do Gmail em JSON para a interface.
    pub fn gmail_json(&self) -> String {
        let s = self.0.lock().unwrap();
        match &s.gmail {
            Some((v, at)) if at.elapsed() < Duration::from_secs(300) => v.to_string(),
            _ => serde_json::json!({ "labels": [], "connected": false, "extension": s.seen }).to_string(),
        }
    }

    /// E-mails novos desde a última chamada (para notificar).
    pub fn take_gmail_new(&self) -> Vec<GmailNew> {
        std::mem::take(&mut self.0.lock().unwrap().gmail_new)
    }

    /// Pede para a extensão reler o Gmail agora.
    pub fn gmail_refresh(&self) {
        self.0.lock().unwrap().gmail_refresh = true;
    }

    /// Código da call em que você está agora, se houver.
    pub fn current_code(&self) -> Option<String> {
        let s = self.0.lock().unwrap();
        match &s.state {
            Some((st, at)) if at.elapsed() < STALE && st.phase == "call" => st.code.clone(),
            _ => None,
        }
    }

    /// Estado atual em JSON para a interface.
    pub fn snapshot_json(&self) -> String {
        let s = self.0.lock().unwrap();
        let state = match &s.state {
            Some((st, at)) if at.elapsed() < STALE => st.clone(),
            _ => MeetState { phase: "none".into(), ..Default::default() },
        };
        let mut v = serde_json::to_value(state).unwrap_or_default();
        v["extension"] = serde_json::Value::Bool(s.seen);
        v.to_string()
    }

    pub fn serve(self) {
        let listener = match TcpListener::bind(ADDR) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("dynamic-island: não consegui escutar em {ADDR} ({e}); Meet desligado");
                return;
            }
        };
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let meet = self.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let _ = meet.handle(stream);
                });
            }
        });
    }

    fn handle(&self, stream: TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));

        let mut origin = String::new();
        let mut length = 0usize;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                let v = v.trim();
                match k.trim().to_ascii_lowercase().as_str() {
                    "origin" => origin = v.to_string(),
                    "content-length" => length = v.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }

        let mut out = stream;
        if origin != EXTENSION_ORIGIN {
            return respond(&mut out, "403 Forbidden", "{}");
        }
        if method != "POST" || !matches!(path, "/meet" | "/gchat" | "/poll" | "/probe" | "/gmail") {
            return respond(&mut out, "404 Not Found", "{}");
        }
        if length > MAX_BODY {
            return respond(&mut out, "413 Payload Too Large", "{}");
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body)?;

        match path {
            "/poll" => {
                let (meet, gchat, refresh) = {
                    let mut s = self.0.lock().unwrap();
                    s.seen = true;
                    let status: String = String::from_utf8_lossy(&body).chars().take(600).collect();
                    if status != s.ext_status && status.len() > 2 {
                        eprintln!("dynamic-island: extensão: {status}");
                        s.ext_status = status;
                    }
                    (std::mem::take(&mut s.commands), std::mem::take(&mut s.gchat_commands), std::mem::take(&mut s.gmail_refresh))
                };
                let reply = serde_json::json!({ "meet": meet, "gchat": gchat,
                    "gmail_labels": gmail_labels(), "gmail_refresh": refresh }).to_string();
                return respond(&mut out, "200 OK", &reply);
            }
            "/gchat" => {
                let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
                    return respond(&mut out, "400 Bad Request", "{}");
                };
                let v = sanitize_gchat(v);
                let mut s = self.0.lock().unwrap();
                if s.gchat.is_none() {
                    eprintln!(
                        "dynamic-island: Google Chat conectado ({} conversas, conversa aberta: {})",
                        v["convs"].as_array().map_or(0, |a| a.len()),
                        if v["open"].is_object() { "sim" } else { "não" }
                    );
                }
                s.seen = true;
                s.gchat = Some((v, Instant::now()));
                return respond(&mut out, "200 OK", "{}");
            }
            "/gmail" => {
                let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
                    return respond(&mut out, "400 Bad Request", "{}");
                };
                let v = sanitize_gmail(v);
                let mut s = self.0.lock().unwrap();
                let first = s.gmail.is_none();
                // e-mails que ainda não vimos viram notificação (menos na primeira leitura)
                let mut fresh = Vec::new();
                for l in v["labels"].as_array().into_iter().flatten() {
                    for it in l["items"].as_array().into_iter().flatten() {
                        let id = format!("{}|{}", l["label"].as_str().unwrap_or(""), it["id"].as_str().unwrap_or(""));
                        if s.gmail_seen.insert(id) && !first {
                            fresh.push(GmailNew {
                                label: l["label"].as_str().unwrap_or("").into(),
                                title: it["title"].as_str().unwrap_or("").into(),
                                author: it["author"].as_str().unwrap_or("").into(),
                                link: it["link"].as_str().unwrap_or("").into(),
                            });
                        }
                    }
                }
                if first {
                    let total: u64 = v["labels"].as_array().into_iter().flatten().filter_map(|l| l["count"].as_u64()).sum();
                    eprintln!("dynamic-island: Gmail conectado ({total} não lidos nos marcadores)");
                }
                s.gmail_new.extend(fresh.into_iter().take(5));
                s.gmail = Some((v, Instant::now()));
                return respond(&mut out, "200 OK", "{}");
            }
            "/probe" => {
                let dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into());
                let path = std::path::Path::new(&dir).join("island-gchat-probe.json");
                use std::os::unix::fs::OpenOptionsExt;
                let ok = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&path)
                    .and_then(|mut f| f.write_all(&body))
                    .is_ok();
                eprintln!("dynamic-island: diagnóstico do Google Chat em {}", path.display());
                return respond(&mut out, if ok { "200 OK" } else { "500 Internal Server Error" }, "{}");
            }
            _ => {}
        }

        let state: MeetState = match serde_json::from_slice(&body) {
            Ok(s) => s,
            Err(_) => return respond(&mut out, "400 Bad Request", "{}"),
        };

        let commands = {
            let mut s = self.0.lock().unwrap();
            s.seen = true;
            s.state = Some((state.sanitized(), Instant::now()));
            std::mem::take(&mut s.commands)
        };
        respond(&mut out, "200 OK", &serde_json::json!({ "commands": commands }).to_string())
    }
}

/// Gmail: marcadores e e-mails, só com os campos que a interface usa.
fn sanitize_gmail(v: serde_json::Value) -> serde_json::Value {
    use serde_json::{json, Value};
    let s = |v: &Value, n: usize| -> Value {
        v.as_str().map(|t| Value::from(t.chars().take(n).collect::<String>())).unwrap_or(Value::Null)
    };
    let labels: Vec<Value> = v["labels"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(12)
                .map(|l| {
                    let items: Vec<Value> = l["items"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .take(20)
                                .map(|it| {
                                    // só links do Gmail
                                    let link = it["link"].as_str().filter(|u| {
                                        u.starts_with("https://mail.google.com/") || u.starts_with("http://mail.google.com/")
                                    });
                                    json!({ "id": s(&it["id"], 80), "title": s(&it["title"], 200),
                                            "summary": s(&it["summary"], 300), "author": s(&it["author"], 80),
                                            "link": link.map(|u| u.replacen("http://", "https://", 1)), "time": s(&it["time"], 30) })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({ "label": s(&l["label"], 80), "count": l["count"].as_u64().unwrap_or(0).min(9999),
                            "items": items, "error": s(&l["error"], 120) })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "labels": labels, "connected": true })
}

/// Mantém só os campos que a interface usa, com limites de tamanho.
fn sanitize_gchat(v: serde_json::Value) -> serde_json::Value {
    use serde_json::{json, Value};
    let s = |v: &Value, n: usize| -> Value {
        v.as_str().map(|t| Value::from(t.chars().take(n).collect::<String>())).unwrap_or(Value::Null)
    };
    let convs: Vec<Value> = v["convs"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(40)
                .map(|c| {
                    json!({
                        "id": s(&c["id"], 120),
                        "name": s(&c["name"], 80),
                        "unread": c["unread"].as_u64().unwrap_or(0).min(999),
                        "last": s(&c["last"], 200),
                        "time": s(&c["time"], 20),
                        "huddle": c["huddle"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let open = &v["open"];
    let open = if open.is_object() {
        let msgs: Vec<Value> = open["messages"]
            .as_array()
            .map(|a| {
                a.iter()
                    .rev()
                    .take(40)
                    .rev()
                    .map(|m| {
                        json!({
                            "who": s(&m["who"], 80),
                            "me": m["me"].as_bool().unwrap_or(false),
                            "text": s(&m["text"], 2000),
                            "time": s(&m["time"], 20),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({ "id": s(&open["id"], 120), "name": s(&open["name"], 80), "messages": msgs,
                "in_huddle": open["in_huddle"].as_bool().unwrap_or(false) })
    } else {
        Value::Null
    };
    json!({ "convs": convs, "open": open })
}

fn respond(out: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    out.flush()
}

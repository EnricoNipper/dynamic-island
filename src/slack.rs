//! Slack na ilha: conversas recentes, não lidas, histórico e resposta.
//!
//! Precisa de um app do Slack instalado no workspace (manifest em
//! `docs/slack-app-manifest.json`) e de dois tokens, de preferência no `.env` (env.rs):
//!
//! ```bash
//! ISLAND_SLACK_USER_TOKEN=xoxp-...
//! ISLAND_SLACK_APP_TOKEN=xapp-...
//! ```
//!
//! (também funcionam em `config.json`: `{ "slack": { "user_token": ..., "app_token": ... } }`).
//!
//! - O token de usuário (`xoxp`) lê o histórico, marca como lido e envia mensagens como você.
//! - O token do app (`xapp`) abre o Socket Mode, por onde chegam as mensagens novas em
//!   tempo real (DMs, grupos, canais escolhidos e menções a você em outros canais).
//!
//! `"channels": ["general", "random"]` escolhe os canais que aparecem sempre (com todas as
//! mensagens). Sem essa lista, aparecem todos os canais de que você participa.

use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

const API: &str = "https://slack.com/api/";
const MAX_CONVS: usize = 30;
const MAX_MESSAGES: usize = 40;

#[derive(Deserialize, Default)]
struct Tokens {
    #[serde(default)]
    user_token: String,
    #[serde(default)]
    app_token: String,
    #[serde(default)]
    channels: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Config {
    slack: Option<Tokens>,
}

/// Tokens de `ISLAND_SLACK_USER_TOKEN` e `ISLAND_SLACK_APP_TOKEN` (ou do config.json);
/// a lista de canais vem sempre do config.json.
fn tokens() -> Option<Tokens> {
    let file = std::fs::read_to_string(crate::calendar::config_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Config>(&text).ok())
        .and_then(|cfg| cfg.slack)
        .unwrap_or_default();
    let t = Tokens {
        user_token: crate::env::var("ISLAND_SLACK_USER_TOKEN").unwrap_or(file.user_token),
        app_token: crate::env::var("ISLAND_SLACK_APP_TOKEN").unwrap_or(file.app_token),
        channels: file.channels,
    };
    (t.user_token.starts_with("xox") && t.app_token.starts_with("xapp-")).then_some(t)
}

#[derive(Clone)]
struct Msg {
    ts: String,
    who: String,
    me: bool,
    text: String,
}

#[derive(Default)]
struct Conv {
    name: String,
    kind: String,
    unread: u32,
    last: Option<Msg>,
    messages: Vec<Msg>,
    loaded: bool,
}

#[derive(Default)]
struct State {
    configured: bool,
    connected: bool,
    error: Option<String>,
    me: String,
    team: String,
    convs: HashMap<String, Conv>,
    open: Option<String>,
}

enum Cmd {
    Open(String),
    Close,
    Send(String, String),
    App(String),
}

#[derive(Clone)]
pub struct Slack {
    state: Arc<Mutex<State>>,
    tx: Sender<Cmd>,
}

impl Slack {
    /// Liga o Slack se os tokens estiverem configurados. Sem tokens, a aba mostra como
    /// configurar.
    pub fn start() -> Slack {
        let (tx, rx) = channel();
        let slack = Slack { state: Arc::default(), tx };
        if let Some(t) = tokens() {
            slack.state.lock().unwrap().configured = true;
            let api = Api::new(t.user_token);
            let s = slack.clone();
            let app_token = t.app_token;
            let channels = t.channels;
            std::thread::spawn(move || s.run(api, app_token, channels, rx));
        }
        slack
    }

    /// Comando vindo da interface: `open` (id), `close`, `send` (id, text) e `app` (id).
    pub fn command(&self, cmd: &str, id: Option<String>, text: Option<String>) {
        let valid_id = id.filter(|i| i.len() < 20 && i.chars().all(|c| c.is_ascii_alphanumeric()));
        let c = match (cmd, valid_id, text) {
            ("open", Some(id), _) => Cmd::Open(id),
            ("close", _, _) => Cmd::Close,
            ("send", Some(id), Some(t)) if !t.trim().is_empty() => Cmd::Send(id, t.chars().take(4000).collect()),
            ("app", Some(id), _) => Cmd::App(id),
            _ => return,
        };
        let _ = self.tx.send(c);
    }

    /// Estado em JSON para a interface.
    pub fn snapshot_json(&self) -> String {
        let s = self.state.lock().unwrap();
        let msg = |m: &Msg| json!({ "ts": m.ts, "who": m.who, "me": m.me, "text": m.text });
        let mut convs: Vec<(&String, &Conv)> = s.convs.iter().filter(|(_, c)| c.last.is_some()).collect();
        convs.sort_by(|a, b| ts_f(&b.1.last.as_ref().unwrap().ts).total_cmp(&ts_f(&a.1.last.as_ref().unwrap().ts)));
        let convs: Vec<Value> = convs
            .into_iter()
            .take(MAX_CONVS)
            .map(|(id, c)| {
                let last = c.last.as_ref().unwrap();
                json!({ "id": id, "name": c.name, "kind": c.kind, "unread": c.unread,
                        "last": last.text, "who": last.who, "me": last.me, "ts": last.ts })
            })
            .collect();
        let open = s.open.as_ref().and_then(|id| s.convs.get(id).map(|c| (id, c))).map(|(id, c)| {
            json!({ "id": id, "name": c.name, "loaded": c.loaded,
                    "messages": c.messages.iter().map(msg).collect::<Vec<_>>() })
        });
        json!({ "configured": s.configured, "connected": s.connected, "error": s.error,
                "convs": convs, "open": open })
        .to_string()
    }

    fn set_error(&self, e: Option<String>) {
        if let Some(e) = &e {
            eprintln!("dynamic-island: Slack: {e}");
        }
        self.state.lock().unwrap().error = e;
    }

    fn run(self, api: Api, app_token: String, channels: Option<Vec<String>>, rx: Receiver<Cmd>) {
        // Quem sou eu e qual o workspace.
        match api.get("auth.test", &[]) {
            Ok(v) => {
                let mut s = self.state.lock().unwrap();
                s.me = v["user_id"].as_str().unwrap_or_default().to_string();
                s.team = v["team_id"].as_str().unwrap_or_default().to_string();
            }
            Err(e) => return self.set_error(Some(format!("token de usuário recusado ({e})"))),
        }
        let names = Names::new(api.clone());

        // Mensagens novas pelo Socket Mode, numa thread própria.
        let socket = self.clone();
        let socket_api = api.clone();
        let socket_names = names.clone();
        std::thread::spawn(move || socket.socket_loop(&socket_api, &app_token, &socket_names));

        self.load_channels(&api, &names, channels.as_deref());
        self.load_recent(&api, &names);

        // Comandos da interface e conferência periódica das não lidas.
        let mut reconciled = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(cmd) => self.handle(cmd, &api, &names),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return,
            }
            if reconciled.elapsed() > Duration::from_secs(60) {
                self.reconcile_unread(&api);
                reconciled = Instant::now();
            }
        }
    }

    /// Canais de que você participa (todos, ou só os da lista `channels`), com a última
    /// mensagem de cada um.
    fn load_channels(&self, api: &Api, names: &Names, wanted: Option<&[String]>) {
        let res = api.get(
            "users.conversations",
            &[("types", "public_channel,private_channel"), ("exclude_archived", "true"), ("limit", "200")],
        );
        let Ok(v) = res else { return };
        let me = self.state.lock().unwrap().me.clone();
        let wanted: Option<Vec<String>> =
            wanted.map(|w| w.iter().map(|n| n.trim_start_matches('#').to_lowercase()).collect());
        for c in v["channels"].as_array().into_iter().flatten() {
            let (Some(id), Some(name)) = (c["id"].as_str(), c["name"].as_str()) else { continue };
            if wanted.as_ref().is_some_and(|w| !w.contains(&name.to_lowercase())) {
                continue;
            }
            let last = api
                .get("conversations.history", &[("channel", id), ("limit", "5")])
                .ok()
                .and_then(|h| {
                    h["messages"]
                        .as_array()?
                        .iter()
                        .find(|m| visible_subtype(m["subtype"].as_str()))
                        .map(|m| self.to_msg(m, &me, names))
                });
            let mut s = self.state.lock().unwrap();
            let conv = s.convs.entry(id.to_string()).or_default();
            conv.name = format!("#{name}");
            conv.kind = "channel".into();
            if last.is_some() {
                conv.last = last;
            }
        }
    }

    /// Conversas recentes ao abrir: mensagens diretas para você (busca `to:me`).
    fn load_recent(&self, api: &Api, names: &Names) {
        let res = api.get("search.messages", &[("query", "to:me"), ("sort", "timestamp"), ("count", "40")]);
        let Ok(v) = res else { return };
        let me = self.state.lock().unwrap().me.clone();
        for m in v["messages"]["matches"].as_array().into_iter().flatten().rev() {
            let Some(id) = m["channel"]["id"].as_str() else { continue };
            let user = m["user"].as_str().unwrap_or_default();
            let msg = Msg {
                ts: m["ts"].as_str().unwrap_or_default().to_string(),
                who: names.user(user, m["username"].as_str()),
                me: user == me,
                text: names.format(m["text"].as_str().unwrap_or_default()),
            };
            self.ensure_conv(id, api, names);
            let mut s = self.state.lock().unwrap();
            if let Some(c) = s.convs.get_mut(id) {
                if c.last.as_ref().is_none_or(|l| ts_f(&l.ts) < ts_f(&msg.ts)) {
                    c.last = Some(msg);
                }
            }
        }
        self.reconcile_unread(api);
    }

    /// Garante nome e tipo da conversa (DM, grupo, canal).
    fn ensure_conv(&self, id: &str, api: &Api, names: &Names) {
        if self.state.lock().unwrap().convs.contains_key(id) {
            return;
        }
        let (name, kind) = match api.get("conversations.info", &[("channel", id)]) {
            Ok(v) => {
                let c = &v["channel"];
                if c["is_im"].as_bool() == Some(true) {
                    (names.user(c["user"].as_str().unwrap_or_default(), None), "dm".to_string())
                } else if c["is_mpim"].as_bool() == Some(true) {
                    (pretty_mpim(c["name"].as_str().unwrap_or_default()), "group".to_string())
                } else {
                    (format!("#{}", c["name"].as_str().unwrap_or(id)), "channel".to_string())
                }
            }
            Err(_) => (id.to_string(), "channel".to_string()),
        };
        self.state.lock().unwrap().convs.entry(id.to_string()).or_insert(Conv { name, kind, ..Default::default() });
    }

    /// Acerta as não lidas com o Slack (você pode ter lido no app).
    fn reconcile_unread(&self, api: &Api) {
        let ids: Vec<(String, String, bool)> = {
            let s = self.state.lock().unwrap();
            s.convs
                .iter()
                .filter_map(|(id, c)| c.last.as_ref().map(|l| (id.clone(), l.ts.clone(), c.kind == "channel")))
                .take(MAX_CONVS)
                .collect()
        };
        for (id, last_ts, is_channel) in ids {
            let Ok(v) = api.get("conversations.info", &[("channel", &id)]) else { continue };
            let c = &v["channel"];
            let unread = match (c["unread_count_display"].as_u64(), c["last_read"].as_str()) {
                (Some(n), _) if !is_channel => n as u32,
                (_, Some(lr)) if ts_f(lr) >= ts_f(&last_ts) => 0,
                // canais não trazem a contagem: conta as mensagens depois da última lida
                (_, Some(lr)) => self.count_after(api, &id, lr),
                _ => continue,
            };
            let mut s = self.state.lock().unwrap();
            let viewing = s.open.as_deref() == Some(id.as_str());
            if let Some(conv) = s.convs.get_mut(&id) {
                conv.unread = if viewing { 0 } else { unread };
            }
        }
    }

    fn count_after(&self, api: &Api, id: &str, last_read: &str) -> u32 {
        let me = self.state.lock().unwrap().me.clone();
        api.get("conversations.history", &[("channel", id), ("oldest", last_read), ("limit", "100")])
            .ok()
            .and_then(|h| {
                let n = h["messages"]
                    .as_array()?
                    .iter()
                    .filter(|m| visible_subtype(m["subtype"].as_str()) && m["user"].as_str() != Some(me.as_str()))
                    .count();
                Some(n as u32)
            })
            .unwrap_or(1)
    }

    fn handle(&self, cmd: Cmd, api: &Api, names: &Names) {
        match cmd {
            Cmd::Close => self.state.lock().unwrap().open = None,
            Cmd::Open(id) => {
                self.ensure_conv(&id, api, names);
                self.state.lock().unwrap().open = Some(id.clone());
                match api.get("conversations.history", &[("channel", &id), ("limit", "30")]) {
                    Ok(v) => {
                        let me = self.state.lock().unwrap().me.clone();
                        let mut msgs: Vec<Msg> = v["messages"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|m| visible_subtype(m["subtype"].as_str()))
                            .map(|m| self.to_msg(m, &me, names))
                            .collect();
                        msgs.reverse();
                        let latest = msgs.last().map(|m| m.ts.clone());
                        {
                            let mut s = self.state.lock().unwrap();
                            if let Some(c) = s.convs.get_mut(&id) {
                                c.unread = 0;
                                c.loaded = true;
                                if let Some(l) = msgs.last() {
                                    c.last = Some(l.clone());
                                }
                                c.messages = msgs;
                            }
                        }
                        if let Some(ts) = latest {
                            let _ = api.post("conversations.mark", json!({ "channel": id, "ts": ts }));
                        }
                        self.set_error(None);
                    }
                    Err(e) => self.set_error(Some(format!("não consegui abrir a conversa ({e})"))),
                }
            }
            Cmd::Send(id, text) => match api.post("chat.postMessage", json!({ "channel": id, "text": text })) {
                Ok(v) => {
                    let me = self.state.lock().unwrap().me.clone();
                    let mut m = v["message"].clone();
                    if m["user"].is_null() {
                        m["user"] = me.clone().into();
                    }
                    let msg = self.to_msg(&m, &me, names);
                    self.add_message(&id, msg);
                    self.set_error(None);
                }
                Err(e) => self.set_error(Some(format!("mensagem não enviada ({e})"))),
            },
            Cmd::App(id) => {
                let team = self.state.lock().unwrap().team.clone();
                let url = format!("slack://channel?team={team}&id={id}");
                let _ = std::process::Command::new("xdg-open").arg(url).spawn();
            }
        }
    }

    fn to_msg(&self, m: &Value, me: &str, names: &Names) -> Msg {
        let user = m["user"].as_str().unwrap_or_default();
        let fallback = m["bot_profile"]["name"].as_str().or(m["username"].as_str());
        Msg {
            ts: m["ts"].as_str().unwrap_or_default().to_string(),
            who: names.user(user, fallback),
            me: !me.is_empty() && user == me,
            text: message_text(m, names),
        }
    }

    /// Mensagem nova numa conversa (sem duplicar pelo `ts`).
    fn add_message(&self, id: &str, msg: Msg) {
        let mut s = self.state.lock().unwrap();
        let viewing = s.open.as_deref() == Some(id);
        let Some(c) = s.convs.get_mut(id) else { return };
        if c.messages.iter().any(|m| m.ts == msg.ts) || c.last.as_ref().is_some_and(|l| l.ts == msg.ts) {
            return;
        }
        if msg.me {
            c.unread = 0; // você respondeu: o resto já foi lido
        } else if !viewing {
            c.unread += 1;
        }
        if c.loaded {
            c.messages.push(msg.clone());
            let extra = c.messages.len().saturating_sub(MAX_MESSAGES);
            c.messages.drain(..extra);
        }
        c.last = Some(msg);
    }

    fn socket_loop(&self, api: &Api, app_token: &str, names: &Names) {
        let mut backoff = 2;
        loop {
            match self.socket_session(api, app_token, names) {
                Ok(()) => backoff = 2,
                Err(e) => {
                    self.set_error(Some(format!("tempo real desconectado ({e})")));
                    backoff = (backoff * 2).min(60);
                }
            }
            self.state.lock().unwrap().connected = false;
            std::thread::sleep(Duration::from_secs(backoff));
        }
    }

    fn socket_session(&self, api: &Api, app_token: &str, names: &Names) -> Result<(), String> {
        let v = api.post_with_token("apps.connections.open", app_token, json!({}))?;
        let url = v["url"].as_str().ok_or("sem URL do Socket Mode")?;
        let (mut ws, _) = tungstenite::connect(url).map_err(|e| e.to_string())?;
        set_read_timeout(&ws, Duration::from_secs(150));
        loop {
            let msg = ws.read().map_err(|e| e.to_string())?;
            let tungstenite::Message::Text(text) = msg else { continue };
            let Ok(env) = serde_json::from_str::<Value>(text.as_str()) else { continue };
            match env["type"].as_str() {
                Some("hello") => {
                    self.state.lock().unwrap().connected = true;
                    self.set_error(None);
                }
                Some("disconnect") => return Ok(()),
                Some("events_api") => {
                    if let Some(id) = env["envelope_id"].as_str() {
                        let ack = json!({ "envelope_id": id }).to_string();
                        ws.send(tungstenite::Message::Text(ack.into())).map_err(|e| e.to_string())?;
                    }
                    self.on_event(&env["payload"]["event"], api, names);
                }
                _ => {}
            }
        }
    }

    fn on_event(&self, ev: &Value, api: &Api, names: &Names) {
        if ev["type"].as_str() != Some("message") || !visible_subtype(ev["subtype"].as_str()) {
            return;
        }
        let Some(id) = ev["channel"].as_str() else { return };
        let me = self.state.lock().unwrap().me.clone();
        let text = ev["text"].as_str().unwrap_or_default();
        let is_dm = matches!(ev["channel_type"].as_str(), Some("im" | "mpim"));
        let mentions_me = !me.is_empty() && text.contains(&format!("<@{me}>"));
        let known = self.state.lock().unwrap().convs.contains_key(id);
        // DMs e grupos sempre; canais só quando citam você (ou já estão na lista)
        if !is_dm && !mentions_me && !known {
            return;
        }
        self.ensure_conv(id, api, names);
        let msg = self.to_msg(ev, &me, names);
        self.add_message(id, msg);
    }
}

/// Texto da mensagem; mensagens só com anexo mostram o nome do arquivo.
fn message_text(m: &Value, names: &Names) -> String {
    let text = names.format(m["text"].as_str().unwrap_or_default());
    if !text.trim().is_empty() {
        return text;
    }
    let files: Vec<&str> = m["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["name"].as_str().or(f["title"].as_str()))
        .collect();
    if files.is_empty() { "[anexo]".to_string() } else { format!("📎 {}", files.join(", ")) }
}

/// Mensagens normais, com arquivo, de bot e respostas enviadas também ao canal.
fn visible_subtype(sub: Option<&str>) -> bool {
    matches!(sub, None | Some("file_share" | "thread_broadcast" | "bot_message" | "me_message"))
}

fn ts_f(ts: &str) -> f64 {
    ts.parse().unwrap_or(0.0)
}

/// "mpdm-ana--bruno--enrico-1" -> "ana, bruno, enrico"
fn pretty_mpim(name: &str) -> String {
    let n = name.strip_prefix("mpdm-").unwrap_or(name);
    let n = n.rsplit_once('-').map(|(a, _)| a).unwrap_or(n);
    n.split("--").collect::<Vec<_>>().join(", ")
}

fn set_read_timeout(ws: &tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>, t: Duration) {
    use tungstenite::stream::MaybeTlsStream;
    let tcp = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => s.get_ref(),
        _ => return,
    };
    let _ = tcp.set_read_timeout(Some(t));
}

/// Cliente da Web API do Slack com o token de usuário.
#[derive(Clone)]
struct Api {
    agent: ureq::Agent,
    token: String,
}

impl Api {
    fn new(token: String) -> Api {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        Api { agent, token }
    }

    fn check(mut res: ureq::http::Response<ureq::Body>) -> Result<Value, String> {
        if res.status() == 429 {
            return Err("limite de requisições do Slack".into());
        }
        let v: Value = serde_json::from_str(&res.body_mut().read_to_string().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        if v["ok"].as_bool() == Some(true) {
            Ok(v)
        } else {
            Err(v["error"].as_str().unwrap_or("erro desconhecido").to_string())
        }
    }

    fn get(&self, method: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        let mut req = self.agent.get(format!("{API}{method}")).header("Authorization", format!("Bearer {}", self.token));
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        Self::check(req.call().map_err(|e| e.to_string())?)
    }

    fn post(&self, method: &str, body: Value) -> Result<Value, String> {
        self.post_with_token(method, &self.token.clone(), body)
    }

    fn post_with_token(&self, method: &str, token: &str, body: Value) -> Result<Value, String> {
        let res = self
            .agent
            .post(format!("{API}{method}"))
            .header("Authorization", format!("Bearer {token}"))
            .content_type("application/json; charset=utf-8")
            .send(body.to_string())
            .map_err(|e| e.to_string())?;
        Self::check(res)
    }
}

/// Nomes de pessoas (cache) e conversão do texto do Slack para texto simples.
#[derive(Clone)]
struct Names {
    api: Api,
    cache: Arc<Mutex<HashMap<String, String>>>,
}

impl Names {
    fn new(api: Api) -> Names {
        Names { api, cache: Arc::default() }
    }

    fn user(&self, id: &str, fallback: Option<&str>) -> String {
        if id.is_empty() {
            return fallback.unwrap_or("Slack").to_string();
        }
        if let Some(n) = self.cache.lock().unwrap().get(id) {
            return n.clone();
        }
        let name = self
            .api
            .get("users.info", &[("user", id)])
            .ok()
            .and_then(|v| {
                let p = &v["user"]["profile"];
                [p["display_name"].as_str(), p["real_name"].as_str(), v["user"]["name"].as_str()]
                    .into_iter()
                    .flatten()
                    .find(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| fallback.unwrap_or(id).to_string());
        self.cache.lock().unwrap().insert(id.to_string(), name.clone());
        name
    }

    /// `<@U1>` vira `@nome`, `<#C1|geral>` vira `#geral`, `<url|texto>` vira `texto`.
    fn format(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start..].find('>') else {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            };
            let inner = &rest[start + 1..start + end];
            let (target, label) = inner.split_once('|').map(|(a, b)| (a, Some(b))).unwrap_or((inner, None));
            let piece = if let Some(u) = target.strip_prefix('@') {
                format!("@{}", label.map(str::to_string).unwrap_or_else(|| self.user(u, None)))
            } else if let Some(c) = target.strip_prefix('#') {
                format!("#{}", label.unwrap_or(c))
            } else if let Some(special) = target.strip_prefix('!') {
                format!("@{}", label.unwrap_or(special.split('^').next().unwrap_or(special)))
            } else {
                label.unwrap_or(target).to_string()
            };
            out.push_str(&piece);
            rest = &rest[start + end + 1..];
        }
        out.push_str(rest);
        out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
    }
}

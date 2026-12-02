//! Biblioteca do Spotify (playlists, músicas curtidas e álbuns) pela Web API.
//!
//! Login com OAuth PKCE (sem Client Secret). O Client ID vem de `ISLAND_SPOTIFY_CLIENT_ID`
//! (`.env`, veja env.rs) ou do config.json (`{ "spotify": { "client_id": "..." } }`), e os
//! tokens ficam em `~/.config/dynamic-island/spotify-token.json` (só o seu usuário lê).
//! O app no painel do Spotify precisa da Redirect URI `http://127.0.0.1:47824/callback`.
//! Desde fevereiro de 2026, apps em modo de desenvolvimento exigem que o dono tenha
//! Spotify Premium.
//!
//! Tocar: playlists e álbuns vão para o app do Spotify pelo MPRIS (`OpenUri`); músicas
//! curtidas tentam a Web API (para tocar dentro das curtidas) e caem no MPRIS se falhar.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const REDIRECT: &str = "http://127.0.0.1:47824/callback";
const LISTEN: &str = "127.0.0.1:47824";
const SCOPES: &str = "playlist-read-private playlist-read-collaborative user-library-read \
                      user-read-playback-state user-modify-playback-state";
const REFRESH_LIBRARY: Duration = Duration::from_secs(10 * 60);

#[derive(Deserialize)]
struct Config {
    spotify: Option<SpotifyConfig>,
}
#[derive(Deserialize)]
struct SpotifyConfig {
    client_id: String,
}

/// `ISLAND_SPOTIFY_CLIENT_ID` ou `spotify.client_id` do config.json.
fn client_id() -> Option<String> {
    let valid = |id: &String| id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(id) = crate::env::var("ISLAND_SPOTIFY_CLIENT_ID") {
        return Some(id).filter(valid);
    }
    let text = std::fs::read_to_string(crate::calendar::config_path()).ok()?;
    let cfg: Config = serde_json::from_str(&text).ok()?;
    cfg.spotify.map(|s| s.client_id).filter(valid)
}

fn token_path() -> PathBuf {
    crate::calendar::config_path().with_file_name("spotify-token.json")
}

#[derive(Serialize, Deserialize, Clone)]
struct Token {
    access_token: String,
    refresh_token: String,
    /// segundos desde a época
    expires_at: u64,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn save_token(t: &Token) {
    use std::os::unix::fs::OpenOptionsExt;
    let path = token_path();
    let tmp = path.with_extension("json.tmp");
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(serde_json::to_string(t).unwrap_or_default().as_bytes()))
        .and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = ok {
        eprintln!("dynamic-island: não consegui salvar o token do Spotify: {e}");
    }
}

fn load_token() -> Option<Token> {
    serde_json::from_str(&std::fs::read_to_string(token_path()).ok()?).ok()
}

fn random_string(n: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut buf = vec![0u8; n];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).is_err() {
        panic!("sem /dev/urandom para gerar o PKCE");
    }
    buf.iter().map(|b| CHARS[*b as usize % CHARS.len()] as char).collect()
}

fn base64url(bytes: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| {
            // decodifica %XX (o code e o state do Spotify são seguros para URL)
            let mut out = Vec::new();
            let bytes = v.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' && i + 2 < bytes.len() {
                    if let Ok(b) = u8::from_str_radix(&v[i + 1..i + 3], 16) {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                }
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
            String::from_utf8_lossy(&out).to_string()
        })
    })
}

#[derive(Default)]
struct State {
    configured: bool,
    connected: bool,
    connecting: bool,
    error: Option<String>,
    library: Value,
    fetched_at: Option<Instant>,
    /// aparelhos do Spotify Connect (PC, celular, caixa de som)
    devices: Value,
}

#[derive(Clone)]
pub struct Spotify {
    state: Arc<Mutex<State>>,
    agent: ureq::Agent,
}

impl Spotify {
    pub fn start() -> Spotify {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        let sp = Spotify { state: Arc::default(), agent };
        {
            let mut s = sp.state.lock().unwrap();
            s.configured = client_id().is_some();
            s.connected = load_token().is_some();
        }
        if sp.state.lock().unwrap().connected {
            let me = sp.clone();
            std::thread::spawn(move || me.refresh_library());
        }
        sp
    }

    /// Comandos da interface: `connect`, `refresh`, `play` (uri, context opcional),
    /// `devices` (lista os aparelhos) e `transfer` (uri = id do aparelho).
    pub fn command(&self, cmd: &str, uri: Option<String>, context: Option<String>) {
        let me = self.clone();
        match cmd {
            "connect" => {
                std::thread::spawn(move || me.login());
            }
            "refresh" => {
                std::thread::spawn(move || me.refresh_library());
            }
            "play" => {
                let valid = |u: &String| {
                    u.starts_with("spotify:") && u.len() < 120 && u.chars().all(|c| c.is_ascii_alphanumeric() || c == ':')
                };
                let (Some(uri), context) = (uri.filter(valid), context.filter(valid)) else { return };
                std::thread::spawn(move || me.play(&uri, context.as_deref()));
            }
            "devices" => {
                std::thread::spawn(move || me.refresh_devices());
            }
            "transfer" => {
                let valid = |u: &String| !u.is_empty() && u.len() < 100 && u.chars().all(|c| c.is_ascii_alphanumeric());
                let Some(id) = uri.filter(valid) else { return };
                std::thread::spawn(move || {
                    match me.api("PUT", "/me/player", Some(json!({ "device_ids": [id], "play": true }))) {
                        Ok(_) => me.set_error(None),
                        Err(e) => me.set_error(Some(format!("não consegui trocar o aparelho: {e}"))),
                    }
                    std::thread::sleep(Duration::from_millis(800));
                    me.refresh_devices();
                });
            }
            _ => {}
        }
    }

    pub fn snapshot_json(&self) -> String {
        let mut s = self.state.lock().unwrap();
        // atualiza a biblioteca de tempos em tempos
        if s.connected && !s.connecting && s.fetched_at.is_some_and(|t| t.elapsed() > REFRESH_LIBRARY) {
            s.fetched_at = Some(Instant::now());
            let me = self.clone();
            std::thread::spawn(move || me.refresh_library());
        }
        json!({ "configured": s.configured, "connected": s.connected, "connecting": s.connecting,
                "error": s.error, "library": s.library, "devices": s.devices })
        .to_string()
    }

    fn set_error(&self, e: Option<String>) {
        if let Some(e) = &e {
            eprintln!("dynamic-island: Spotify: {e}");
        }
        self.state.lock().unwrap().error = e;
    }

    /// Login PKCE: abre o navegador e espera o retorno em 127.0.0.1:47824/callback.
    fn login(&self) {
        let Some(client) = client_id() else { return self.set_error(Some("Client ID não configurado".into())) };
        let listener = match TcpListener::bind(LISTEN) {
            Ok(l) => l,
            Err(e) => return self.set_error(Some(format!("porta 47824 ocupada ({e})"))),
        };
        self.state.lock().unwrap().connecting = true;
        let verifier = random_string(64);
        let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
        let state = random_string(16);
        let url = format!(
            "https://accounts.spotify.com/authorize?client_id={client}&response_type=code&redirect_uri={}\
             &code_challenge_method=S256&code_challenge={challenge}&state={state}&scope={}",
            url_encode(REDIRECT),
            url_encode(SCOPES)
        );
        let _ = std::process::Command::new("xdg-open").arg(&url).spawn();

        // Espera até 5 minutos pelo retorno. Cada conexão é lida numa thread: o Chrome
        // abre conexões antecipadas e só manda o GET depois, e uma delas não pode travar
        // as outras. Conexões sem pedido são fechadas sem resposta.
        let (tx, rx) = std::sync::mpsc::channel::<(String, std::net::TcpStream)>();
        let accept_listener = listener.try_clone().ok();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let accept_done = done.clone();
        std::thread::spawn(move || {
            let Some(l) = accept_listener else { return };
            for stream in l.incoming().flatten() {
                if accept_done.load(std::sync::atomic::Ordering::SeqCst) {
                    break; // login terminou: solta a porta
                }
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
                    let mut line = String::new();
                    let Ok(clone) = stream.try_clone() else { return };
                    let _ = BufReader::new(clone).read_line(&mut line);
                    if !line.trim().is_empty() {
                        let _ = tx.send((line, stream));
                    }
                });
            }
        });
        let deadline = Instant::now() + Duration::from_secs(300);
        let result = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok((line, stream)) = rx.recv_timeout(left) else {
                break Err("tempo esgotado esperando o login".to_string());
            };
            let path = line.split_whitespace().nth(1).unwrap_or("");
            let Some(query) = path.strip_prefix("/callback?") else {
                let _ = write!(&stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            };
            let ok = query_param(query, "state").as_deref() == Some(state.as_str());
            let code = query_param(query, "code");
            let msg = if ok && code.is_some() { "Spotify conectado. Pode fechar esta aba." } else { "Login cancelado ou inválido." };
            let body = format!("<!doctype html><meta charset=utf-8><title>Dynamic Island</title><p style=\"font:16px sans-serif\">{msg}</p>");
            let _ = write!(
                &stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            break match (ok, code) {
                (true, Some(code)) => Ok(code),
                _ => Err(query_param(query, "error").unwrap_or_else(|| "login inválido".into())),
            };
        };
        // fecha a porta: acorda a thread do accept para ela sair e soltar a cópia do listener
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(listener);
        let _ = std::net::TcpStream::connect(LISTEN);

        let outcome = result.and_then(|code| {
            self.token_request(&format!(
                "grant_type=authorization_code&code={}&redirect_uri={}&client_id={client}&code_verifier={verifier}",
                url_encode(&code),
                url_encode(REDIRECT)
            ))
        });
        {
            let mut s = self.state.lock().unwrap();
            s.connecting = false;
            s.connected = outcome.is_ok();
        }
        match outcome {
            Ok(_) => {
                self.set_error(None);
                self.refresh_library();
            }
            Err(e) => self.set_error(Some(format!("login falhou: {e}"))),
        }
    }

    fn token_request(&self, form: &str) -> Result<Token, String> {
        let mut res = self
            .agent
            .post("https://accounts.spotify.com/api/token")
            .content_type("application/x-www-form-urlencoded")
            .send(form.to_string())
            .map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&res.body_mut().read_to_string().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let Some(access) = v["access_token"].as_str() else {
            return Err(v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("sem token").to_string());
        };
        let previous = load_token().map(|t| t.refresh_token).unwrap_or_default();
        let t = Token {
            access_token: access.to_string(),
            refresh_token: v["refresh_token"].as_str().map(str::to_string).unwrap_or(previous),
            expires_at: now_secs() + v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60),
        };
        save_token(&t);
        Ok(t)
    }

    fn access_token(&self) -> Result<String, String> {
        let t = load_token().ok_or("não conectado")?;
        if t.expires_at > now_secs() {
            return Ok(t.access_token);
        }
        let client = client_id().ok_or("Client ID não configurado")?;
        let form = format!("grant_type=refresh_token&refresh_token={}&client_id={client}", url_encode(&t.refresh_token));
        match self.token_request(&form) {
            Ok(t) => Ok(t.access_token),
            Err(e) => {
                // refresh token revogado: pede login de novo
                self.state.lock().unwrap().connected = false;
                Err(format!("sessão expirada ({e})"))
            }
        }
    }

    fn api(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let token = self.access_token()?;
        let url = format!("https://api.spotify.com/v1{path}");
        let auth = format!("Bearer {token}");
        let mut res = match method {
            "PUT" => self
                .agent
                .put(&url)
                .header("Authorization", &auth)
                .content_type("application/json")
                .send(body.unwrap_or(json!({})).to_string()),
            _ => self.agent.get(&url).header("Authorization", &auth).call(),
        }
        .map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let text = res.body_mut().read_to_string().unwrap_or_default();
        if status == 204 || (status < 300 && text.is_empty()) {
            return Ok(Value::Null);
        }
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status >= 300 {
            let msg = v["error"]["message"].as_str().unwrap_or("erro").to_string();
            return Err(format!("{status}: {msg}"));
        }
        Ok(v)
    }

    fn refresh_library(&self) {
        self.state.lock().unwrap().fetched_at = Some(Instant::now());
        let image = |imgs: &Value| -> Value {
            // menor imagem com pelo menos 64 px (ou a primeira)
            let list = imgs.as_array().cloned().unwrap_or_default();
            list.iter()
                .rev()
                .find(|i| i["width"].as_u64().unwrap_or(300) >= 64)
                .or(list.first())
                .and_then(|i| i["url"].as_str())
                .map(Value::from)
                .unwrap_or(Value::Null)
        };
        let playlists = match self.api("GET", "/me/playlists?limit=50", None) {
            Ok(v) => v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["uri"].is_string())
                .map(|p| {
                    let total = p["items"]["total"].as_u64().or(p["tracks"]["total"].as_u64());
                    json!({ "uri": p["uri"], "name": p["name"], "sub": p["owner"]["display_name"],
                            "count": total, "image": image(&p["images"]) })
                })
                .collect::<Vec<_>>(),
            Err(e) => {
                let premium = if e.starts_with("403") { " (o dono do app precisa ter Spotify Premium)" } else { "" };
                return self.set_error(Some(format!("biblioteca indisponível: {e}{premium}")));
            }
        };
        let tracks: Vec<Value> = self
            .api("GET", "/me/tracks?limit=50", None)
            .map(|v| {
                v["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|it| {
                        let t = if it["track"].is_object() { &it["track"] } else { &it["item"] };
                        t["uri"].as_str()?;
                        let artists: Vec<&str> =
                            t["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
                        Some(json!({ "uri": t["uri"], "name": t["name"], "sub": artists.join(", "),
                                     "image": image(&t["album"]["images"]) }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let albums: Vec<Value> = self
            .api("GET", "/me/albums?limit=50", None)
            .map(|v| {
                v["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|it| {
                        let a = &it["album"];
                        a["uri"].as_str()?;
                        let artists: Vec<&str> =
                            a["artists"].as_array().into_iter().flatten().filter_map(|x| x["name"].as_str()).collect();
                        Some(json!({ "uri": a["uri"], "name": a["name"], "sub": artists.join(", "),
                                     "image": image(&a["images"]) }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let me = self.api("GET", "/me", None).ok();
        let user = me.as_ref().and_then(|m| m["id"].as_str()).unwrap_or_default().to_string();
        let mut s = self.state.lock().unwrap();
        s.library = json!({ "playlists": playlists, "tracks": tracks, "albums": albums, "user": user });
        s.error = None;
    }

    fn refresh_devices(&self) {
        if !self.state.lock().unwrap().connected {
            return;
        }
        match self.api("GET", "/me/player/devices", None) {
            Ok(v) => {
                let list: Vec<Value> = v["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|d| d["id"].is_string() && !d["is_restricted"].as_bool().unwrap_or(false))
                    .map(|d| json!({ "id": d["id"], "name": d["name"], "type": d["type"], "active": d["is_active"] }))
                    .collect();
                self.state.lock().unwrap().devices = Value::Array(list);
            }
            Err(e) => eprintln!("dynamic-island: Spotify: aparelhos: {e}"),
        }
    }

    fn play(&self, uri: &str, context: Option<&str>) {
        // música curtida: toca dentro das curtidas pela Web API (continua na próxima)
        if let Some(ctx) = context {
            let body = json!({ "context_uri": ctx, "offset": { "uri": uri } });
            match self.api("PUT", "/me/player/play", Some(body)) {
                Ok(_) => return,
                Err(e) => eprintln!("dynamic-island: Spotify: play pela API falhou ({e}); usando o app"),
            }
        }
        let out = std::process::Command::new("playerctl").args(["-p", "spotify", "open", uri]).output();
        match out {
            Ok(o) if o.status.success() => self.set_error(None),
            Ok(o) => self.set_error(Some(format!("o app do Spotify não abriu: {}", String::from_utf8_lossy(&o.stderr).trim()))),
            Err(e) => self.set_error(Some(format!("playerctl: {e}"))),
        }
    }
}

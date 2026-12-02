//! Dynamic Island para Linux.
//!
//! Uma janela GTK3 transparente presa no topo da tela pelo protocolo wlr-layer-shell,
//! com uma WebView (WebKitGTK) que desenha a ilha. A janela tem tamanho fixo (o da ilha
//! aberta); só a área da ilha recebe o mouse, o resto deixa o clique passar para as
//! janelas de baixo. A interface informa essa área pela ponte IPC (`hit`).

mod apps;
mod calendar;
mod claude;
mod clip;
mod env;
mod meet;
mod slack;
mod spotify;
mod system;
mod tasks;
mod water;
mod wayland;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use gtk::cairo::{RectangleInt, Region};
use gtk::glib::ToVariant;
use gtk::prelude::*;
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::Deserialize;
use wry::http::{header::CONTENT_TYPE, Request, Response};
use wry::{WebViewBuilder, WebViewBuilderExtUnix};

/// Tamanho da superfície em pixels lógicos: a ilha aberta mais folga para a mola passar
/// do ponto e para a sombra.
const SURFACE_W: i32 = 760;
const SURFACE_H: i32 = 380;

/// Arquivos da interface, embutidos no binário.
fn asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    match path {
        "/" | "/index.html" => Some((include_bytes!("../ui/index.html"), "text/html")),
        "/style.css" => Some((include_bytes!("../ui/style.css"), "text/css")),
        "/island.js" => Some((include_bytes!("../ui/island.js"), "text/javascript")),
        _ => None,
    }
}

fn serve(request: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    match asset(request.uri().path()) {
        Some((body, mime)) => Response::builder()
            .header(CONTENT_TYPE, mime)
            .body(Cow::Borrowed(body))
            .unwrap(),
        None => Response::builder()
            .status(404)
            .body(Cow::Borrowed(&b"not found"[..]))
            .unwrap(),
    }
}

/// Mensagens que a interface manda para o Rust.
#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Ipc {
    /// Área (em px lógicos da janela) que deve receber o mouse.
    Hit { x: f64, y: f64, w: f64, h: f64 },
    /// Linha de log vinda da interface.
    Log { msg: String },
    /// Comando do player: play-pause, next, previous ou seek (com `pos` em segundos).
    Media { cmd: String, pos: Option<f64> },
    /// Comando para a call do Meet: mic, cam, leave ou show.
    Meet { cmd: String },
    /// Abrir o link do Meet de um evento da agenda no navegador.
    Open { url: String },
    /// Comando para o Google Chat (pela extensão): open, send, show ou probe.
    Gchat { cmd: String, id: Option<String>, text: Option<String> },
    /// Comando para o Slack: open, close, send ou app.
    Slack { cmd: String, id: Option<String>, text: Option<String> },
    /// Biblioteca do Spotify: connect, refresh ou play (uri e, para curtidas, context).
    Spotify { cmd: String, uri: Option<String>, context: Option<String> },
    /// Gmail: open (abrir o e-mail no navegador) ou refresh.
    Gmail { cmd: String, url: Option<String> },
    /// Água: add (ml), undo ou goal (ml).
    Water { cmd: String, ml: Option<f64> },
    /// Apps em segundo plano: show (abrir a janela) ou quit (encerrar).
    App { id: String, cmd: String },
    /// Teclado para a ilha: ligado enquanto você digita uma resposta.
    Keyboard { on: bool },
    /// Tarefas, timers, notas, hábitos e pausa (veja `tasks.rs`). `num`: horário em ms
    /// (tarefa) ou minutos (timer).
    Tasks { cmd: String, id: Option<u64>, text: Option<String>, num: Option<f64>, prio: Option<u8> },
    /// Histórico de cópias: copy, del, clear ou snippet (`name`).
    Clip { cmd: String, id: Option<u64>, name: Option<String> },
    /// Saída de áudio padrão.
    Sink { name: String },
}

/// Tudo o que roda em segundo plano e que a interface comanda.
#[derive(Clone)]
struct Services {
    meet: meet::Meet,
    slack: slack::Slack,
    sp: spotify::Spotify,
    apps: apps::Apps,
    water: water::Water,
    tasks: tasks::Tasks,
    clip: clip::Clip,
    system: system::System,
}

/// Som curto do tema freedesktop (timer acabou, lembrete).
fn play_sound(name: &str) {
    let path = format!("/usr/share/sounds/freedesktop/stereo/{name}.oga");
    if std::path::Path::new(&path).exists() {
        let _ = Command::new("paplay").arg(&path).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|mut c| {
            std::thread::spawn(move || {
                let _ = c.wait();
            })
        });
    }
}

/// `"hide_fullscreen": false` no config.json mantém a ilha por cima de tela cheia.
fn hide_on_fullscreen() -> bool {
    std::fs::read_to_string(calendar::config_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["hide_fullscreen"].as_bool())
        .unwrap_or(true)
}

/// Abre um e-mail do Gmail no navegador padrão. Só aceita links do Gmail.
fn open_gmail_link(url: &str) {
    let ok = url.starts_with("https://mail.google.com/")
        && url.len() < 400
        && url.chars().all(|c| c.is_ascii_alphanumeric() || "-/:._?=&%#+~".contains(c));
    if ok {
        let _ = Command::new("xdg-open").arg(url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    } else {
        eprintln!("dynamic-island: link do Gmail recusado");
    }
}

/// Abre um link do Meet no navegador padrão. Só aceita links do Meet.
fn open_meet_link(url: &str) {
    let ok = url.starts_with("https://meet.google.com/")
        && url.len() < 200
        && url.chars().all(|c| c.is_ascii_alphanumeric() || "-/:._?=&".contains(c));
    if !ok {
        eprintln!("dynamic-island: link recusado: {url}");
        return;
    }
    if let Err(e) = Command::new("xdg-open").arg(url).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        eprintln!("dynamic-island: não consegui abrir o link: {e}");
    }
}

/// Player consultado: o Spotify primeiro, depois qualquer outro com MPRIS.
const PLAYERS: &str = "spotify,%any";
const SEP: char = '\u{1f}';

fn playerctl(args: &[&str]) -> Option<String> {
    let out = Command::new("playerctl").args(["-p", PLAYERS]).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Estado atual do player em JSON para a interface.
fn media_state() -> String {
    let format = ["{{status}}", "{{xesam:title}}", "{{xesam:artist}}", "{{xesam:album}}",
        "{{mpris:artUrl}}", "{{mpris:length}}", "{{position}}", "{{volume}}"].join(&SEP.to_string());
    let Some(line) = playerctl(&["metadata", "--format", &format]) else {
        return serde_json::json!({ "none": true }).to_string();
    };
    let f: Vec<&str> = line.split(SEP).collect();
    if f.len() < 8 {
        return serde_json::json!({ "none": true }).to_string();
    }
    let secs = |v: &str| v.trim().parse::<f64>().unwrap_or(0.0) / 1_000_000.0;
    serde_json::json!({
        "playing": f[0] == "Playing",
        "title": f[1], "artist": f[2], "album": f[3], "art": f[4],
        "length": secs(f[5]), "pos": secs(f[6]),
        "volume": f[7].trim().parse::<f64>().ok(),
    })
    .to_string()
}

fn media_command(cmd: &str, pos: Option<f64>) {
    let args: Vec<String> = match (cmd, pos) {
        ("play-pause" | "next" | "previous", _) => vec![cmd.to_string()],
        ("seek", Some(p)) => vec!["position".into(), format!("{:.2}", p.max(0.0))],
        ("volume", Some(v)) => vec!["volume".into(), format!("{:.3}", v.clamp(0.0, 1.0))],
        _ => return,
    };
    std::thread::spawn(move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let _ = playerctl(&args);
    });
}

fn set_hit_region(window: &gtk::Window, x: f64, y: f64, w: f64, h: f64) {
    let rect = RectangleInt::new(
        x.floor().max(0.0) as i32,
        y.floor().max(0.0) as i32,
        w.ceil().max(1.0) as i32,
        h.ceil().max(1.0) as i32,
    );
    window.input_shape_combine_region(Some(&Region::create_rectangle(&rect)));
}

/// `--expand[=aba]` abre a ilha já expandida (útil para screenshots e testes).
fn startup_script() -> String {
    let expand = std::env::args().find_map(|a| {
        if a == "--expand" {
            Some("home".to_string())
        } else {
            a.strip_prefix("--expand=").map(str::to_string)
        }
    });
    match expand {
        Some(tab) => format!(
            "window.__ISLAND_START__ = {};",
            serde_json::json!({ "expand": tab })
        ),
        None => "window.__ISLAND_START__ = {};".to_string(),
    }
}

/// Notificações do sistema (org.freedesktop.Notifications) para os lembretes da agenda.
/// O botão "Entrar" abre o link do Meet da reunião.
struct Notifier {
    conn: Option<gtk::gio::DBusConnection>,
    links: Rc<RefCell<std::collections::HashMap<u32, String>>>,
    /// notificação -> tarefa (botões "Feito" e "+10 min")
    task_ids: Rc<RefCell<std::collections::HashMap<u32, u64>>>,
}

impl Notifier {
    /// `water`: o botão "+250 ml" dos lembretes de água registra um copo. `tasks`: os
    /// botões dos lembretes de tarefa e de pausa.
    fn new(water: water::Water, tasks: tasks::Tasks) -> Notifier {
        let links: Rc<RefCell<std::collections::HashMap<u32, String>>> = Rc::default();
        let task_ids: Rc<RefCell<std::collections::HashMap<u32, u64>>> = Rc::default();
        let conn = gtk::gio::bus_get_sync(gtk::gio::BusType::Session, None::<&gtk::gio::Cancellable>)
            .map_err(|e| eprintln!("dynamic-island: sem D-Bus para notificações: {e}"))
            .ok();
        if let Some(conn) = &conn {
            let links = links.clone();
            let task_ids = task_ids.clone();
            conn.signal_subscribe(
                None,
                Some("org.freedesktop.Notifications"),
                Some("ActionInvoked"),
                Some("/org/freedesktop/Notifications"),
                None,
                gtk::gio::DBusSignalFlags::NONE,
                move |_, _, _, _, _, params| {
                    if let Some((id, action)) = params.get::<(u32, String)>() {
                        if action == "water250" {
                            water.command("add", Some(250.0));
                        } else if action == "break-done" {
                            tasks.command("break-done", None, None, None, None);
                        } else if action == "task-done" || action == "task-snooze" {
                            if let Some(task) = task_ids.borrow_mut().remove(&id) {
                                tasks.command(&action, Some(task), None, None, None);
                            }
                        } else if action == "gmail" {
                            if let Some(url) = links.borrow_mut().remove(&id) {
                                open_gmail_link(&url);
                            }
                        } else if action == "join" {
                            if let Some(url) = links.borrow_mut().remove(&id) {
                                open_meet_link(&url);
                            }
                        }
                    }
                },
            );
        }
        Notifier { conn, links, task_ids }
    }

    /// Manda uma notificação e devolve o id dela.
    fn notify(&self, icon: &str, summary: &str, body: &str, actions: Vec<&str>, urgency: u8) -> Option<u32> {
        let conn = self.conn.as_ref()?;
        let mut hints = std::collections::HashMap::<String, gtk::glib::Variant>::new();
        hints.insert("urgency".into(), gtk::glib::Variant::from(urgency));
        let args = ("Dynamic Island", 0u32, icon, summary, body, actions, hints, -1i32).to_variant();
        conn.call_sync(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&args),
            Some(gtk::glib::VariantTy::new("(u)").unwrap()),
            gtk::gio::DBusCallFlags::NONE,
            3000,
            None::<&gtk::gio::Cancellable>,
        )
        .ok()
        .and_then(|v| v.get::<(u32,)>())
        .map(|(id,)| id)
    }

    fn show_task_alert(&self, a: &tasks::Alert) {
        match a {
            tasks::Alert::Timer { name, minutes } => {
                play_sound("alarm-clock-elapsed");
                self.notify("alarm-symbolic", &format!("⏱ {name}"), &format!("Acabou o timer de {minutes} min."), vec![], 2);
            }
            tasks::Alert::Task { id, text, at, before } => {
                play_sound("bell");
                let when = chrono::DateTime::from_timestamp_millis(*at)
                    .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
                    .unwrap_or_default();
                let summary = if *before { format!("Em 10 min · {text}") } else { format!("🔔 {text}") };
                let body = if *before { format!("Lembrete às {when}") } else { format!("Lembrete das {when}") };
                if let Some(nid) = self.notify("appointment-soon", &summary, &body, vec!["task-done", "Feito", "task-snooze", "+10 min"], 1) {
                    self.task_ids.borrow_mut().insert(nid, *id);
                }
            }
            tasks::Alert::Break { minutes } => {
                let body = format!("{minutes} min sem parar. Levante, alongue e olhe para longe por uns minutos.");
                self.notify("face-smile", "Hora de uma pausa 🧘", &body, vec!["break-done", "Fiz a pausa"], 1);
            }
        }
    }

    /// E-mail novo num marcador do Gmail; "Abrir" abre o e-mail no navegador.
    fn show_gmail(&self, m: &meet::GmailNew) {
        let Some(conn) = &self.conn else { return };
        let what = match m.label.rsplit('/').next().unwrap_or("") {
            "deploy" => "Deploy esperando aprovação",
            "atribuicao" => "Atribuído a você",
            "review" => "Pedido de review",
            "mencao" => "Você foi mencionado",
            other => other,
        };
        let summary = format!("GitHub · {what}");
        let body = if m.author.is_empty() { m.title.clone() } else { format!("{}\n{}", m.title, m.author) };
        let actions: Vec<&str> = if m.link.is_empty() { vec![] } else { vec!["gmail", "Abrir"] };
        let mut hints = std::collections::HashMap::<String, gtk::glib::Variant>::new();
        hints.insert("urgency".into(), gtk::glib::Variant::from(if m.label.ends_with("deploy") { 2u8 } else { 1u8 }));
        let args = ("Dynamic Island", 0u32, "mail-unread", summary, body, actions, hints, -1i32).to_variant();
        let reply = conn.call_sync(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&args),
            Some(gtk::glib::VariantTy::new("(u)").unwrap()),
            gtk::gio::DBusCallFlags::NONE,
            3000,
            None::<&gtk::gio::Cancellable>,
        );
        if let (Some((id,)), false) = (reply.ok().and_then(|v| v.get::<(u32,)>()), m.link.is_empty()) {
            self.links.borrow_mut().insert(id, m.link.clone());
        }
    }

    fn show_water(&self, r: &water::Reminder) {
        let Some(conn) = &self.conn else { return };
        let mut hints = std::collections::HashMap::<String, gtk::glib::Variant>::new();
        hints.insert("urgency".into(), gtk::glib::Variant::from(1u8));
        let actions = vec!["water250", "+250 ml"];
        let args = ("Dynamic Island", 0u32, "weather-showers", r.summary.as_str(), r.body.as_str(), actions, hints, -1i32).to_variant();
        let _ = conn.call_sync(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&args),
            Some(gtk::glib::VariantTy::new("(u)").unwrap()),
            gtk::gio::DBusCallFlags::NONE,
            3000,
            None::<&gtk::gio::Cancellable>,
        );
    }

    fn show(&self, r: &calendar::Reminder) {
        let Some(conn) = &self.conn else { return };
        let starts = chrono::DateTime::from_timestamp_millis(r.start)
            .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let summary = format!("{} em {} min", r.title, r.minutes);
        let body = if r.meet.is_some() { format!("Começa às {starts} · Google Meet") } else { format!("Começa às {starts}") };
        let actions: Vec<&str> = if r.meet.is_some() { vec!["join", "Entrar"] } else { vec![] };
        let mut hints = std::collections::HashMap::<String, gtk::glib::Variant>::new();
        hints.insert("urgency".into(), gtk::glib::Variant::from(1u8));
        hints.insert("category".into(), "presence".to_variant());
        let args = ("Dynamic Island", 0u32, "appointment-soon", summary, body, actions, hints, -1i32).to_variant();
        let reply = conn.call_sync(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&args),
            Some(gtk::glib::VariantTy::new("(u)").unwrap()),
            gtk::gio::DBusCallFlags::NONE,
            3000,
            None::<&gtk::gio::Cancellable>,
        );
        match reply.ok().and_then(|v| v.get::<(u32,)>()) {
            Some((id,)) => {
                if let Some(url) = &r.meet {
                    self.links.borrow_mut().insert(id, url.clone());
                }
            }
            None => eprintln!("dynamic-island: não consegui mostrar a notificação"),
        }
    }
}

/// Uma ilha (janela + WebView) presa a um monitor.
struct Island {
    monitor: gtk::gdk::Monitor,
    window: gtk::Window,
    webview: wry::WebView,
    /// escondida porque o monitor está com uma janela em tela cheia
    hidden: Cell<bool>,
}

fn create_island(monitor: &gtk::gdk::Monitor, sv: &Services) -> Island {
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Dynamic Island");
    window.set_decorated(false);
    window.set_app_paintable(true);
    if let Some(visual) = WidgetExt::screen(&window).and_then(|s| s.rgba_visual()) {
        window.set_visual(Some(&visual));
    }

    window.init_layer_shell();
    window.set_namespace("dynamic-island");
    window.set_monitor(monitor);
    window.set_layer(Layer::Overlay);
    window.set_anchor(Edge::Top, true);
    // -1: fica colada na borda da tela, por cima do painel, sem reservar espaço.
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_size_request(SURFACE_W, SURFACE_H);

    // Fundo da janela totalmente transparente.
    window.connect_draw(|_, cr| {
        cr.set_operator(gtk::cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        gtk::glib::Propagation::Proceed
    });

    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&container);

    let ipc_window = window.clone();
    let Services { meet, slack, sp, apps, water, tasks, clip, system } = sv.clone();
    let webview = WebViewBuilder::new()
        .with_transparent(true)
        .with_background_color((0, 0, 0, 0))
        .with_devtools(std::env::var_os("ISLAND_DEVTOOLS").is_some())
        .with_initialization_script(&startup_script())
        .with_custom_protocol("island".into(), |_id, req| serve(req))
        .with_ipc_handler(move |req: Request<String>| match serde_json::from_str::<Ipc>(req.body()) {
            Ok(Ipc::Hit { x, y, w, h }) => set_hit_region(&ipc_window, x, y, w, h),
            Ok(Ipc::Log { msg }) => eprintln!("[ui] {msg}"),
            Ok(Ipc::Media { cmd, pos }) => media_command(&cmd, pos),
            Ok(Ipc::Meet { cmd }) => meet.command(&cmd),
            Ok(Ipc::Open { url }) => open_meet_link(&url),
            Ok(Ipc::Gchat { cmd, id, text }) => {
                if matches!(cmd.as_str(), "open" | "send" | "show" | "probe" | "huddle-join" | "huddle-leave") {
                    let text = text.map(|t| t.chars().take(4000).collect::<String>());
                    meet.gchat_command(serde_json::json!({ "cmd": cmd, "id": id, "text": text }));
                }
            }
            Ok(Ipc::Slack { cmd, id, text }) => slack.command(&cmd, id, text),
            Ok(Ipc::Spotify { cmd, uri, context }) => sp.command(&cmd, uri, context),
            Ok(Ipc::App { id, cmd }) => apps.command(&id, &cmd),
            Ok(Ipc::Water { cmd, ml }) => water.command(&cmd, ml),
            Ok(Ipc::Gmail { cmd, url }) => match (cmd.as_str(), url) {
                ("open", Some(u)) => open_gmail_link(&u),
                ("refresh", _) => meet.gmail_refresh(),
                _ => {}
            },
            // OnDemand: o compositor dá o teclado à ilha quando você clica nela.
            Ok(Ipc::Keyboard { on }) => ipc_window.set_keyboard_mode(if on { KeyboardMode::OnDemand } else { KeyboardMode::None }),
            Ok(Ipc::Tasks { cmd, id, text, num, prio }) => {
                if cmd == "note-copy" {
                    if let Some(t) = id.and_then(|id| tasks.note_text(id)) {
                        clip::copy_text(&t);
                    }
                } else {
                    tasks.command(&cmd, id, text, num, prio);
                }
            }
            Ok(Ipc::Clip { cmd, id, name }) => clip.command(&cmd, id, name),
            Ok(Ipc::Sink { name }) => system.set_sink(&name),
            Err(e) => eprintln!("dynamic-island: mensagem IPC inválida: {e}"),
        })
        .with_url("island://localhost/index.html")
        .build_gtk(&container)
        .expect("não consegui criar a WebView");

    window.show_all();
    // Até a interface carregar, só uma faixa pequena no topo recebe o mouse.
    set_hit_region(&window, (SURFACE_W as f64 - 180.0) / 2.0, 0.0, 180.0, 34.0);

    Island {
        monitor: monitor.clone(),
        window,
        webview,
        hidden: Cell::new(false),
    }
}

/// Esconde a ilha dos monitores com janela em tela cheia e mostra de novo nos outros.
fn apply_fullscreen(islands: &[Island], full: &[wayland::Output]) {
    let hide_enabled = hide_on_fullscreen();
    let positions: Vec<(i32, i32)> = islands.iter().map(|i| (i.monitor.geometry().x(), i.monitor.geometry().y())).collect();
    for island in islands {
        let g = island.monitor.geometry();
        let model = island.monitor.model().map(|m| m.to_string()).unwrap_or_default();
        // pela posição; pelo modelo só se a posição do Wayland não bater com nenhum monitor
        let full_here = full.iter().any(|o| {
            (o.x, o.y) == (g.x(), g.y()) || (!positions.contains(&(o.x, o.y)) && !o.model.is_empty() && o.model == model)
        });
        let hide = hide_enabled && full_here;
        if hide != island.hidden.get() {
            island.hidden.set(hide);
            eprintln!(
                "dynamic-island: {} a ilha do monitor {} (tela cheia)",
                if hide { "escondendo" } else { "mostrando" },
                model
            );
            if hide {
                island.window.hide();
            } else {
                island.window.show_all();
                // a área do mouse pode ter se perdido ao esconder: a interface manda de novo
                let _ = island.webview.evaluate_script("window.__resendHit && window.__resendHit();");
            }
        }
    }
}

fn main() {
    // Segredos de `.env` (antes de qualquer thread; veja env.rs).
    env::load();

    // O renderizador DMA-BUF do WebKitGTK faz janelas transparentes piscarem no Wayland
    // em máquinas com NVIDIA (aqui, a sombra da ilha). Quem quiser testar com ele ligado
    // pode definir WEBKIT_DISABLE_DMABUF_RENDERER=0.
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    gtk::init().expect("não consegui iniciar o GTK");

    if !gtk_layer_shell::is_supported() {
        eprintln!(
            "dynamic-island: o compositor não suporta wlr-layer-shell \
             (é preciso uma sessão Wayland como COSMIC, Sway, Hyprland ou KDE)"
        );
        std::process::exit(1);
    }

    // Spotify, Chrome e Slack em segundo plano (substitui o antigo ensure_spotify).
    let apps = apps::Apps::start();
    // Meta de água: lembretes vão para a thread da interface (notificação do sistema).
    let (water_tx, water_rx) = std::sync::mpsc::channel::<water::Reminder>();
    let water = water::Water::start(move |r| {
        let _ = water_tx.send(r);
    });

    // Servidor local para a extensão do Chrome que lê o Google Meet.
    let meet = meet::Meet::default();
    meet.clone().serve();
    // `--probe-gchat`: pede à extensão a estrutura da página do Chat (para ajustar seletores).
    if std::env::args().any(|a| a == "--probe-gchat") {
        meet.gchat_command(serde_json::json!({ "cmd": "probe" }));
    }
    let slack = slack::Slack::start();
    let sp = spotify::Spotify::start();

    // Tarefas, timers e pausa; avisos do PC; Claude Code. Os avisos vão para a thread da
    // interface, que mostra as notificações.
    let (task_tx, task_rx) = std::sync::mpsc::channel::<tasks::Alert>();
    let tasks = tasks::Tasks::start(move |a| {
        let _ = task_tx.send(a);
    });
    let (sys_tx, sys_rx) = std::sync::mpsc::channel::<system::Alert>();
    let system = system::System::start(move |a| {
        let _ = sys_tx.send(a);
    });
    let (claude_tx, claude_rx) = std::sync::mpsc::channel::<claude::Alert>();
    let claude = claude::Claude::start(move |a| {
        let _ = claude_tx.send(a);
    });
    let clip = clip::Clip::start();
    // Tela cheia e inatividade (5 min parado: a ilha cochila e conta como pausa).
    let (desk_tx, desk_rx) = std::sync::mpsc::channel::<wayland::Event>();
    wayland::spawn(5 * 60_000, move |e| {
        let _ = desk_tx.send(e);
    });

    let services = Services {
        meet: meet.clone(),
        slack: slack.clone(),
        sp: sp.clone(),
        apps: apps.clone(),
        water: water.clone(),
        tasks: tasks.clone(),
        clip: clip.clone(),
        system: system.clone(),
    };

    let display = gtk::gdk::Display::default().expect("sem display");
    let islands: Rc<RefCell<Vec<Island>>> = Rc::new(RefCell::new(Vec::new()));
    // monitores em tela cheia agora (para aplicar também nas ilhas criadas depois)
    let fullscreen: Rc<RefCell<Vec<wayland::Output>>> = Rc::default();

    // Uma ilha em cada monitor já conectado.
    for i in 0..display.n_monitors() {
        if let Some(monitor) = display.monitor(i) {
            islands.borrow_mut().push(create_island(&monitor, &services));
        }
    }

    // Monitor conectado depois: cria a ilha dele.
    let added = islands.clone();
    let added_services = services.clone();
    let added_full = fullscreen.clone();
    display.connect_monitor_added(move |_, monitor| {
        added.borrow_mut().push(create_island(monitor, &added_services));
        apply_fullscreen(&added.borrow(), &added_full.borrow());
    });

    // Monitor desconectado: fecha a ilha dele.
    let removed = islands.clone();
    display.connect_monitor_removed(move |_, monitor| {
        removed.borrow_mut().retain(|island| {
            if &island.monitor == monitor {
                island.window.close();
                false
            } else {
                true
            }
        });
    });

    // Estados que vão para a interface, como (função JS, JSON). Cada fonte roda na sua
    // thread; a thread da interface só repassa o último valor de cada uma para a ilha
    // de cada monitor.
    let (tx, rx) = std::sync::mpsc::channel::<(&'static str, String)>();

    // Player (Spotify): uma vez por segundo.
    let media_tx = tx.clone();
    std::thread::spawn(move || loop {
        if media_tx.send(("__media", media_state())).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    });

    // Meet, Google Chat (da extensão) e Slack: uma vez por segundo.
    let meet_tx = tx.clone();
    let meet_state = meet.clone();
    let slack_state = slack.clone();
    let sp_state = sp.clone();
    let apps_state = apps.clone();
    let water_state = water.clone();
    let tasks_state = tasks.clone();
    let clip_state = clip.clone();
    let system_state = system.clone();
    let claude_state = claude.clone();
    let mut sp_last = (String::new(), std::time::Instant::now());
    std::thread::spawn(move || loop {
        let mut sent = meet_tx.send(("__meet", meet_state.snapshot_json())).is_ok()
            && meet_tx.send(("__gchat", meet_state.gchat_json())).is_ok()
            && meet_tx.send(("__gmail", meet_state.gmail_json())).is_ok()
            && meet_tx.send(("__slack", slack_state.snapshot_json())).is_ok()
            && meet_tx.send(("__apps", apps_state.snapshot_json())).is_ok()
            && meet_tx.send(("__water", water_state.snapshot_json())).is_ok()
            && meet_tx.send(("__tasks", tasks_state.snapshot_json())).is_ok()
            && meet_tx.send(("__clip", clip_state.snapshot_json())).is_ok()
            && meet_tx.send(("__system", system_state.snapshot_json())).is_ok()
            && meet_tx.send(("__claude", claude_state.snapshot_json())).is_ok();
        // biblioteca do Spotify é grande: só quando muda (ou a cada 15 s, para ilhas novas)
        let sp_json = sp_state.snapshot_json();
        if sp_json != sp_last.0 || sp_last.1.elapsed() > Duration::from_secs(15) {
            sent = sent && meet_tx.send(("__spotify", sp_json.clone())).is_ok();
            sp_last = (sp_json, std::time::Instant::now());
        }
        if !sent {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    });

    // Agenda do Google Calendar, com lembretes 10 e 5 minutos antes das reuniões.
    let cal_tx = tx;
    let (remind_tx, remind_rx) = std::sync::mpsc::channel::<calendar::Reminder>();
    let cal_meet = meet.clone();
    // `--simulate-reminder`: lembrete de teste 4 s depois de abrir, como se faltassem
    // 10 minutos para uma reunião (o "Entrar" abre a página inicial do Meet).
    if std::env::args().any(|a| a == "--simulate-reminder") {
        let sim_tx = remind_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            let _ = sim_tx.send(calendar::Reminder {
                title: "Reunião de teste".into(),
                start: chrono::Utc::now().timestamp_millis() + 10 * 60_000,
                minutes: 10,
                meet: Some("https://meet.google.com/landing".into()),
            });
        });
    }
    calendar::spawn(
        move |json| {
            let _ = cal_tx.send(("__agenda", json));
        },
        move |r| {
            let _ = remind_tx.send(r);
        },
        move || cal_meet.current_code(),
    );
    let notifier = Notifier::new(water.clone(), tasks.clone());

    let ui_islands = islands.clone();
    let notify_meet = meet.clone();
    let idle_tasks = tasks.clone();
    gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
        let mut latest: Vec<(&str, String)> = Vec::new();
        for (func, json) in rx.try_iter() {
            latest.retain(|(f, _)| *f != func);
            latest.push((func, json));
        }
        for r in water_rx.try_iter() {
            notifier.show_water(&r);
        }
        for a in task_rx.try_iter() {
            notifier.show_task_alert(&a);
            // a interface reage (olhos felizes no timer, por exemplo)
            let kind = match a {
                tasks::Alert::Timer { .. } => "timer",
                tasks::Alert::Task { .. } => "task",
                tasks::Alert::Break { .. } => "break",
            };
            latest.push(("__ding", serde_json::json!({ "kind": kind }).to_string()));
        }
        for a in sys_rx.try_iter() {
            notifier.notify("dialog-warning", &a.summary, &a.body, vec![], 1);
        }
        for a in claude_rx.try_iter() {
            notifier.notify("dialog-information", &a.summary, &a.body, vec![], 1);
        }
        for e in desk_rx.try_iter() {
            match e {
                wayland::Event::Fullscreen(list) => {
                    *fullscreen.borrow_mut() = list;
                    apply_fullscreen(&ui_islands.borrow(), &fullscreen.borrow());
                }
                wayland::Event::Idle(idle) => {
                    idle_tasks.set_idle(idle);
                    latest.retain(|(f, _)| *f != "__idle");
                    latest.push(("__idle", idle.to_string()));
                }
            }
        }
        for m in notify_meet.take_gmail_new() {
            notifier.show_gmail(&m);
        }
        for r in remind_rx.try_iter() {
            notifier.show(&r);
            if let Ok(json) = serde_json::to_string(&r) {
                latest.push(("__remind", json));
            }
        }
        for (func, json) in latest {
            let js = format!("window.{func} && window.{func}({json});");
            for island in ui_islands.borrow().iter() {
                let _ = island.webview.evaluate_script(&js);
            }
        }
        gtk::glib::ControlFlow::Continue
    });

    gtk::main();
}

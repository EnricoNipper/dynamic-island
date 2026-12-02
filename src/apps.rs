//! Apps que a ilha mantém rodando em segundo plano: Spotify, Chrome (Meet e Chat pela
//! extensão) e Slack.
//!
//! - Ao iniciar, a ilha abre os que não estiverem rodando, sem janela.
//! - Se um app fechar (por exemplo, você fechou a janela e ele saiu), a ilha abre de novo
//!   escondido, para a ilha continuar funcionando.
//! - O × na ilha encerra o app de verdade e a ilha para de reabrir, até você clicar em
//!   Abrir na ilha ou até o próximo login.
//!
//! Para tirar um app da lista: `"apps": { "slack": false }` no config.json.

use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

struct App {
    id: &'static str,
    name: &'static str,
    /// Comando para abrir sem janela.
    background: &'static [&'static str],
    /// Comando para mostrar a janela (o app já aberto traz a janela para a frente).
    show: &'static [&'static str],
}

const APPS: &[App] = &[
    App {
        id: "spotify",
        name: "Spotify",
        background: &["/snap/bin/spotify", "--minimized"],
        show: &["/snap/bin/spotify"],
    },
    App {
        id: "chrome",
        name: "Chrome",
        // com a permissão "background" da extensão, o Chrome fica rodando sem janela
        background: &["flatpak", "run", "com.google.Chrome", "--no-startup-window"],
        show: &["flatpak", "run", "com.google.Chrome"],
    },
    App {
        id: "slack",
        name: "Slack",
        background: &["flatpak", "run", "com.slack.Slack", "--startup"],
        show: &["flatpak", "run", "com.slack.Slack"],
    },
];

fn enabled(id: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(crate::calendar::config_path()) else { return true };
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    v["apps"][id].as_bool().unwrap_or(true)
}

fn running(id: &str) -> bool {
    match id {
        // -r: só processos vivos (ignora zumbis)
        "spotify" => Command::new("pgrep")
            .args(["-x", "-r", "R,S,D", "spotify"])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
        "chrome" | "slack" => {
            let app = if id == "chrome" { "com.google.Chrome" } else { "com.slack.Slack" };
            Command::new("flatpak")
                .args(["ps", "--columns=application"])
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim() == app))
        }
        _ => false,
    }
}

fn spawn(cmd: &[&str]) {
    let Some((bin, args)) = cmd.split_first() else { return };
    match Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        // espera o processo terminar numa thread: sem isso ele vira zumbi quando o app
        // fecha, e o pgrep continua achando que ele está rodando
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("dynamic-island: não consegui abrir {bin}: {e}"),
    }
}

fn quit(id: &str) {
    match id {
        "spotify" => {
            // pede para o Spotify sair pelo MPRIS; se não der, encerra o escopo do snap
            let ok = Command::new("gdbus")
                .args([
                    "call", "--session", "--dest", "org.mpris.MediaPlayer2.spotify",
                    "--object-path", "/org/mpris/MediaPlayer2", "--method", "org.mpris.MediaPlayer2.Quit",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                let _ = Command::new("pkill").args(["-x", "spotify"]).status();
            }
        }
        "chrome" => {
            let _ = Command::new("flatpak").args(["kill", "com.google.Chrome"]).status();
        }
        "slack" => {
            let _ = Command::new("flatpak").args(["kill", "com.slack.Slack"]).status();
        }
        _ => {}
    }
}

#[derive(Clone, Default)]
pub struct Apps {
    state: Arc<Mutex<(HashSet<&'static str>, Value)>>,
}

impl Apps {
    /// Abre os apps em segundo plano e vigia a cada 10 s. `ISLAND_NO_SPOTIFY=1` (usado nos
    /// testes) desliga o gerenciador.
    pub fn start() -> Apps {
        let apps = Apps::default();
        if std::env::var_os("ISLAND_NO_SPOTIFY").is_some() {
            return apps;
        }
        let me = apps.clone();
        std::thread::spawn(move || loop {
            me.tick();
            std::thread::sleep(Duration::from_secs(10));
        });
        apps
    }

    fn tick(&self) {
        let stopped = self.state.lock().unwrap().0.clone();
        let mut list = Vec::new();
        for app in APPS.iter().filter(|a| enabled(a.id)) {
            let mut is_running = running(app.id);
            if !is_running && !stopped.contains(app.id) {
                eprintln!("dynamic-island: abrindo {} em segundo plano", app.name);
                spawn(app.background);
                is_running = true;
            }
            list.push(json!({ "id": app.id, "name": app.name, "running": is_running,
                              "stopped": stopped.contains(app.id) }));
        }
        self.state.lock().unwrap().1 = Value::Array(list);
    }

    /// `show` abre a janela (e volta a vigiar), `quit` encerra e para de reabrir.
    pub fn command(&self, id: &str, cmd: &str) {
        let Some(app) = APPS.iter().find(|a| a.id == id) else { return };
        match cmd {
            "show" => {
                self.state.lock().unwrap().0.remove(app.id);
                spawn(app.show);
            }
            "quit" => {
                self.state.lock().unwrap().0.insert(app.id);
                let id = app.id;
                std::thread::spawn(move || quit(id));
            }
            _ => return,
        }
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            me.tick();
        });
    }

    pub fn snapshot_json(&self) -> String {
        self.state.lock().unwrap().1.to_string()
    }
}

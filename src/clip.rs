//! Histórico do que você copiou e textos rápidos ("copia meu pix").
//!
//! O histórico vem do `wl-paste --watch` (protocolo data-control do Wayland) e fica só
//! na memória: some quando a ilha reinicia. Os últimos 30 textos, sem repetir. Cópias
//! marcadas como senha pelo gerenciador de senhas (`x-kde-passwordManagerHint`) e
//! conteúdos que não são texto ficam de fora.
//!
//! Textos rápidos vêm do config.json:
//!
//! ```json
//! { "snippets": { "Pix": "seu-email@exemplo.com", "Endereço": "Rua ..." } }
//! ```
//!
//! `"clipboard": false` desliga o histórico.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

const MAX_ITEMS: usize = 30;
const MAX_CHARS: usize = 20_000;
/// Separador entre cópias na saída do `wl-paste --watch` (record separator).
const SEP: u8 = 0x1e;

/// Roda para cada cópia: escreve o texto (ou nada, se for senha ou não for texto) e o
/// separador.
const WATCH_SCRIPT: &str = r#"types="$(wl-paste --list-types 2>/dev/null)"
case "$types" in
  *x-kde-passwordManagerHint*) cat >/dev/null ;;
  *text/plain*|*UTF8_STRING*|*TEXT*|*STRING*) head -c 80000 ; cat >/dev/null ;;
  *) cat >/dev/null ;;
esac
printf '\036'"#;

fn config() -> Value {
    std::fs::read_to_string(crate::calendar::config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn snippets() -> Vec<(String, String)> {
    config()["snippets"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.chars().take(30).collect(), v.as_str()?.chars().take(MAX_CHARS).collect())))
                .take(12)
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Default)]
struct State {
    next_id: u64,
    /// (id, hora em ms, texto), o mais novo primeiro
    items: Vec<(u64, i64, String)>,
    enabled: bool,
}

#[derive(Clone, Default)]
pub struct Clip {
    state: Arc<Mutex<State>>,
}

/// Põe um texto na área de transferência.
pub fn copy_text(text: &str) {
    use std::io::Write;
    match Command::new("wl-copy").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("dynamic-island: não consegui copiar (wl-copy): {e}"),
    }
}

impl Clip {
    pub fn start() -> Clip {
        let clip = Clip::default();
        let enabled = config()["clipboard"].as_bool().unwrap_or(true);
        clip.state.lock().unwrap().enabled = enabled;
        if !enabled {
            return clip;
        }
        let me = clip.clone();
        std::thread::spawn(move || loop {
            if let Err(e) = me.watch() {
                eprintln!("dynamic-island: histórico de cópias: {e}");
            }
            // wl-paste saiu (sessão reiniciou, por exemplo): tenta de novo
            std::thread::sleep(Duration::from_secs(10));
        });
        clip
    }

    fn watch(&self) -> std::io::Result<()> {
        let mut child = Command::new("wl-paste")
            .args(["--type", "text", "--watch", "sh", "-c", WATCH_SCRIPT])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut out = child.stdout.take().expect("stdout");
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = out.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            while let Some(pos) = buf.iter().position(|b| *b == SEP) {
                let rec: Vec<u8> = buf.drain(..=pos).take(pos).collect();
                self.push(String::from_utf8_lossy(&rec).into_owned());
            }
            // cópia gigante sem separador: descarta
            if buf.len() > 200_000 {
                buf.clear();
            }
        }
        let _ = child.wait();
        Ok(())
    }

    fn push(&self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let text: String = text.chars().take(MAX_CHARS).collect();
        let mut s = self.state.lock().unwrap();
        s.items.retain(|(_, _, t)| *t != text);
        s.next_id += 1;
        let id = s.next_id;
        s.items.insert(0, (id, chrono::Local::now().timestamp_millis(), text));
        s.items.truncate(MAX_ITEMS);
    }

    /// `copy` (id), `del` (id), `clear` e `snippet` (nome).
    pub fn command(&self, cmd: &str, id: Option<u64>, name: Option<String>) {
        match cmd {
            "copy" => {
                let text = {
                    let s = self.state.lock().unwrap();
                    id.and_then(|id| s.items.iter().find(|(i, _, _)| *i == id).map(|(_, _, t)| t.clone()))
                };
                if let Some(t) = text {
                    copy_text(&t);
                }
            }
            "del" => {
                let Some(id) = id else { return };
                self.state.lock().unwrap().items.retain(|(i, _, _)| *i != id);
            }
            "clear" => self.state.lock().unwrap().items.clear(),
            "snippet" => {
                let Some(name) = name else { return };
                if let Some((_, text)) = snippets().into_iter().find(|(k, _)| *k == name) {
                    copy_text(&text);
                }
            }
            _ => {}
        }
    }

    pub fn snapshot_json(&self) -> String {
        let s = self.state.lock().unwrap();
        // na interface só vai o começo de cada cópia
        let items: Vec<Value> = s
            .items
            .iter()
            .map(|(id, at, t)| {
                let preview: String = t.chars().take(300).collect();
                json!({ "id": id, "at": at, "text": preview, "len": t.chars().count() })
            })
            .collect();
        let names: Vec<String> = snippets().into_iter().map(|(k, _)| k).collect();
        json!({ "enabled": s.enabled, "items": items, "snippets": names }).to_string()
    }
}

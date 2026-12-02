//! Tarefas, lembretes, timers com nome, notas, hábitos do dia e lembrete de pausa.
//!
//! Tudo fica em `~/.local/state/dynamic-island/tasks.json` (só o seu usuário lê) e é
//! compartilhado pelas ilhas de todos os monitores. Uma thread confere uma vez por
//! segundo os timers que acabaram e as tarefas com horário, e manda as notificações.
//!
//! - **Tarefa**: texto, prioridade (0 normal, 1 alta, 2 urgente) e horário opcional.
//!   Com horário, vira lembrete: aviso 10 min antes (se foi criada com folga) e na hora,
//!   com os botões "Feito" e "+10 min". Tarefas feitas somem no dia seguinte.
//! - **Timer**: nome e minutos; corre ao lado da cápsula e toca um som ao acabar.
//! - **Nota**: texto livre.
//! - **Hábitos**: lista do config.json (`"habits": ["Exercício", "Leitura"]`), marcados
//!   por dia.
//! - **Pausa**: depois de `every_min` minutos mexendo no PC sem parar (`"breaks":
//!   { "every_min": 50 }`; `0` desliga), avisa para levantar. Ficar 5 min sem mexer conta
//!   como pausa.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MAX_TEXT: usize = 300;
const MAX_NOTE: usize = 5000;
const MAX_ITEMS: usize = 200;
const BEFORE_MS: i64 = 10 * 60_000;
const SNOOZE_MS: i64 = 10 * 60_000;

fn state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    base.join("dynamic-island/tasks.json")
}

fn config() -> Value {
    std::fs::read_to_string(crate::calendar::config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn habit_names() -> Vec<String> {
    match config()["habits"].as_array() {
        Some(list) => list.iter().filter_map(|h| h.as_str()).map(|s| s.chars().take(40).collect()).take(8).collect(),
        None => vec!["Exercício".into(), "Leitura".into()],
    }
}

fn break_every_min() -> i64 {
    config()["breaks"]["every_min"].as_i64().unwrap_or(50).clamp(0, 240)
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn start_of_today_ms() -> i64 {
    Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|d| d.and_local_timezone(Local).single())
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect::<String>().trim().to_string()
}

#[derive(Serialize, Deserialize, Clone)]
struct Task {
    id: u64,
    text: String,
    prio: u8,
    at: Option<i64>,
    done: bool,
    done_at: Option<i64>,
    created: i64,
    /// aviso de 10 min antes já mandado
    #[serde(default)]
    warned: bool,
    /// aviso na hora já mandado
    #[serde(default)]
    notified: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct Timer {
    id: u64,
    name: String,
    ends: i64,
    total_ms: i64,
}

#[derive(Serialize, Deserialize, Clone)]
struct Note {
    id: u64,
    text: String,
    updated: i64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Habits {
    date: String,
    done: Vec<String>,
    breaks: u32,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    next_id: u64,
    tasks: Vec<Task>,
    timers: Vec<Timer>,
    notes: Vec<Note>,
    habits: Habits,
}

/// Pausa: só em memória (depende de você estar mexendo no PC agora).
struct Breaks {
    active_since: i64,
    idle: bool,
    last_reminder: i64,
    /// lembrete na tela até você fazer a pausa
    due: bool,
}

/// Notificação pedida pela thread de conferência.
pub enum Alert {
    Timer { name: String, minutes: i64 },
    Task { id: u64, text: String, at: i64, before: bool },
    Break { minutes: i64 },
}

#[derive(Clone)]
pub struct Tasks {
    store: Arc<Mutex<Store>>,
    breaks: Arc<Mutex<Breaks>>,
}

impl Tasks {
    pub fn start(alert: impl Fn(Alert) + Send + 'static) -> Tasks {
        let mut store: Store = std::fs::read_to_string(state_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self::rollover(&mut store);
        let me = Tasks {
            store: Arc::new(Mutex::new(store)),
            breaks: Arc::new(Mutex::new(Breaks { active_since: now_ms(), idle: false, last_reminder: 0, due: false })),
        };
        let check = me.clone();
        std::thread::spawn(move || loop {
            for a in check.due_alerts() {
                alert(a);
            }
            std::thread::sleep(Duration::from_secs(1));
        });
        me
    }

    fn rollover(s: &mut Store) {
        if s.habits.date != today() {
            s.habits = Habits { date: today(), ..Default::default() };
        }
        // tarefas feitas antes de hoje saem da lista
        let start = start_of_today_ms();
        s.tasks.retain(|t| !t.done || t.done_at.unwrap_or(0) >= start);
    }

    fn save(s: &Store) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = state_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        let ok = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(serde_json::to_string(s).unwrap_or_default().as_bytes()))
            .and_then(|_| std::fs::rename(&tmp, &path));
        if let Err(e) = ok {
            eprintln!("dynamic-island: não consegui salvar as tarefas: {e}");
        }
    }

    fn new_id(s: &mut Store) -> u64 {
        s.next_id += 1;
        s.next_id
    }

    /// Comandos da interface (e dos botões das notificações).
    pub fn command(&self, cmd: &str, id: Option<u64>, text: Option<String>, num: Option<f64>, prio: Option<u8>) {
        if cmd == "break-done" {
            let mut b = self.breaks.lock().unwrap();
            b.active_since = now_ms();
            b.due = false;
            drop(b);
            let mut s = self.store.lock().unwrap();
            Self::rollover(&mut s);
            s.habits.breaks += 1;
            Self::save(&s);
            return;
        }
        let mut s = self.store.lock().unwrap();
        Self::rollover(&mut s);
        let now = now_ms();
        let find = |s: &mut Store, id: Option<u64>| id.and_then(|id| s.tasks.iter().position(|t| t.id == id));
        match cmd {
            "task-add" => {
                let text = clean(text.as_deref().unwrap_or(""), MAX_TEXT);
                if text.is_empty() || s.tasks.len() >= MAX_ITEMS {
                    return;
                }
                // num: horário em ms (até um ano para frente)
                let at = num.map(|n| n as i64).filter(|at| *at > now - 60_000 && *at < now + 366 * 86_400_000);
                let prio = prio.unwrap_or(0).min(2);
                let id = Self::new_id(&mut s);
                // criada em cima da hora: não manda o aviso de 10 min antes
                let warned = at.is_some_and(|at| at - now <= BEFORE_MS + 60_000);
                s.tasks.push(Task { id, text, prio, at, done: false, done_at: None, created: now, warned, notified: false });
            }
            "task-toggle" => {
                let Some(i) = find(&mut s, id) else { return };
                let t = &mut s.tasks[i];
                t.done = !t.done;
                t.done_at = t.done.then_some(now);
            }
            "task-done" => {
                let Some(i) = find(&mut s, id) else { return };
                s.tasks[i].done = true;
                s.tasks[i].done_at = Some(now);
            }
            "task-prio" => {
                let Some(i) = find(&mut s, id) else { return };
                s.tasks[i].prio = (s.tasks[i].prio + 1) % 3;
            }
            "task-snooze" => {
                let Some(i) = find(&mut s, id) else { return };
                let t = &mut s.tasks[i];
                t.at = Some(now + SNOOZE_MS);
                t.warned = true;
                t.notified = false;
            }
            "task-del" => {
                let Some(i) = find(&mut s, id) else { return };
                s.tasks.remove(i);
            }
            "timer-add" => {
                let minutes = num.unwrap_or(0.0);
                if !(0.5..=24.0 * 60.0).contains(&minutes) || s.timers.len() >= 20 {
                    return;
                }
                let mut name = clean(text.as_deref().unwrap_or(""), 40);
                if name.is_empty() {
                    name = "Timer".into();
                }
                let total_ms = (minutes * 60_000.0) as i64;
                let id = Self::new_id(&mut s);
                s.timers.push(Timer { id, name, ends: now + total_ms, total_ms });
            }
            "timer-plus" => {
                let Some(t) = id.and_then(|id| s.timers.iter_mut().find(|t| t.id == id)) else { return };
                t.ends += 60_000;
                t.total_ms += 60_000;
            }
            "timer-del" => {
                let Some(id) = id else { return };
                s.timers.retain(|t| t.id != id);
            }
            "note-add" => {
                let text = clean(text.as_deref().unwrap_or(""), MAX_NOTE);
                if text.is_empty() || s.notes.len() >= MAX_ITEMS {
                    return;
                }
                let id = Self::new_id(&mut s);
                s.notes.insert(0, Note { id, text, updated: now });
            }
            "note-save" => {
                let text = clean(text.as_deref().unwrap_or(""), MAX_NOTE);
                let Some(i) = id.and_then(|id| s.notes.iter().position(|n| n.id == id)) else { return };
                if text.is_empty() {
                    s.notes.remove(i);
                } else {
                    let mut n = s.notes.remove(i);
                    n.text = text;
                    n.updated = now;
                    s.notes.insert(0, n);
                }
            }
            "note-del" => {
                let Some(id) = id else { return };
                s.notes.retain(|n| n.id != id);
            }
            "habit-toggle" => {
                let Some(name) = text.filter(|n| habit_names().contains(n)) else { return };
                if let Some(i) = s.habits.done.iter().position(|h| *h == name) {
                    s.habits.done.remove(i);
                } else {
                    s.habits.done.push(name);
                }
            }
            _ => return,
        }
        Self::save(&s);
    }

    /// Texto de uma nota (para copiar).
    pub fn note_text(&self, id: u64) -> Option<String> {
        self.store.lock().unwrap().notes.iter().find(|n| n.id == id).map(|n| n.text.clone())
    }

    /// Inatividade vinda do Wayland: 5 min parado conta como pausa.
    pub fn set_idle(&self, idle: bool) {
        let mut b = self.breaks.lock().unwrap();
        if b.idle && !idle {
            b.active_since = now_ms();
            b.due = false;
        }
        b.idle = idle;
    }

    fn due_alerts(&self) -> Vec<Alert> {
        let now = now_ms();
        let mut out = Vec::new();
        let mut s = self.store.lock().unwrap();
        Self::rollover(&mut s);
        let mut changed = false;

        let (ended, running): (Vec<Timer>, Vec<Timer>) = std::mem::take(&mut s.timers).into_iter().partition(|t| t.ends <= now);
        s.timers = running;
        for t in ended {
            changed = true;
            out.push(Alert::Timer { name: t.name, minutes: (t.total_ms + 30_000) / 60_000 });
        }

        for t in s.tasks.iter_mut().filter(|t| !t.done) {
            let Some(at) = t.at else { continue };
            if !t.notified && at <= now {
                t.notified = true;
                t.warned = true;
                changed = true;
                out.push(Alert::Task { id: t.id, text: t.text.clone(), at, before: false });
            } else if !t.warned && at - now <= BEFORE_MS {
                t.warned = true;
                changed = true;
                out.push(Alert::Task { id: t.id, text: t.text.clone(), at, before: true });
            }
        }
        if changed {
            Self::save(&s);
        }
        drop(s);

        let every = break_every_min();
        let mut b = self.breaks.lock().unwrap();
        // aviso ignorado: sai da cápsula depois de 15 min (volta no próximo)
        if b.due && now - b.last_reminder > 15 * 60_000 {
            b.due = false;
        }
        if every > 0 && !b.idle {
            let ms = every * 60_000;
            if now - b.active_since >= ms && now - b.last_reminder >= ms {
                b.last_reminder = now;
                b.due = true;
                out.push(Alert::Break { minutes: (now - b.active_since) / 60_000 });
            }
        }
        out
    }

    pub fn snapshot_json(&self) -> String {
        let now = now_ms();
        let mut s = self.store.lock().unwrap();
        Self::rollover(&mut s);
        let mut tasks = s.tasks.clone();
        // a fazer primeiro; depois por horário (sem horário no fim), prioridade e criação
        tasks.sort_by_key(|t| (t.done, t.at.unwrap_or(i64::MAX), std::cmp::Reverse(t.prio), t.created));
        let done: Vec<String> = s.habits.done.clone();
        let habits: Vec<Value> = habit_names().into_iter().map(|h| json!({ "name": h, "done": done.contains(&h) })).collect();
        let every = break_every_min();
        let b = self.breaks.lock().unwrap();
        json!({
            "now": now,
            "tasks": tasks.iter().map(|t| json!({ "id": t.id, "text": t.text, "prio": t.prio, "at": t.at, "done": t.done })).collect::<Vec<_>>(),
            "timers": s.timers.iter().map(|t| json!({ "id": t.id, "name": t.name, "ends": t.ends, "total": t.total_ms })).collect::<Vec<_>>(),
            "notes": s.notes.iter().map(|n| json!({ "id": n.id, "text": n.text, "updated": n.updated })).collect::<Vec<_>>(),
            "habits": habits,
            "breaks": {
                "every_min": every, "count": s.habits.breaks, "idle": b.idle, "due": b.due,
                "next": if every > 0 { Some(b.active_since + every * 60_000) } else { None },
            },
        })
        .to_string()
    }
}

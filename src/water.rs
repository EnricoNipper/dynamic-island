//! Meta de água do dia.
//!
//! O dia fica em `~/.local/state/dynamic-island/water.json` (zera à meia-noite). A meta
//! e o horário vêm de `~/.config/dynamic-island/config.json`, com estes padrões:
//!
//! ```json
//! { "water": { "goal_ml": 2500, "start": "08:00", "end": "21:00", "every_min": 60 } }
//! ```
//!
//! Entre `start` e `end` a meta é dividida por igual (por exemplo, 3 L das 8h às 17h dá
//! 333 ml por hora, 5,6 ml por minuto) e a ilha calcula quanto você já deveria ter bebido.
//! Depois de `every_min` minutos sem registrar água (contando do início do período, se
//! ainda não bebeu nada), ela avisa quanto você está atrasado: notificação do sistema com
//! o botão "+250 ml", e a ilha fica azul até você beber (ou por 20 minutos). O aviso se
//! repete a cada `every_min` minutos enquanto você não beber.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Local, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const DUE_FOR_MIN: i64 = 20;

#[derive(Clone)]
struct Settings {
    goal_ml: u32,
    start: NaiveTime,
    end: NaiveTime,
    every_min: i64,
}

fn settings() -> Settings {
    let v: Value = std::fs::read_to_string(crate::calendar::config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let w = &v["water"];
    let time = |k: &str, d: &str| {
        NaiveTime::parse_from_str(w[k].as_str().unwrap_or(d), "%H:%M")
            .unwrap_or_else(|_| NaiveTime::parse_from_str(d, "%H:%M").unwrap())
    };
    Settings {
        goal_ml: w["goal_ml"].as_u64().map(|g| g.clamp(500, 8000) as u32).unwrap_or(2500),
        start: time("start", "08:00"),
        end: time("end", "21:00"),
        every_min: w["every_min"].as_i64().unwrap_or(60).clamp(15, 240),
    }
}

fn state_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    base.join("dynamic-island/water.json")
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Day {
    date: String,
    /// (hora em ms, ml) de cada gole; o total é a soma
    log: Vec<(i64, u32)>,
    /// meta escolhida na ilha (sobrepõe a do config.json)
    goal_ml: Option<u32>,
    last_reminder: Option<i64>,
}

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

/// Lembrete para a notificação do sistema.
pub struct Reminder {
    pub summary: String,
    pub body: String,
}

#[derive(Clone)]
pub struct Water {
    day: Arc<Mutex<Day>>,
}

impl Water {
    pub fn start(remind: impl Fn(Reminder) + Send + 'static) -> Water {
        let mut day: Day = std::fs::read_to_string(state_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if day.date != today() {
            day = Day { date: today(), goal_ml: day.goal_ml, ..Default::default() };
        }
        let water = Water { day: Arc::new(Mutex::new(day)) };
        let me = water.clone();
        std::thread::spawn(move || loop {
            if let Some(r) = me.check_reminder() {
                remind(r);
            }
            std::thread::sleep(Duration::from_secs(60));
        });
        water
    }

    fn rollover(day: &mut Day) {
        if day.date != today() {
            *day = Day { date: today(), goal_ml: day.goal_ml, ..Default::default() };
        }
    }

    fn save(day: &Day) {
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
            .and_then(|mut f| f.write_all(serde_json::to_string(day).unwrap_or_default().as_bytes()))
            .and_then(|_| std::fs::rename(&tmp, &path));
        if let Err(e) = ok {
            eprintln!("dynamic-island: não consegui salvar a água do dia: {e}");
        }
    }

    /// `add` (ml), `undo` e `goal` (ml).
    pub fn command(&self, cmd: &str, ml: Option<f64>) {
        let mut day = self.day.lock().unwrap();
        Self::rollover(&mut day);
        match (cmd, ml) {
            ("add", Some(ml)) if (50.0..=2000.0).contains(&ml) => day.log.push((now_ms(), ml as u32)),
            ("undo", _) => {
                day.log.pop();
            }
            ("goal", Some(ml)) if (500.0..=8000.0).contains(&ml) => day.goal_ml = Some(ml as u32),
            _ => return,
        }
        Self::save(&day);
    }

    fn goal(&self, day: &Day, s: &Settings) -> u32 {
        day.goal_ml.unwrap_or(s.goal_ml)
    }

    /// Quanto já deveria ter bebido agora (meta distribuída entre start e end).
    fn expected(goal: u32, s: &Settings) -> u32 {
        let now = Local::now().time();
        let secs = |t: NaiveTime| t.num_seconds_from_midnight() as f64;
        let span = (secs(s.end) - secs(s.start)).max(3600.0);
        let frac = ((secs(now) - secs(s.start)) / span).clamp(0.0, 1.0);
        (goal as f64 * frac).round() as u32
    }

    /// Meta por hora no período.
    fn per_hour(goal: u32, s: &Settings) -> u32 {
        let secs = |t: NaiveTime| t.num_seconds_from_midnight() as f64;
        let hours = ((secs(s.end) - secs(s.start)) / 3600.0).max(1.0);
        (goal as f64 / hours).round() as u32
    }

    fn check_reminder(&self) -> Option<Reminder> {
        let s = settings();
        let mut day = self.day.lock().unwrap();
        Self::rollover(&mut day);
        let now_t = Local::now().time();
        if now_t < s.start || now_t > s.end {
            return None;
        }
        let total: u32 = day.log.iter().map(|(_, ml)| ml).sum();
        let goal = self.goal(&day, &s);
        let behind = Self::expected(goal, &s).saturating_sub(total);
        let every = s.every_min * 60_000;
        // sem gole hoje: conta a partir do início do período
        let start_ms = Local::now()
            .with_time(s.start)
            .single()
            .map(|d| d.timestamp_millis())
            .unwrap_or(0);
        let last_drink = day.log.last().map(|(t, _)| *t).unwrap_or(0).max(start_ms);
        let last_rem = day.last_reminder.unwrap_or(0);
        let now = now_ms();
        if total >= goal || now - last_drink < every || now - last_rem < every {
            return None;
        }
        day.last_reminder = Some(now);
        Self::save(&day);
        let hour_ml = Self::per_hour(goal, &s);
        let mins = (now - last_drink) / 60_000;
        let since = match (mins / 60, mins % 60) {
            (0, m) => format!("{m} min"),
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        };
        let body = if behind >= 50 {
            format!(
                "{since} sem água · você está {} ml atrasado. Já deveria ter {} (tem {}).",
                round50(behind),
                liters(Self::expected(goal, &s)),
                liters(total)
            )
        } else {
            format!("{since} sem água · você está no ritmo. Beba ~{} ml na próxima hora.", round50(hour_ml))
        };
        Some(Reminder { summary: "Hora de beber água 💧".into(), body })
    }

    pub fn snapshot_json(&self) -> String {
        let s = settings();
        let mut day = self.day.lock().unwrap();
        Self::rollover(&mut day);
        let total: u32 = day.log.iter().map(|(_, ml)| ml).sum();
        let goal = self.goal(&day, &s);
        let expected = Self::expected(goal, &s);
        let now = now_ms();
        // "due": lembrete recente ainda sem gole depois dele
        let due = day.last_reminder.is_some_and(|r| {
            now - r < DUE_FOR_MIN * 60_000 && day.log.last().is_none_or(|(t, _)| *t < r)
        }) && total < goal;
        let next = day.last_reminder.max(day.log.last().map(|(t, _)| *t)).map(|t| t + s.every_min * 60_000);
        let per_hour = Self::per_hour(goal, &s);
        json!({
            "total": total, "goal": goal, "expected": expected, "due": due,
            "per_hour": per_hour, "per_min": per_hour as f64 / 60.0, "every_min": s.every_min,
            "count": day.log.len(), "last": day.log.last().map(|(t, _)| t),
            "next": next, "start": s.start.format("%H:%M").to_string(), "end": s.end.format("%H:%M").to_string(),
        })
        .to_string()
    }
}

fn round50(ml: u32) -> u32 {
    (ml + 49) / 50 * 50
}

/// 0 -> "0 L", 540 -> "0,54 L", 2500 -> "2,5 L", 3000 -> "3 L"
fn liters(ml: u32) -> String {
    let s = format!("{:.2}", ml as f64 / 1000.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{} L", s.replace('.', ","))
}


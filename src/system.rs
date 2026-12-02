//! Como está o PC: CPU, memória, temperatura, bateria, disco e os programas que mais
//! pesam agora. Também lista as saídas de áudio (PipeWire/PulseAudio pelo `pactl`) para
//! escolher onde o som toca.
//!
//! Lê `/proc` e `/sys` a cada 2 s. Avisa (notificação, no máximo a cada 30 min por tipo)
//! quando a temperatura ou a memória passam do limite por 30 s seguidos, quando a bateria
//! fica baixa e quando o disco está quase cheio. Limites no config.json:
//!
//! ```json
//! { "system": { "temp_c": 90, "mem_pct": 90, "battery_pct": 15, "disk_pct": 95 } }
//! ```

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const SAMPLE: Duration = Duration::from_secs(2);
const SUSTAIN: Duration = Duration::from_secs(30);
const ALERT_EVERY: Duration = Duration::from_secs(30 * 60);

struct Limits {
    temp_c: f64,
    mem_pct: f64,
    battery_pct: f64,
    disk_pct: f64,
}

fn limits() -> Limits {
    let v: Value = std::fs::read_to_string(crate::calendar::config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let s = &v["system"];
    let get = |k: &str, d: f64, lo: f64, hi: f64| s[k].as_f64().unwrap_or(d).clamp(lo, hi);
    Limits {
        temp_c: get("temp_c", 90.0, 50.0, 110.0),
        mem_pct: get("mem_pct", 90.0, 50.0, 99.0),
        battery_pct: get("battery_pct", 15.0, 5.0, 50.0),
        disk_pct: get("disk_pct", 95.0, 50.0, 99.0),
    }
}

/// Aviso para a notificação do sistema.
pub struct Alert {
    pub summary: String,
    pub body: String,
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// (ocupado, total) em ticks, da linha `cpu` de /proc/stat
fn cpu_ticks() -> Option<(u64, u64)> {
    let text = read("/proc/stat")?;
    let line = text.lines().next()?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let total: u64 = v.iter().take(8).sum();
    Some((total - idle, total))
}

/// (total, disponível) em bytes
fn memory() -> Option<(u64, u64)> {
    let text = read("/proc/meminfo")?;
    let field = |k: &str| {
        text.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    Some((field("MemTotal:")?, field("MemAvailable:")?))
}

/// Temperatura do processador (coretemp/k10temp; senão a zona ACPI), em °C.
fn temperature() -> Option<f64> {
    let mut fallback = None;
    for e in std::fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        let dir = e.path();
        let name = std::fs::read_to_string(dir.join("name")).unwrap_or_default();
        let t = std::fs::read_to_string(dir.join("temp1_input")).ok().and_then(|v| v.trim().parse::<f64>().ok());
        match name.trim() {
            "coretemp" | "k10temp" | "zenpower" => {
                if let Some(t) = t {
                    return Some(t / 1000.0);
                }
            }
            "acpitz" => fallback = t.map(|t| t / 1000.0),
            _ => {}
        }
    }
    fallback
}

/// (porcentagem, carregando?)
fn battery() -> Option<(f64, String)> {
    for e in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let dir = e.path();
        if std::fs::read_to_string(dir.join("type")).unwrap_or_default().trim() != "Battery" {
            continue;
        }
        let cap = std::fs::read_to_string(dir.join("capacity")).ok()?.trim().parse::<f64>().ok()?;
        let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default().trim().to_string();
        return Some((cap, status));
    }
    None
}

/// (total, livre) em bytes da partição raiz
fn disk() -> Option<(u64, u64)> {
    let out = Command::new("df").args(["-B1", "--output=size,avail", "/"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut it = text.lines().nth(1)?.split_whitespace().map(|n| n.parse::<u64>().ok());
    Some((it.next()??, it.next()??))
}

/// Ticks de CPU e memória (bytes) de cada processo, somados pelo nome do programa.
fn processes() -> HashMap<String, (u64, u64)> {
    let page = 4096u64;
    let mut map: HashMap<String, (u64, u64)> = HashMap::new();
    let Ok(dir) = std::fs::read_dir("/proc") else { return map };
    for e in dir.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().filter(|n| n.bytes().all(|b| b.is_ascii_digit())) else { continue };
        let Some(stat) = read(&format!("/proc/{pid}/stat")) else { continue };
        // comm fica entre parênteses e pode ter espaços
        let (Some(a), Some(b)) = (stat.find('('), stat.rfind(')')) else { continue };
        let comm = stat[a + 1..b].to_string();
        let rest: Vec<&str> = stat[b + 2..].split_whitespace().collect();
        // depois do comm: state(0) ... utime(11) stime(12) ... rss(21)
        let ticks = rest.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
            + rest.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let rss = rest.get(21).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * page;
        let entry = map.entry(program_name(&comm)).or_default();
        entry.0 += ticks;
        entry.1 += rss;
    }
    map
}

/// Junta os processos de um mesmo programa ("chrome", "chrome_crashpad"... -> "chrome").
fn program_name(comm: &str) -> String {
    let lower = comm.to_lowercase();
    for known in ["chrome", "slack", "spotify", "firefox", "code", "cargo", "rustc", "java", "node", "docker", "python"] {
        if lower.starts_with(known) {
            return known.to_string();
        }
    }
    if lower.starts_with("webkit") {
        return "webkit".into();
    }
    comm.to_string()
}

#[derive(Default)]
struct Sample {
    cpu: Option<(u64, u64)>,
    procs: HashMap<String, (u64, u64)>,
}

#[derive(Default)]
struct State {
    snapshot: Value,
    sinks: Value,
    /// desde quando cada limite está estourado
    over_since: HashMap<&'static str, Instant>,
    last_alert: HashMap<&'static str, Instant>,
}

#[derive(Clone, Default)]
pub struct System {
    state: Arc<Mutex<State>>,
}

impl System {
    pub fn start(alert: impl Fn(Alert) + Send + 'static) -> System {
        let sys = System::default();
        let me = sys.clone();
        std::thread::spawn(move || {
            let mut prev = Sample::default();
            let mut disk_cache: (Option<(u64, u64)>, Option<Instant>) = (None, None);
            let mut tick = 0u64;
            loop {
                if disk_cache.1.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                    disk_cache = (disk(), Some(Instant::now()));
                }
                for a in me.sample(&mut prev, disk_cache.0) {
                    alert(a);
                }
                if tick % 2 == 0 {
                    let sinks = sinks();
                    me.state.lock().unwrap().sinks = sinks;
                }
                tick += 1;
                std::thread::sleep(SAMPLE);
            }
        });
        sys
    }

    fn sample(&self, prev: &mut Sample, disk: Option<(u64, u64)>) -> Vec<Alert> {
        let cpu = cpu_ticks();
        let procs = processes();
        let now = Instant::now();
        let cpu_pct = match (cpu, prev.cpu) {
            (Some((b1, t1)), Some((b0, t0))) if t1 > t0 => Some((b1 - b0) as f64 / (t1 - t0) as f64 * 100.0),
            _ => None,
        };
        // CPU de cada programa: ticks no intervalo / ticks totais do sistema
        let total_ticks = match (cpu, prev.cpu) {
            (Some((_, t1)), Some((_, t0))) if t1 > t0 => (t1 - t0) as f64,
            _ => 0.0,
        };
        let mut top: Vec<(String, f64, u64)> = procs
            .iter()
            .map(|(name, (ticks, rss))| {
                let before = prev.procs.get(name).map(|p| p.0).unwrap_or(*ticks);
                let pct = if total_ticks > 0.0 { ticks.saturating_sub(before) as f64 / total_ticks * 100.0 } else { 0.0 };
                (name.clone(), pct, *rss)
            })
            .collect();
        top.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(b.2.cmp(&a.2)));
        let top: Vec<Value> = top
            .into_iter()
            .take(5)
            .map(|(n, pct, rss)| json!({ "name": n, "cpu": (pct * 10.0).round() / 10.0, "mem": rss }))
            .collect();
        *prev = Sample { cpu, procs };

        let mem = memory();
        let temp = temperature();
        let bat = battery();
        let lim = limits();
        let mem_pct = mem.map(|(t, a)| (t - a.min(t)) as f64 / t.max(1) as f64 * 100.0);
        let disk_pct = disk.map(|(t, f)| (t - f.min(t)) as f64 / t.max(1) as f64 * 100.0);
        let discharging = bat.as_ref().is_some_and(|(_, s)| s == "Discharging");

        let mut alerts = Vec::new();
        let mut s = self.state.lock().unwrap();
        let mut check = |kind: &'static str, over: bool, sustain: bool, a: Alert| -> bool {
            if !over {
                s.over_since.remove(kind);
                return false;
            }
            let since = *s.over_since.entry(kind).or_insert(now);
            if sustain && since.elapsed() < SUSTAIN {
                return false;
            }
            if s.last_alert.get(kind).is_none_or(|t| t.elapsed() > ALERT_EVERY) {
                s.last_alert.insert(kind, now);
                alerts.push(a);
            }
            true
        };
        let hot = check(
            "temp",
            temp.is_some_and(|t| t >= lim.temp_c),
            true,
            Alert { summary: "PC esquentando 🔥".into(), body: format!("Processador a {:.0} °C. Veja o que está pesando na aba PC.", temp.unwrap_or(0.0)) },
        );
        let full_mem = check(
            "mem",
            mem_pct.is_some_and(|m| m >= lim.mem_pct),
            true,
            Alert { summary: "Memória quase cheia".into(), body: format!("{:.0}% da memória em uso. Veja o que está pesando na aba PC.", mem_pct.unwrap_or(0.0)) },
        );
        let low_bat = check(
            "battery",
            discharging && bat.as_ref().is_some_and(|(c, _)| *c <= lim.battery_pct),
            false,
            Alert { summary: "Bateria baixa 🪫".into(), body: format!("{:.0}% de bateria. Ligue o carregador.", bat.as_ref().map(|b| b.0).unwrap_or(0.0)) },
        );
        let full_disk = check(
            "disk",
            disk_pct.is_some_and(|d| d >= lim.disk_pct),
            false,
            Alert { summary: "Disco quase cheio".into(), body: format!("{:.0}% do disco em uso.", disk_pct.unwrap_or(0.0)) },
        );
        let alert = if hot { "temp" } else if full_mem { "mem" } else if low_bat { "battery" } else if full_disk { "disk" } else { "" };

        s.snapshot = json!({
            "cpu": cpu_pct.map(|c| c.round()),
            "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            "mem_total": mem.map(|m| m.0), "mem_used": mem.map(|(t, a)| t - a.min(t)), "mem_pct": mem_pct.map(|m| m.round()),
            "temp": temp.map(|t| t.round()),
            "battery": bat.as_ref().map(|b| b.0), "battery_status": bat.as_ref().map(|b| b.1.clone()),
            "disk_total": disk.map(|d| d.0), "disk_free": disk.map(|d| d.1), "disk_pct": disk_pct.map(|d| d.round()),
            "top": top,
            "alert": alert,
            "limits": { "temp_c": lim.temp_c, "mem_pct": lim.mem_pct, "battery_pct": lim.battery_pct, "disk_pct": lim.disk_pct },
        });
        alerts
    }

    pub fn snapshot_json(&self) -> String {
        let s = self.state.lock().unwrap();
        let mut v = s.snapshot.clone();
        if v.is_object() {
            v["sinks"] = s.sinks.clone();
        }
        v.to_string()
    }

    /// Troca a saída de áudio padrão e move o que está tocando para ela.
    pub fn set_sink(&self, name: &str) {
        let ok = !name.is_empty() && name.len() < 200 && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c));
        if !ok {
            return;
        }
        let name = name.to_string();
        let me = self.clone();
        std::thread::spawn(move || {
            let _ = Command::new("pactl").args(["set-default-sink", &name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            if let Ok(out) = Command::new("pactl").args(["list", "short", "sink-inputs"]).output() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    if let Some(id) = line.split_whitespace().next().filter(|i| i.bytes().all(|b| b.is_ascii_digit())) {
                        let _ = Command::new("pactl").args(["move-sink-input", id, &name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
                    }
                }
            }
            let sinks = sinks();
            me.state.lock().unwrap().sinks = sinks;
        });
    }
}

/// Saídas de áudio: `[{ name, label, default }]`.
fn sinks() -> Value {
    let default = Command::new("pactl")
        .arg("get-default-sink")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let Ok(out) = Command::new("pactl").env("LC_ALL", "C").args(["list", "sinks"]).output() else { return Value::Array(vec![]) };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut list = Vec::new();
    let mut name: Option<String> = None;
    for line in text.lines() {
        let l = line.trim();
        if let Some(n) = l.strip_prefix("Name: ") {
            name = Some(n.to_string());
        } else if let Some(d) = l.strip_prefix("Description: ") {
            if let Some(n) = name.take() {
                list.push(json!({ "name": n, "label": d, "default": n == default }));
            }
        }
    }
    Value::Array(list)
}

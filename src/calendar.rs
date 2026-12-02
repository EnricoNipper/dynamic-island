//! Agenda do Google Calendar pelo "endereço secreto no formato iCal".
//!
//! O endereço vem de `ISLAND_CALENDAR_ICS` (`.env`, veja env.rs; vários separados por
//! espaço) ou do config.json:
//! `{ "calendar_ics": "https://calendar.google.com/calendar/ical/.../basic.ics" }`
//! (também aceita uma lista de endereços). Não precisa de OAuth nem de app no Google
//! Cloud. A ilha baixa o arquivo a cada 5 minutos e expande os eventos recorrentes.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rrule::{RRuleSet, Tz};
use serde::{Deserialize, Serialize};

const REFRESH: Duration = Duration::from_secs(5 * 60);
const MAX_ICS: u64 = 50 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Config {
    calendar_ics: Option<OneOrMany>,
}

pub fn config_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("dynamic-island/config.json")
}

fn calendar_urls() -> Vec<String> {
    // ISLAND_CALENDAR_ICS (um ou mais endereços, separados por espaço ou vírgula) vale mais que o config.json
    if let Some(v) = crate::env::var("ISLAND_CALENDAR_ICS") {
        return v.split([' ', ',', '\n']).map(str::trim).filter(|u| u.starts_with("https://")).map(String::from).collect();
    }
    let Ok(text) = std::fs::read_to_string(config_path()) else { return Vec::new() };
    match serde_json::from_str::<Config>(&text) {
        Ok(Config { calendar_ics: Some(OneOrMany::One(u)) }) => vec![u],
        Ok(Config { calendar_ics: Some(OneOrMany::Many(v)) }) => v,
        Ok(_) => Vec::new(),
        Err(e) => {
            eprintln!("dynamic-island: config.json inválido: {e}");
            Vec::new()
        }
    }
    .into_iter()
    .filter(|u| u.starts_with("https://"))
    .collect()
}

#[derive(Serialize, Clone)]
pub struct Event {
    /// Início e fim em milissegundos desde a época (UTC).
    pub start: i64,
    pub end: i64,
    pub title: String,
    pub meet: Option<String>,
}

/// Uma propriedade do iCal: nome, parâmetros (`;TZID=...`) e valor.
struct Prop {
    name: String,
    params: String,
    value: String,
}

fn unfold(ics: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in ics.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&raw[1..]);
        } else {
            lines.push(raw.to_string());
        }
    }
    lines
}

fn parse_prop(line: &str) -> Option<Prop> {
    // o valor começa no primeiro ':' fora de aspas
    let mut quoted = false;
    let idx = line.char_indices().find(|&(_, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ':' && !quoted
    })?.0;
    let (head, value) = (&line[..idx], &line[idx + 1..]);
    let (name, params) = match head.find(';') {
        Some(i) => (&head[..i], &head[i..]),
        None => (head, ""),
    };
    Some(Prop { name: name.to_ascii_uppercase(), params: params.to_string(), value: value.to_string() })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push(' '),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Converte uma data do iCal (com `TZID`, em UTC ou flutuante). Eventos de dia inteiro
/// (`VALUE=DATE`) voltam `None`: não são reuniões.
fn ical_datetime(params: &str, value: &str) -> Option<DateTime<Tz>> {
    if params.to_ascii_uppercase().contains("VALUE=DATE") && !params.to_ascii_uppercase().contains("VALUE=DATE-TIME") {
        return None;
    }
    if value.len() < 15 {
        return None;
    }
    let params = keep_tzid(params);
    let set: RRuleSet = format!("DTSTART{params}:{value}\nRDATE{params}:{value}").parse().ok()?;
    set.all(1).dates.into_iter().next()
}

/// Mantém só o parâmetro TZID (o rrule não entende os outros).
fn keep_tzid(params: &str) -> String {
    params
        .split(';')
        .filter(|p| p.to_ascii_uppercase().starts_with("TZID="))
        .map(|p| format!(";{p}"))
        .collect()
}

fn meet_link(text: &str) -> Option<String> {
    let i = text.find("https://meet.google.com/")?;
    let rest = &text[i..];
    let end = rest
        .char_indices()
        .skip("https://meet.google.com/".len())
        .find(|&(_, c)| !(c.is_ascii_alphanumeric() || c == '-'))
        .map(|(j, _)| j)
        .unwrap_or(rest.len());
    let link = &rest[..end];
    (link.len() > "https://meet.google.com/".len()).then(|| link.to_string())
}

#[derive(Default)]
struct VEvent {
    uid: String,
    summary: String,
    status: String,
    start: Option<(String, String)>,
    end: Option<(String, String)>,
    rrule: Vec<String>,
    exdate: Vec<String>,
    recurrence_id: Option<(String, String)>,
    meet: Option<String>,
    declined: bool,
}

fn parse_events(ics: &str, me: Option<&str>) -> Vec<VEvent> {
    let mut events = Vec::new();
    let mut cur: Option<VEvent> = None;
    for line in unfold(ics) {
        let Some(p) = parse_prop(&line) else { continue };
        match (p.name.as_str(), cur.as_mut()) {
            ("BEGIN", None) if p.value.eq_ignore_ascii_case("VEVENT") => cur = Some(VEvent::default()),
            ("END", Some(_)) if p.value.eq_ignore_ascii_case("VEVENT") => events.extend(cur.take()),
            ("UID", Some(e)) => e.uid = p.value,
            ("SUMMARY", Some(e)) => e.summary = unescape(&p.value),
            ("STATUS", Some(e)) => e.status = p.value.to_ascii_uppercase(),
            ("DTSTART", Some(e)) => e.start = Some((p.params, p.value)),
            ("DTEND", Some(e)) => e.end = Some((p.params, p.value)),
            ("RRULE", Some(e)) => e.rrule.push(p.value),
            ("EXDATE", Some(e)) => e.exdate.push(format!("EXDATE{}:{}", keep_tzid(&p.params), p.value)),
            ("RECURRENCE-ID", Some(e)) => e.recurrence_id = Some((p.params, p.value)),
            ("X-GOOGLE-CONFERENCE", Some(e)) => e.meet = meet_link(&p.value).or(e.meet.take()),
            ("DESCRIPTION" | "LOCATION", Some(e)) if e.meet.is_none() => e.meet = meet_link(&p.value),
            ("ATTENDEE", Some(e)) => {
                if let Some(me) = me {
                    let v = p.value.to_ascii_lowercase();
                    let params = p.params.to_ascii_uppercase();
                    if v.ends_with(&format!("mailto:{me}")) && params.contains("PARTSTAT=DECLINED") {
                        e.declined = true;
                    }
                }
            }
            _ => {}
        }
    }
    events
}

/// E-mail do dono do calendário, tirado do endereço iCal (`/calendar/ical/<email>/...`).
fn owner_email(url: &str) -> Option<String> {
    let rest = url.split("/calendar/ical/").nth(1)?;
    let raw = rest.split('/').next()?;
    Some(raw.replace("%40", "@").to_ascii_lowercase())
}

/// Eventos com horário entre `from` e `to`, já com as recorrências expandidas.
fn expand(events: Vec<VEvent>, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Event> {
    let from_tz = from.with_timezone(&Tz::UTC);
    let to_tz = to.with_timezone(&Tz::UTC);

    // Ocorrências alteradas ou canceladas de uma série: (UID, início original).
    let mut overridden: HashMap<String, HashSet<i64>> = HashMap::new();
    for e in &events {
        if let Some((params, value)) = &e.recurrence_id {
            if let Some(dt) = ical_datetime(params, value) {
                overridden.entry(e.uid.clone()).or_default().insert(dt.timestamp());
            }
        }
    }

    let mut out = Vec::new();
    for e in events {
        if e.status == "CANCELLED" || e.declined {
            continue;
        }
        let Some((sp, sv)) = &e.start else { continue };
        let Some(start) = ical_datetime(sp, sv) else { continue };
        let end = e.end.as_ref().and_then(|(p, v)| ical_datetime(p, v));
        let duration = end.map(|end| end - start).unwrap_or(chrono::Duration::hours(1));
        let title = if e.summary.is_empty() { "(sem título)".to_string() } else { e.summary.clone() };

        let starts: Vec<DateTime<Tz>> = if e.rrule.is_empty() || e.recurrence_id.is_some() {
            vec![start]
        } else {
            let tz = keep_tzid(sp);
            let mut spec = format!("DTSTART{tz}:{sv}");
            for r in &e.rrule {
                spec.push_str(&format!("\nRRULE:{r}"));
            }
            for x in &e.exdate {
                spec.push_str(&format!("\n{x}"));
            }
            match spec.parse::<RRuleSet>() {
                Ok(set) => {
                    let skip = overridden.get(&e.uid);
                    set.after(from_tz - duration)
                        .before(to_tz)
                        .all(200)
                        .dates
                        .into_iter()
                        .filter(|d| !skip.is_some_and(|s| s.contains(&d.timestamp())))
                        .collect()
                }
                Err(err) => {
                    eprintln!("dynamic-island: recorrência ignorada em \"{title}\": {err}");
                    continue;
                }
            }
        };

        for s in starts {
            let end = s + duration;
            if end.with_timezone(&Utc) <= from || s.with_timezone(&Utc) >= to {
                continue;
            }
            out.push(Event {
                start: s.timestamp_millis(),
                end: end.timestamp_millis(),
                title: title.chars().take(120).collect(),
                meet: e.meet.clone(),
            });
        }
    }
    out
}

fn fetch(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let mut res = agent.get(url).call().map_err(|e| e.to_string())?;
    res.body_mut().with_config().limit(MAX_ICS).read_to_string().map_err(|e| e.to_string())
}

/// Estado da agenda em JSON para a interface, junto com os eventos.
fn agenda_json(urls: &[String], agent: &ureq::Agent) -> (String, Vec<Event>) {
    if urls.is_empty() {
        return (serde_json::json!({ "configured": false, "config": config_path() }).to_string(), Vec::new());
    }
    let now = Utc::now();
    // de hoje cedo até o fim de amanhã
    let from = now - chrono::Duration::hours(12);
    let to = now + chrono::Duration::hours(36);
    let mut all = Vec::new();
    let mut errors = Vec::new();
    for url in urls {
        match fetch(agent, url) {
            Ok(ics) => {
                let me = owner_email(url);
                all.extend(expand(parse_events(&ics, me.as_deref()), from, to));
            }
            Err(e) => errors.push(e),
        }
    }
    all.sort_by_key(|e| e.start);
    all.dedup_by(|a, b| a.start == b.start && a.title == b.title);
    (serde_json::json!({ "configured": true, "events": all, "error": errors.first() }).to_string(), all)
}

/// Lembretes antes de cada reunião, em minutos.
const REMIND_AT: [i64; 2] = [10, 5];

/// Lembrete para a interface e para a notificação do sistema.
#[derive(Serialize)]
pub struct Reminder {
    pub title: String,
    pub start: i64,
    pub minutes: i64,
    pub meet: Option<String>,
}

/// Reuniões que chegaram a 10 ou 5 minutos do início desde a última checagem. Se a
/// ilha abrir já dentro dos 5 minutos, avisa uma vez só. Pula a reunião em cuja call
/// você já está.
fn due_reminders(
    events: &[Event],
    sent: &mut HashSet<(i64, String, i64)>,
    in_call: Option<&str>,
) -> Vec<Reminder> {
    let now = Utc::now().timestamp_millis();
    let mut out = Vec::new();
    for e in events {
        let left = e.start - now;
        if left <= 0 {
            continue;
        }
        let already_in = matches!((in_call, &e.meet), (Some(code), Some(link)) if link.contains(code));
        let due: Vec<i64> = REMIND_AT
            .iter()
            .copied()
            .filter(|&t| left <= t * 60_000 && !sent.contains(&(e.start, e.title.clone(), t)))
            .collect();
        if due.is_empty() {
            continue;
        }
        for t in &due {
            sent.insert((e.start, e.title.clone(), *t));
        }
        if !already_in {
            out.push(Reminder {
                title: e.title.clone(),
                start: e.start,
                minutes: (left + 59_999) / 60_000,
                meet: e.meet.clone(),
            });
        }
    }
    // esquece lembretes de reuniões que já passaram
    sent.retain(|(start, _, _)| *start > now - 3_600_000);
    out
}

/// Atualiza a agenda em segundo plano e chama `send` com o JSON. Reenvia o último
/// resultado a cada 15 s para ilhas que acabaram de abrir (monitor novo). Nas mesmas
/// checagens chama `remind` com cada lembrete de 10 e 5 minutos; `in_call` informa o
/// código da call do Meet em que você está, se houver.
pub fn spawn(
    send: impl Fn(String) + Send + 'static,
    remind: impl Fn(Reminder) + Send + 'static,
    in_call: impl Fn() -> Option<String> + Send + 'static,
) {
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        let mut last = String::new();
        let mut events: Vec<Event> = Vec::new();
        let mut sent = HashSet::new();
        let mut fetched_at: Option<std::time::Instant> = None;
        loop {
            if fetched_at.is_none_or(|t| t.elapsed() >= REFRESH) {
                let (json, evs) = agenda_json(&calendar_urls(), &agent);
                // mantém os eventos anteriores se o download falhou
                if !evs.is_empty() || !json.contains("\"error\":\"") {
                    events = evs;
                }
                last = json;
                fetched_at = Some(std::time::Instant::now());
            }
            send(last.clone());
            for r in due_reminders(&events, &mut sent, in_call().as_deref()) {
                remind(r);
            }
            std::thread::sleep(Duration::from_secs(15));
        }
    });
}


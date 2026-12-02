//! O que acontece na área de trabalho, por uma conexão Wayland própria (numa thread):
//!
//! - **Tela cheia**: com `zcosmic_toplevel_info_v1` (COSMIC) sobre
//!   `ext_foreign_toplevel_list_v1`, sabemos o estado de cada janela e em que monitor
//!   ela está. Um monitor está "em tela cheia" quando a janela ativa nele (ou a última
//!   que esteve ativa) está em tela cheia e não minimizada. A ilha desse monitor some.
//! - **Inatividade**: `ext_idle_notifier_v1` avisa quando você fica `idle_ms` sem mexer
//!   no teclado e no mouse (e quando volta). Vídeos tocando seguram o aviso.
//!
//! Se o compositor não tiver os protocolos, a thread só registra no log e termina.

use std::collections::{HashMap, HashSet};

use cosmic_protocols::toplevel_info::v1::client::{
    zcosmic_toplevel_handle_v1 as cosmic_handle, zcosmic_toplevel_info_v1 as cosmic_info,
};
use wayland_client::backend::ObjectId;
use wayland_client::protocol::{wl_output, wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as ext_handle, ext_foreign_toplevel_list_v1 as ext_list,
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1 as idle_notification, ext_idle_notifier_v1 as idle_notifier,
};

/// Monitor do Wayland, para achar o `gdk::Monitor` correspondente.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub x: i32,
    pub y: i32,
    pub model: String,
}

pub enum Event {
    /// Monitores com uma janela em tela cheia na frente.
    Fullscreen(Vec<Output>),
    /// `true` quando você parou de mexer no PC; `false` quando voltou.
    Idle(bool),
}

const STATE_MINIMIZED: u32 = 1;
const STATE_ACTIVATED: u32 = 2;
const STATE_FULLSCREEN: u32 = 3;

#[derive(Default)]
struct Window {
    states: Vec<u32>,
    outputs: HashSet<ObjectId>,
}

struct State {
    send: Box<dyn Fn(Event) + Send>,
    idle_ms: u32,
    outputs: HashMap<ObjectId, Output>,
    /// nome do global no registro -> monitor (para saber qual saiu)
    output_names: HashMap<u32, ObjectId>,
    info: Option<cosmic_info::ZcosmicToplevelInfoV1>,
    seat: Option<wl_seat::WlSeat>,
    notifier: Option<idle_notifier::ExtIdleNotifierV1>,
    /// janela do COSMIC -> estado
    windows: HashMap<ObjectId, Window>,
    /// janela do ext_foreign_toplevel_list -> janela do COSMIC
    cosmic_of: HashMap<ObjectId, cosmic_handle::ZcosmicToplevelHandleV1>,
    /// monitor -> última janela ativa nele
    last_active: HashMap<ObjectId, ObjectId>,
    sent: Option<Vec<Output>>,
}

impl State {
    fn fullscreen_outputs(&self) -> Vec<Output> {
        let mut list: Vec<Output> = self
            .outputs
            .iter()
            .filter(|(oid, _)| {
                self.last_active.get(*oid).and_then(|w| self.windows.get(w)).is_some_and(|w| {
                    w.states.contains(&STATE_FULLSCREEN) && !w.states.contains(&STATE_MINIMIZED)
                })
            })
            .map(|(_, o)| o.clone())
            .collect();
        list.sort_by_key(|o| (o.x, o.y));
        list
    }

    fn publish(&mut self) {
        let now = self.fullscreen_outputs();
        if self.sent.as_ref() != Some(&now) {
            (self.send)(Event::Fullscreen(now.clone()));
            self.sent = Some(now);
        }
    }

    fn forget_window(&mut self, id: &ObjectId) {
        self.windows.remove(id);
        self.last_active.retain(|_, w| w != id);
    }
}

pub fn spawn(idle_ms: u32, send: impl Fn(Event) + Send + 'static) {
    std::thread::spawn(move || {
        if let Err(e) = run(idle_ms, Box::new(send)) {
            eprintln!("dynamic-island: Wayland (tela cheia e inatividade) desligado: {e}");
        }
    });
}

fn run(idle_ms: u32, send: Box<dyn Fn(Event) + Send>) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut st = State {
        send,
        idle_ms,
        outputs: HashMap::new(),
        output_names: HashMap::new(),
        info: None,
        seat: None,
        notifier: None,
        windows: HashMap::new(),
        cosmic_of: HashMap::new(),
        last_active: HashMap::new(),
        sent: None,
    };
    queue.roundtrip(&mut st).map_err(|e| e.to_string())?;
    if st.info.is_none() {
        eprintln!("dynamic-island: compositor sem zcosmic_toplevel_info_v1; a ilha não some em tela cheia");
    }
    match (&st.notifier, &st.seat) {
        (Some(n), Some(seat)) => {
            n.get_idle_notification(st.idle_ms, seat, &qh, ());
        }
        _ => eprintln!("dynamic-island: compositor sem ext_idle_notifier_v1; sem aviso de inatividade"),
    }
    loop {
        queue.blocking_dispatch(&mut st).map_err(|e| e.to_string())?;
        st.publish();
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(st: &mut State, reg: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<State>) {
        match e {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_output" => {
                    let o: wl_output::WlOutput = reg.bind(name, version.min(4), qh, name);
                    st.outputs.insert(o.id(), Output { x: 0, y: 0, model: String::new() });
                    st.output_names.insert(name, o.id());
                }
                "ext_foreign_toplevel_list_v1" => {
                    reg.bind::<ext_list::ExtForeignToplevelListV1, _, _>(name, 1, qh, ());
                }
                // v2+: as janelas vêm do ext_foreign_toplevel_list (get_cosmic_toplevel)
                "zcosmic_toplevel_info_v1" if version >= 2 => st.info = Some(reg.bind(name, version.min(3), qh, ())),
                "wl_seat" if st.seat.is_none() => st.seat = Some(reg.bind(name, 1, qh, ())),
                "ext_idle_notifier_v1" => st.notifier = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                // monitor desconectado
                if let Some(id) = st.output_names.remove(&name) {
                    st.outputs.remove(&id);
                    st.last_active.remove(&id);
                    for w in st.windows.values_mut() {
                        w.outputs.remove(&id);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(st: &mut State, o: &wl_output::WlOutput, e: wl_output::Event, _: &u32, _: &Connection, _: &QueueHandle<State>) {
        let out = st.outputs.entry(o.id()).or_insert(Output { x: 0, y: 0, model: String::new() });
        if let wl_output::Event::Geometry { x, y, model, .. } = e {
            out.x = x;
            out.y = y;
            out.model = model;
        }
    }
}

impl Dispatch<ext_list::ExtForeignToplevelListV1, ()> for State {
    fn event(st: &mut State, _: &ext_list::ExtForeignToplevelListV1, e: ext_list::Event, _: &(), _: &Connection, qh: &QueueHandle<State>) {
        if let ext_list::Event::Toplevel { toplevel } = e {
            if let Some(info) = &st.info {
                let c = info.get_cosmic_toplevel(&toplevel, qh, ());
                st.windows.insert(c.id(), Window::default());
                st.cosmic_of.insert(toplevel.id(), c);
            }
        }
    }
    event_created_child!(State, ext_list::ExtForeignToplevelListV1, [
        ext_list::EVT_TOPLEVEL_OPCODE => (ext_handle::ExtForeignToplevelHandleV1, ())
    ]);
}

impl Dispatch<ext_handle::ExtForeignToplevelHandleV1, ()> for State {
    fn event(st: &mut State, h: &ext_handle::ExtForeignToplevelHandleV1, e: ext_handle::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let ext_handle::Event::Closed = e {
            if let Some(c) = st.cosmic_of.remove(&h.id()) {
                st.forget_window(&c.id());
                c.destroy();
            }
            h.destroy();
        }
    }
}

impl Dispatch<cosmic_info::ZcosmicToplevelInfoV1, ()> for State {
    fn event(_: &mut State, _: &cosmic_info::ZcosmicToplevelInfoV1, _: cosmic_info::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
    event_created_child!(State, cosmic_info::ZcosmicToplevelInfoV1, [
        cosmic_info::EVT_TOPLEVEL_OPCODE => (cosmic_handle::ZcosmicToplevelHandleV1, ())
    ]);
}

impl Dispatch<cosmic_handle::ZcosmicToplevelHandleV1, ()> for State {
    fn event(st: &mut State, h: &cosmic_handle::ZcosmicToplevelHandleV1, e: cosmic_handle::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        let id = h.id();
        let w = st.windows.entry(id.clone()).or_default();
        match e {
            cosmic_handle::Event::State { state } => {
                w.states = state.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect();
                if w.states.contains(&STATE_ACTIVATED) {
                    for o in w.outputs.clone() {
                        st.last_active.insert(o, id.clone());
                    }
                }
            }
            cosmic_handle::Event::OutputEnter { output } => {
                w.outputs.insert(output.id());
                if w.states.contains(&STATE_ACTIVATED) {
                    st.last_active.insert(output.id(), id);
                }
            }
            cosmic_handle::Event::OutputLeave { output } => {
                w.outputs.remove(&output.id());
                if st.last_active.get(&output.id()) == Some(&id) {
                    st.last_active.remove(&output.id());
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(_: &mut State, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<idle_notifier::ExtIdleNotifierV1, ()> for State {
    fn event(_: &mut State, _: &idle_notifier::ExtIdleNotifierV1, _: idle_notifier::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<idle_notification::ExtIdleNotificationV1, ()> for State {
    fn event(st: &mut State, _: &idle_notification::ExtIdleNotificationV1, e: idle_notification::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match e {
            idle_notification::Event::Idled => (st.send)(Event::Idle(true)),
            idle_notification::Event::Resumed => (st.send)(Event::Idle(false)),
            _ => {}
        }
    }
}

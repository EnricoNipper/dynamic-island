"use strict";

/* ---------- ponte com o Rust ---------- */

function send(msg) {
  if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(JSON.stringify(msg));
}
window.addEventListener("error", (e) => send({ t: "log", msg: `${e.message} (${e.filename}:${e.lineno})` }));

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const lerp = (a, b, t) => a + (b - a) * t;

/* ---------- geometria ---------- */

const OPEN = { w: 640, h: 316, top: 6, radius: 30 };
function closedGeom() {
  // Com o Focus rodando, a cápsula alarga para mostrar o tempo.
  // Com o Focus rodando ou numa call do Meet, a cápsula alarga para mostrar o tempo.
  let w = 150;
  if (focus.running) w += 46;
  if (meetState.phase === "call") w += 84;
  if (upcoming) w += 200;
  if (totalUnread() > 0) w += 44;
  if (water.due) w += 64;
  if (ghTotal() > 0) w += 44;
  const x = closedExtras();
  if (x.claude) w += x.claude === "waiting" ? 120 : 84;
  if (x.timer) w += 128;
  if (x.task) w += 168;
  if (x.brk) w += 74;
  if (x.pc) w += 72;
  return { w, h: 32, top: 0, radius: 16 };
}

/* ---------- mola (resposta e amortecimento, como no iOS) ---------- */

class Spring {
  constructor(value) { this.value = value; this.target = value; this.vel = 0; }
  step(dt, response, damping) {
    const k = (2 * Math.PI / response) ** 2;
    const c = (4 * Math.PI * damping) / response;
    const n = Math.max(1, Math.ceil(dt / 0.004));
    const h = dt / n;
    for (let i = 0; i < n; i++) {
      const a = -k * (this.value - this.target) - c * this.vel;
      this.vel += a * h;
      this.value += this.vel * h;
    }
  }
  get settled() { return Math.abs(this.value - this.target) < 0.001 && Math.abs(this.vel) < 0.01; }
  snap() { this.value = this.target; this.vel = 0; }
}

/* ---------- estado ---------- */

const island = $("#island");
const openLayer = $(".open-layer");
const closedLayer = $(".closed-layer");

const progress = new Spring(0); // 0 = fechada, 1 = aberta
let isOpen = false;
let pinned = false; // aberta por clique: não fecha ao tirar o mouse

const TABS = [
  { id: "home", label: "HOME", tip: "Início", color: null,
    icon: '<path d="M3 8.5 10 3l7 5.5V17H3z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>' },
  { id: "claude", label: "CLAUDE", tip: "Claude", color: [217, 119, 87],
    icon: '<g stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><path d="M10 2.5v15M2.5 10h15M4.7 4.7l10.6 10.6M15.3 4.7 4.7 15.3"/></g>' },
  { id: "music", label: "MÚSICA", tip: "Música", color: [74, 112, 210],
    icon: '<path d="M7 15.5V4.5l9-2v11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><circle cx="5" cy="15.5" r="2" fill="currentColor"/><circle cx="14" cy="13.5" r="2" fill="currentColor"/>' },
  { id: "meet", label: "MEET", tip: "Meet e agenda", color: [36, 168, 112],
    icon: '<rect x="2.5" y="5.5" width="10" height="9" rx="2" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M12.5 9 17.5 6v8l-5-3" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>' },
  { id: "tasks", label: "TAREFAS", tip: "Tarefas e lembretes", color: [150, 190, 60],
    icon: '<path d="M3 5.5 4.6 7 7.5 4M3 12.5 4.6 14l2.9-3M10 5.5h7M10 12.5h7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>' },
  { id: "chat", label: "CHAT", tip: "Google Chat", color: [0, 150, 136],
    icon: '<path d="M3.5 4.5h13v9h-7l-4 3v-3h-2z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>' },
  { id: "slack", label: "SLACK", tip: "Slack", color: [224, 30, 90],
    icon: '<g fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M7.5 3v8M12.5 9v8M3 12.5h8M9 7.5h8"/></g>' },
  { id: "github", label: "GITHUB", tip: "GitHub (Gmail)", color: [130, 90, 230],
    icon: '<path d="M10 2.2a7.8 7.8 0 0 0-2.47 15.2c.39.07.53-.17.53-.38v-1.3c-2.17.47-2.63-1.05-2.63-1.05-.35-.9-.87-1.14-.87-1.14-.71-.49.05-.48.05-.48.79.06 1.2.81 1.2.81.7 1.2 1.83.85 2.27.65.07-.5.27-.85.5-1.05-1.74-.2-3.56-.87-3.56-3.86 0-.85.3-1.55.81-2.1-.08-.2-.35-.99.08-2.07 0 0 .66-.21 2.15.8a7.4 7.4 0 0 1 3.9 0c1.5-1.01 2.15-.8 2.15-.8.43 1.08.16 1.87.08 2.07.5.55.8 1.25.8 2.1 0 3-1.83 3.66-3.57 3.85.28.24.53.72.53 1.45v2.15c0 .21.14.46.54.38A7.8 7.8 0 0 0 10 2.2z" fill="none" stroke="currentColor" stroke-width="1.3"/>' },
  { id: "water", label: "ÁGUA", tip: "Água", color: [56, 150, 255],
    icon: '<path d="M10 2.5S4.5 8.6 4.5 12.2a5.5 5.5 0 0 0 11 0C15.5 8.6 10 2.5 10 2.5z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>' },
  { id: "notes", label: "NOTAS", tip: "Copiados e notas", color: [210, 170, 80],
    icon: '<rect x="4" y="3.5" width="12" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M7.5 3.5V2.5h5v1M7 8h6M7 11h6M7 14h3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>' },
  { id: "focus", label: "FOCUS", tip: "Focus e timers", color: [124, 92, 255],
    icon: '<circle cx="10" cy="11" r="6.5" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M10 7.5V11l2.2 1.6M8 2.5h4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>' },
  { id: "pc", label: "PC", tip: "Como está o PC", color: [110, 160, 200],
    icon: '<rect x="2.5" y="3.5" width="15" height="10" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M7 17h6M10 13.5V17M5.5 10.5l2.5-3 2 2 3.5-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>' },
];
const QUIET = [120, 110, 100];
let tab = "home";

/* ---------- vidro que muda de cor ---------- */

const glass = { rgb: [...QUIET], target: QUIET, glow: 0.45 };

const tabColor = (id) => TABS.find((x) => x.id === id).color;
const SOON = [255, 170, 50]; // âmbar: reunião em até 10 min
function glassTarget() {
  if (!isOpen && claudeTop() && claudeTop().status === "waiting") return tabColor("claude");
  if (upcoming && (!isOpen || tab === "home" || tab === "meet")) return SOON;
  if (water.due && (!isOpen || tab === "home" || tab === "water")) return tabColor("water");
  const t = TABS.find((x) => x.id === tab);
  if (t && t.color) return t.color;
  if (meetState.phase === "call") return tabColor("meet");
  if (focus.running) return tabColor("focus");
  return QUIET;
}

function stepGlass(dt) {
  glass.target = glassTarget();
  // aproximação exponencial: mesmo ritmo em 60 Hz ou 144 Hz
  const k = 1 - Math.pow(0.94, (dt * 1000) / 16.7);
  glass.rgb = glass.rgb.map((v, i) => v + (glass.target[i] - v) * k);
  const glowTarget = glass.target === QUIET ? 0.45 : 1;
  glass.glow += (glowTarget - glass.glow) * k;
  const s = island.style;
  s.setProperty("--r", glass.rgb[0].toFixed(1));
  s.setProperty("--g", glass.rgb[1].toFixed(1));
  s.setProperty("--b", glass.rgb[2].toFixed(1));
  s.setProperty("--glow", glass.glow.toFixed(3));
  const diff = glass.rgb.reduce((m, v, i) => Math.max(m, Math.abs(v - glass.target[i])), 0);
  return diff < 0.5 && Math.abs(glass.glow - glowTarget) < 0.005;
}

/* ---------- desenho da ilha ---------- */

function layout() {
  const p = progress.value;
  const c = closedGeom();
  const w = lerp(c.w, OPEN.w, p);
  const h = lerp(c.h, OPEN.h, p);
  const top = lerp(c.top, OPEN.top, clamp(p, 0, 1));
  const radius = lerp(c.radius, OPEN.radius, clamp(p, 0, 1));
  // fechada: colada no topo (cantos de cima retos); aberta: todos os cantos redondos
  const topRadius = lerp(0, OPEN.radius, clamp(p, 0, 1));
  const left = (window.innerWidth - w) / 2;

  const s = island.style;
  s.left = `${left}px`;
  s.top = `${top}px`;
  s.width = `${w}px`;
  s.height = `${h}px`;
  s.borderRadius = `${topRadius}px ${topRadius}px ${radius}px ${radius}px`;

  const content = clamp((p - 0.45) / 0.55, 0, 1);
  openLayer.style.opacity = content.toFixed(3);
  openLayer.style.transform = `translateX(-50%) scale(${lerp(0.94, 1, content)})`;
  closedLayer.style.opacity = clamp(1 - p * 3, 0, 1).toFixed(3);
  return { left, top, w, h };
}

function sendHit() {
  const g = isOpen ? OPEN : closedGeom();
  send({ t: "hit", x: (window.innerWidth - g.w) / 2, y: g.top, w: g.w, h: g.h });
}

/* ---------- laço de animação (só roda enquanto algo se move) ---------- */

let rafId = 0;
let lastT = 0;
function kick() {
  if (!rafId) { lastT = performance.now(); rafId = requestAnimationFrame(frame); }
}
function frame(now) {
  const dt = clamp((now - lastT) / 1000, 0, 0.05);
  lastT = now;
  // abrir: mola com um pouco de elástico; fechar: sem passar do ponto
  if (isOpen) progress.step(dt, 0.42, 0.8);
  else progress.step(dt, 0.36, 1.0);
  if (progress.settled) progress.snap();
  layout();
  const glassDone = stepGlass(dt);
  if (progress.settled && glassDone) { rafId = 0; return; }
  rafId = requestAnimationFrame(frame);
}

function setOpen(open) {
  if (open === isOpen) return;
  isOpen = open;
  progress.target = open ? 1 : 0;
  island.classList.toggle("is-open", open);
  island.classList.toggle("is-closed", !open);
  if (!open) {
    pinned = false;
    hideTip();
    if (document.activeElement) document.activeElement.blur();
    $(".apps-pop").hidden = true;
    $(".apps-btn").classList.remove("on");
    $(".dev-pop").hidden = true;
  } else {
    onTabShown(tab);
  }
  syncKeyboard();
  sendHit();
  kick();
}

/* ---------- abrir ao passar o mouse ---------- */

let openTimer = 0;
let closeTimer = 0;
// Quando chega notificação a cápsula muda de largura e o ponteiro entra/sai dela sozinho.
// Durante esse tempo o hover não abre a ilha (o clique continua funcionando).
let hoverLockUntil = 0;
const lockHover = () => { hoverLockUntil = Date.now() + 1500; clearTimeout(openTimer); };
island.addEventListener("pointerenter", () => {
  clearTimeout(closeTimer);
  if (!isOpen) openTimer = setTimeout(() => { if (Date.now() >= hoverLockUntil) setOpen(true); }, 160);
});
island.addEventListener("pointerleave", () => {
  clearTimeout(openTimer);
  if (isOpen && !pinned) closeTimer = setTimeout(() => setOpen(false), 420);
});
island.addEventListener("click", () => {
  if (!isOpen) {
    clearTimeout(openTimer);
    if (upcoming) selectTab("meet");
    pinned = true;
    setOpen(true);
  }
});
$(".head-more").addEventListener("click", (e) => { e.stopPropagation(); pinned = false; setOpen(false); });

/* ---------- abas ---------- */

const tabList = $(".tab-list");
for (const t of TABS) {
  const b = document.createElement("button");
  b.className = "tab";
  b.dataset.tab = t.id;
  b.dataset.tip = t.tip;
  b.innerHTML = `<svg viewBox="0 0 20 20" aria-hidden="true">${t.icon}</svg><span>${t.label}</span>`;
  b.addEventListener("click", (e) => { e.stopPropagation(); selectTab(t.id); });
  tabList.appendChild(b);
}

function selectTab(id) {
  if (!TABS.some((t) => t.id === id)) id = "home";
  tab = id;
  syncKeyboard();
  for (const b of $$(".tab")) b.classList.toggle("active", b.dataset.tab === id);
  for (const p of $$(".page")) p.classList.toggle("active", p.dataset.page === id);
  onTabShown(id);
  kick();
}
for (const el of $$("[data-goto]")) {
  el.addEventListener("click", (e) => { e.stopPropagation(); selectTab(el.dataset.goto); });
}

/* tooltip com o nome da aba */
const tip = $(".tooltip");
function hideTip() { tip.hidden = true; }
for (const el of $$("[data-tip]")) {
  el.addEventListener("pointerenter", () => {
    if (el.classList.contains("active")) return;
    const r = el.getBoundingClientRect();
    const base = openLayer.getBoundingClientRect();
    tip.textContent = el.dataset.tip;
    tip.style.left = `${r.left - base.left + r.width / 2}px`;
    tip.style.top = `${r.top - base.top - 24}px`;
    tip.hidden = false;
  });
  el.addEventListener("pointerleave", hideTip);
}

/* ---------- relógio ---------- */

const dateFmt = new Intl.DateTimeFormat("pt-BR", { weekday: "short", day: "2-digit", month: "short" });
const timeFmt = new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit" });
function tickClock() {
  const now = new Date();
  const parts = dateFmt.formatToParts(now);
  const get = (type) => (parts.find((p) => p.type === type) || {}).value || "";
  const date = `${get("weekday")} ${get("day")} ${get("month")}`.replace(/\./g, "").toUpperCase();
  $(".head-date").textContent = date;
  $(".head-time").textContent = timeFmt.format(now);
}

/* ---------- Focus (Pomodoro) ---------- */

const focus = {
  minutes: 25,
  running: false,
  endsAt: 0, // ms, enquanto roda
  left: 25 * 60 * 1000, // ms restantes (vale também em pausa)
  done: false,
};

function fmtMs(ms) {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function focusLeft() {
  return focus.running ? Math.max(0, focus.endsAt - Date.now()) : focus.left;
}

function renderFocus() {
  const left = focusLeft();
  const label = fmtMs(left);
  for (const el of $$(".focus-time")) el.textContent = label;

  const fresh = !focus.running && left === focus.minutes * 60000;
  const status = focus.done ? "Concluído" : focus.running ? "Focando" : fresh ? "Pronto" : "Pausado";
  void status;

  const start = $(".focus-start");
  start.textContent = focus.running ? "Pausar" : fresh || focus.done ? "Iniciar" : "Continuar";
  $(".focus-reset").hidden = fresh && !focus.done;

  const ends = new Date(Date.now() + left);
  $(".focus-ends").textContent = focus.done
    ? "Bom trabalho. Hora de uma pausa."
    : `${focus.running ? "Termina" : "Terminaria"} às ${timeFmt.format(ends)}`;

  const closed = $(".closed-focus");
  closed.hidden = !focus.running;
  closed.textContent = label;

  $(".ruler").classList.toggle("locked", focus.running);
  $(".ruler-marker").style.left = `${rulerX(focus.minutes)}px`;
}

function toggleFocus() {
  if (focus.running) {
    focus.left = focusLeft();
    focus.running = false;
  } else {
    if (focus.done) { focus.left = focus.minutes * 60000; focus.done = false; }
    focus.endsAt = Date.now() + focus.left;
    focus.running = true;
  }
  renderFocus();
  if (!isOpen) sendHit();
  kick();
}

function resetFocus() {
  focus.running = false;
  focus.done = false;
  focus.left = focus.minutes * 60000;
  renderFocus();
  sendHit();
  kick();
}

function tickFocus() {
  if (focus.running && focusLeft() <= 0) {
    focus.running = false;
    focus.left = 0;
    focus.done = true;
    sendHit();
    kick();
  }
  renderFocus();
}

$(".focus-start").addEventListener("click", (e) => { e.stopPropagation(); toggleFocus(); });
$(".focus-reset").addEventListener("click", (e) => { e.stopPropagation(); resetFocus(); });

/* régua de 0 a 60 minutos */
const ruler = $(".ruler");
const RULER_PAD = 8;
function rulerWidth() { return OPEN.w - 36 - 8 - RULER_PAD * 2; }
function rulerX(min) { return RULER_PAD + (min / 60) * rulerWidth(); }
function buildRuler() {
  const ticks = $(".ruler-ticks");
  let html = "";
  for (let m = 0; m <= 60; m++) {
    const major = m % 10 === 0;
    html += `<i class="${major ? "major" : ""}" style="left:${rulerX(m)}px"></i>`;
    if (major) html += `<b style="left:${rulerX(m)}px">${m}</b>`;
  }
  ticks.innerHTML = html;
}
function setMinutesFromPointer(e) {
  if (focus.running) return;
  const r = ruler.getBoundingClientRect();
  const scale = r.width / (OPEN.w - 36 - 8); // compensa o scale() da abertura
  const x = (e.clientX - r.left) / scale - RULER_PAD;
  const min = clamp(Math.round((x / rulerWidth()) * 60), 1, 60);
  if (min !== focus.minutes) {
    focus.minutes = min;
    focus.left = min * 60000;
    focus.done = false;
    renderFocus();
  }
}
ruler.addEventListener("pointerdown", (e) => {
  e.stopPropagation();
  ruler.setPointerCapture(e.pointerId);
  setMinutesFromPointer(e);
});
ruler.addEventListener("pointermove", (e) => {
  if (ruler.hasPointerCapture(e.pointerId)) setMinutesFromPointer(e);
});

/* ---------- Música (Spotify via MPRIS) ---------- */

const media = { none: true, playing: false, length: 0, pos: 0, at: 0 };

function fmtSec(t) {
  t = Math.max(0, Math.floor(t));
  return `${Math.floor(t / 60)}:${String(t % 60).padStart(2, "0")}`;
}
function mediaPos() {
  return media.playing ? Math.min(media.length || Infinity, media.pos + (Date.now() - media.at) / 1000) : media.pos;
}
function renderMedia() {
  const none = media.none;
  for (const el of $$(".music-title")) el.textContent = none ? "Nada tocando" : media.title || "Sem título";
  for (const el of $$(".music-artist")) {
    el.textContent = none ? "Abra o Spotify para controlar por aqui." : [media.artist, media.album].filter(Boolean).join(" · ");
  }
  const img = $(".music-art img");
  if (!none && media.art) {
    if (img.getAttribute("src") !== media.art) img.src = media.art;
    img.hidden = false;
  } else {
    img.hidden = true;
  }
  $(".music-page").classList.toggle("playing", !none && media.playing);
  const pos = mediaPos();
  $(".music-pos").textContent = fmtSec(pos);
  $(".music-len").textContent = fmtSec(media.length);
  $(".music-fill").style.width = `${media.length ? clamp(pos / media.length, 0, 1) * 100 : 0}%`;
  const vol = volDrag != null ? volDrag : media.volume;
  $(".music-volume").hidden = none || vol == null;
  if (vol != null) $(".vol-fill").style.width = `${clamp(vol, 0, 1) * 100}%`;
}
window.__media = (s) => {
  Object.assign(media, s.none ? { none: true, playing: false } : { ...s, none: false, at: Date.now() });
  renderMedia();
  renderHome();
};
for (const b of $$("[data-media]")) {
  b.addEventListener("click", (e) => { e.stopPropagation(); send({ t: "media", cmd: b.dataset.media }); });
}
/* volume: arrastar na barra; manda no máximo ~10 comandos por segundo */
let volDrag = null;
let volSentAt = 0;
const volBar = $(".vol-bar");
function setVolumeFromPointer(e, final) {
  const r = volBar.getBoundingClientRect();
  volDrag = clamp((e.clientX - r.left) / r.width, 0, 1);
  if (final || Date.now() - volSentAt > 100) {
    volSentAt = Date.now();
    send({ t: "media", cmd: "volume", pos: volDrag });
  }
  renderMedia();
}
volBar.addEventListener("pointerdown", (e) => {
  e.stopPropagation();
  volBar.setPointerCapture(e.pointerId);
  setVolumeFromPointer(e);
});
volBar.addEventListener("pointermove", (e) => { if (volBar.hasPointerCapture(e.pointerId)) setVolumeFromPointer(e); });
volBar.addEventListener("pointerup", (e) => {
  if (!volBar.hasPointerCapture(e.pointerId)) return;
  setVolumeFromPointer(e, true);
  media.volume = volDrag;
  setTimeout(() => { volDrag = null; }, 1500); // espera o player confirmar
});
$(".vol-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  // mudo/volta: guarda o último volume
  if ((media.volume || 0) > 0.01) { media.lastVolume = media.volume; media.volume = 0; }
  else media.volume = media.lastVolume || 0.5;
  send({ t: "media", cmd: "volume", pos: media.volume });
  renderMedia();
});
volBar.addEventListener("wheel", (e) => {
  e.preventDefault();
  e.stopPropagation();
  media.volume = clamp((media.volume || 0) - Math.sign(e.deltaY) * 0.05, 0, 1);
  send({ t: "media", cmd: "volume", pos: media.volume });
  renderMedia();
}, { passive: false });

/* ---------- biblioteca do Spotify ---------- */

let spotify = { configured: false, connected: false, library: null };
let libOpen = false;
let libGroup = "playlists";
const LIB_GROUPS = [
  { id: "playlists", label: "Playlists" },
  { id: "tracks", label: "Curtidas" },
  { id: "albums", label: "Álbuns" },
];

function showLibrary(open) {
  libOpen = open;
  $(".lib-page").hidden = !open;
  $(".music-page").style.visibility = open ? "hidden" : "";
  $(".lib-toggle").classList.toggle("on", open);
  if (open) {
    if (spotify.connected && !spotify.library) send({ t: "spotify", cmd: "refresh" });
    renderLibrary();
  }
}

function renderLibrary() {
  if (!libOpen) return;
  const lib = spotify.library || {};
  const empty = $(".lib-empty");
  const list = $(".lib-list");
  const connect = $(".lib-connect");
  let msg = "";
  if (!spotify.configured) msg = "Coloque o Client ID do app do Spotify em ISLAND_SPOTIFY_CLIENT_ID (~/.config/dynamic-island/.env).";
  else if (spotify.connecting) msg = "Termine o login no navegador…";
  else if (!spotify.connected) msg = spotify.error || "Conecte sua conta do Spotify para ver playlists, curtidas e álbuns.";
  else if (spotify.error && !spotify.library) msg = spotify.error;
  else if (!spotify.library) msg = "Carregando a biblioteca…";
  connect.hidden = !spotify.configured || spotify.connected || spotify.connecting;
  empty.hidden = !msg;
  $(".lib-msg").textContent = msg;
  list.hidden = !!msg;

  // carrossel (mesmo estilo das abas de chat)
  const bar = $(".lib-groups");
  bar.textContent = "";
  for (const g of LIB_GROUPS) {
    const b = document.createElement("button");
    b.className = "grp" + (g.id === libGroup ? " active" : "");
    b.textContent = g.label;
    const n = (lib[g.id] || []).length;
    if (n) {
      const c = document.createElement("span");
      c.className = "grp-n";
      c.textContent = n >= 50 ? "50+" : String(n);
      b.append(c);
    }
    b.addEventListener("click", (e) => { e.stopPropagation(); libGroup = g.id; list.scrollTop = 0; renderLibrary(); });
    bar.append(b);
  }
  if (msg) return;

  const keep = list.scrollTop;
  list.textContent = "";
  const items = lib[libGroup] || [];
  if (!items.length) {
    const d = document.createElement("div");
    d.className = "lib-sub";
    d.textContent = "Nada aqui ainda.";
    list.append(d);
  }
  for (const it of items) {
    const b = document.createElement("button");
    b.className = "lib-item";
    if (media.title && it.name === media.title) b.classList.add("playing");
    let pic;
    if (it.image) {
      pic = document.createElement("img");
      pic.loading = "lazy";
      pic.src = it.image;
      pic.alt = "";
    } else {
      pic = document.createElement("div");
      pic.className = "lib-ph";
    }
    const txt = document.createElement("div");
    txt.className = "lib-txt";
    const name = document.createElement("div");
    name.className = "lib-name";
    name.textContent = it.name || "";
    const sub = document.createElement("div");
    sub.className = "lib-sub";
    sub.textContent = [it.sub, it.count != null ? `${it.count} músicas` : ""].filter(Boolean).join(" · ");
    txt.append(name, sub);
    b.append(pic, txt);
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      const context = libGroup === "tracks" && lib.user ? `spotify:user:${lib.user}:collection` : undefined;
      send({ t: "spotify", cmd: "play", uri: it.uri, context });
      showLibrary(false);
    });
    list.append(b);
  }
  list.scrollTop = keep;
}

window.__spotify = (st) => {
  const before = JSON.stringify(spotify);
  spotify = st || spotify;
  if (JSON.stringify(spotify) !== before) renderLibrary();
};

$(".lib-toggle").addEventListener("click", (e) => { e.stopPropagation(); showLibrary(!libOpen); });
$(".lib-back").addEventListener("click", (e) => { e.stopPropagation(); showLibrary(false); });
$(".lib-connect").addEventListener("click", (e) => { e.stopPropagation(); send({ t: "spotify", cmd: "connect" }); });
$(".lib-groups").addEventListener("wheel", (e) => { e.preventDefault(); e.currentTarget.scrollLeft += e.deltaY || e.deltaX; }, { passive: false });

$(".music-bar").addEventListener("pointerdown", (e) => {
  e.stopPropagation();
  if (media.none || !media.length) return;
  const r = e.currentTarget.getBoundingClientRect();
  const frac = clamp((e.clientX - r.left) / r.width, 0, 1);
  media.pos = frac * media.length; media.at = Date.now();
  send({ t: "media", cmd: "seek", pos: media.pos });
  renderMedia();
});

/* ---------- Meet (extensão do Chrome) e agenda (Google Calendar) ---------- */

let meetState = { phase: "none", extension: false };
let upcoming = null; // próxima reunião que começa em até 10 min (e você não está nela)
const SOON_MS = 10 * 60 * 1000;

let reminded = null; // último lembrete vindo do Rust (vale mesmo fora da agenda baixada)

function findUpcoming(now) {
  const code = meetState.phase === "call" ? meetState.code : null;
  const events = [...((agenda && agenda.events) || [])];
  if (reminded) events.push(reminded);
  events.sort((a, b) => a.start - b.start);
  return events.find((e) => {
    const left = e.start - now;
    const inIt = code && e.meet && e.meet.includes(code);
    return left > 0 && left <= SOON_MS && !inIt;
  }) || null;
}

function tickUpcoming() {
  const now = Date.now();
  const next = findUpcoming(now);
  const changed = (next && next.start + next.title) !== (upcoming && upcoming.start + upcoming.title);
  upcoming = next;
  const el = $(".closed-remind");
  el.hidden = !upcoming;
  if (upcoming) {
    const mins = Math.max(1, Math.ceil((upcoming.start - now) / 60000));
    $(".closed-remind-text").textContent = `${upcoming.title} · ${mins} min`;
  }
  if (changed) {
    renderAgenda();
    if (!isOpen) sendHit();
    kick();
  }
}

// Notificação vinda do Rust (10 e 5 min antes): reavalia na hora.
window.__remind = (r) => {
  if (r && r.start) reminded = { title: r.title, start: r.start, end: r.start + 3600000, meet: r.meet };
  tickUpcoming();
};
let agenda = null; // { configured, events, error, config }

function fmtDuration(ms) {
  const t = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const sec = String(t % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${String(m).padStart(2, "0")}:${sec}`;
}

function renderMeet() {
  const st = meetState;
  const inCall = st.phase === "call";
  const page = $(".meet-page");
  page.classList.toggle("in-call", inCall);
  $(".meet-phase").textContent = inCall ? "EM CALL" : st.phase === "lobby" ? "SALA DE ESPERA" : "FORA DE CALL";

  const title = $(".meet-title");
  const sub = $(".meet-sub");
  if (st.phase === "none") {
    title.textContent = "Nenhuma call";
    sub.textContent = st.extension
      ? "Entre numa reunião do Meet no Chrome."
      : "Instale a extensão do Chrome (veja o README).";
  } else {
    title.textContent = st.title || st.code || "Google Meet";
    sub.textContent = st.title && st.code ? st.code : "";
  }

  const timer = $(".meet-timer");
  timer.hidden = !inCall || !st.joined_at;
  if (inCall && st.joined_at) timer.textContent = fmtDuration(Date.now() - st.joined_at);

  const people = $(".meet-people");
  const names = (st.names || []).join(", ");
  people.hidden = !inCall || (!st.participants && !names);
  if (inCall) {
    const n = st.participants;
    people.textContent = [n ? `${n} ${n === 1 ? "pessoa" : "pessoas"}` : "", names].filter(Boolean).join(" · ");
  }

  $(".meet-controls").hidden = !inCall;
  $(".meet-open").hidden = st.phase !== "lobby";
  $('[data-meet="mic"]').classList.toggle("off", st.mic_muted === true);
  $('[data-meet="cam"]').classList.toggle("off", st.cam_off === true);

  const closed = $(".closed-meet");
  closed.hidden = !inCall;
  if (inCall) {
    $(".closed-meet-time").textContent = st.joined_at ? fmtDuration(Date.now() - st.joined_at) : "call";
    $(".closed-meet-muted").hidden = st.mic_muted !== true;
  }
}

window.__meet = (st) => {
  const wasCall = meetState.phase === "call";
  meetState = st || { phase: "none" };
  renderMeet();
  if (wasCall !== (meetState.phase === "call")) {
    renderAgenda();
    if (!isOpen) sendHit();
    kick();
  }
};

for (const b of $$("[data-meet]")) {
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    const cmd = b.dataset.meet;
    // resposta imediata; o próximo estado da extensão confirma
    if (cmd === "mic") meetState.mic_muted = !meetState.mic_muted;
    if (cmd === "cam") meetState.cam_off = !meetState.cam_off;
    renderMeet();
    send({ t: "meet", cmd });
  });
}

const hm = (ms) => timeFmt.format(new Date(ms));
function dayKey(ms) { const d = new Date(ms); return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`; }

function describeWhen(ev, now) {
  if (ev.start <= now && now < ev.end) return `Agora · até ${hm(ev.end)}`;
  const range = `${hm(ev.start)}–${hm(ev.end)}`;
  const mins = Math.round((ev.start - now) / 60000);
  if (dayKey(ev.start) !== dayKey(now)) return `Amanhã · ${range}`;
  if (mins < 60) return `${range} · em ${Math.max(1, mins)} min`;
  return range;
}

function renderAgenda() {
  const list = $(".agenda-list");
  list.textContent = "";
  const empty = (msg, code) => {
    const div = document.createElement("div");
    div.className = "ag-empty";
    div.textContent = msg;
    if (code) {
      const c = document.createElement("code");
      c.textContent = code;
      div.append(document.createElement("br"), c);
    }
    list.append(div);
  };
  const now = Date.now();
  let msg = null;
  let code;
  if (!agenda) msg = "Carregando a agenda…";
  else if (!agenda.configured) { msg = "Coloque o endereço secreto iCal do Google Agenda em ISLAND_CALENDAR_ICS, no arquivo"; code = String(agenda.config).replace(/config\.json$/, ".env"); }
  else if (agenda.error && !(agenda.events || []).length) msg = `Não consegui baixar a agenda: ${agenda.error}`;
  const evs = msg ? [] : (agenda.events || []).filter((e) => e.end > now);
  // tarefas com horário (até amanhã) entram na agenda
  const events = [...evs, ...agendaTasks(now)].sort((a, b) => a.start - b.start).slice(0, 4);
  if (!events.length) return empty(msg || "Nada mais na agenda até amanhã.", code);

  const callCode = meetState.phase === "call" ? meetState.code : null;
  for (const ev of events) {
    if (ev.task) { list.append(agendaTaskItem(ev, now)); continue; }
    const item = document.createElement("div");
    item.className = "ag-item";
    if (ev.start <= now && now < ev.end) item.classList.add("now");
    else if (ev.start - now <= SOON_MS) item.classList.add("soon");
    const main = document.createElement("div");
    main.className = "ag-main";
    const t = document.createElement("div");
    t.className = "ag-title";
    t.textContent = ev.title;
    const w = document.createElement("div");
    w.className = "ag-when mono";
    w.textContent = describeWhen(ev, now);
    main.append(t, w);
    item.append(main);
    if (ev.meet) {
      const inThis = callCode && ev.meet.includes(callCode);
      const b = document.createElement("button");
      b.className = "ag-join";
      b.textContent = inThis ? "Na call" : "Entrar";
      b.disabled = !!inThis;
      b.addEventListener("click", (e) => { e.stopPropagation(); send({ t: "open", url: ev.meet }); });
      item.append(b);
    }
    list.append(item);
  }
  if (msg) empty(msg, code);
}

window.__agenda = (a) => {
  const before = JSON.stringify(agenda);
  agenda = a;
  if (JSON.stringify(a) !== before) { renderAgenda(); tickUpcoming(); }
};

/* ---------- Google Chat e Slack ---------- */

// Teclado: a ilha só pede o teclado ao compositor quando está aberta numa aba com campo de texto.
const KEYBOARD_TABS = ["chat", "slack", "tasks", "notes", "focus"];
let keyboardOn = false;
function syncKeyboard() {
  const want = isOpen && KEYBOARD_TABS.includes(tab);
  if (want !== keyboardOn) { keyboardOn = want; send({ t: "keyboard", on: want }); }
}

const chats = {
  chat: { state: { connected: false }, openId: null, pending: [], ipc: "gchat", group: "all" },
  slack: { state: { configured: false }, openId: null, pending: [], ipc: "slack", group: "all" },
};

// Grupos do carrossel. Slack: tipo da conversa; Chat: "dm/..." ou "space/...".
const GROUPS = {
  slack: [
    { id: "all", label: "Tudo", test: () => true },
    { id: "unread", label: "Não lidas", test: (cv) => cv.unread > 0 },
    { id: "dm", label: "Diretas", test: (cv) => cv.kind === "dm" },
    { id: "channel", label: "Canais", test: (cv) => cv.kind === "channel" },
    { id: "group", label: "Grupos", test: (cv) => cv.kind === "group" },
  ],
  chat: [
    { id: "all", label: "Tudo", test: () => true },
    { id: "unread", label: "Não lidas", test: (cv) => cv.unread > 0 },
    { id: "dm", label: "Diretas", test: (cv) => String(cv.id).startsWith("dm/") },
    { id: "space", label: "Espaços", test: (cv) => String(cv.id).startsWith("space/") },
  ],
};

function renderGroups(src, root) {
  const c = chats[src];
  const convs = c.state.convs || [];
  const bar = $(".chat-groups", root);
  const scroll = bar.scrollLeft; // a lista é refeita a cada atualização: mantém a rolagem
  bar.textContent = "";
  // mostra só grupos com conversas (Tudo sempre)
  const groups = GROUPS[src].filter((g) => g.id === "all" || convs.some(g.test));
  if (!groups.some((g) => g.id === c.group)) c.group = "all";
  bar.hidden = groups.length <= 1;
  for (const g of groups) {
    const b = document.createElement("button");
    b.className = "grp" + (g.id === c.group ? " active" : "");
    b.textContent = g.label;
    const unread = convs.filter(g.test).reduce((n, cv) => n + (cv.unread || 0), 0);
    if (unread && g.id !== "unread") {
      const n = document.createElement("span");
      n.className = "grp-n";
      n.textContent = unread > 99 ? "99+" : String(unread);
      b.append(n);
    }
    b.dataset.group = g.id;
    bar.append(b);
  }
  bar.style.scrollBehavior = "auto";
  bar.scrollLeft = scroll;
  bar.style.scrollBehavior = "";
  return GROUPS[src].find((g) => g.id === c.group).test;
}

function totalUnread() {
  let n = 0;
  for (const c of Object.values(chats)) for (const cv of c.state.convs || []) n += cv.unread || 0;
  return n;
}

function hhmm(ts) {
  if (!ts) return "";
  if (/^\d+(\.\d+)?$/.test(String(ts))) return timeFmt.format(new Date(parseFloat(ts) * 1000));
  return String(ts);
}

function renderChat(src) {
  const c = chats[src];
  const st = c.state;
  const root = $(`.chat-page[data-source="${src}"]`);
  const list = $(".chat-list", root);
  const empty = $(".chat-empty", root);
  const msgsEl = $(".chat-msgs", root);
  const compose = $(".chat-compose", root);
  const head = $(".chat-head", root);

  let notice = "";
  if (src === "slack" && !st.configured) {
    notice = "Slack não configurado. Crie o app com docs/slack-app-manifest.json e coloque os tokens em ISLAND_SLACK_USER_TOKEN e ISLAND_SLACK_APP_TOKEN (~/.config/dynamic-island/.env).";
  } else if (src === "chat" && !st.connected) {
    notice = st.extension === false
      ? "Instale a extensão do Chrome (veja o README)."
      : "Abra o Google Chat no Chrome (mail.google.com, aba Chat) com a extensão atualizada.";
  }

  const inGroup = renderGroups(src, root);
  const listScroll = c.listTop === 0 ? 0 : list.scrollTop;
  c.listTop = undefined;
  list.textContent = "";
  for (const cv of (st.convs || []).filter(inGroup)) {
    const b = document.createElement("button");
    b.className = "cv";
    if (cv.unread) b.classList.add("unread");
    if (cv.id === c.openId) b.classList.add("active");
    const name = document.createElement("span");
    name.className = "cv-name";
    name.textContent = cv.name || cv.id;
    b.append(name);
    if (cv.unread) {
      const badge = document.createElement("span");
      badge.className = "cv-badge";
      badge.textContent = cv.unread > 99 ? "99+" : String(cv.unread);
      b.append(badge);
    } else {
      b.append(document.createElement("span"));
    }
    const last = document.createElement("span");
    last.className = "cv-last";
    last.textContent = cv.last
      ? [cv.me ? "Você" : cv.who, cv.last].filter(Boolean).join(": ")
      : [cv.time, String(cv.id).startsWith("space/") ? "Espaço" : String(cv.id).startsWith("dm/") ? "Mensagem direta" : ""].filter(Boolean).join(" · ");
    b.append(last);
    b.dataset.conv = cv.id;
    list.append(b);
  }

  list.scrollTop = listScroll;

  // conversa aberta: a que o usuário escolheu (Slack) ou a aberta no Chrome (Chat)
  const open = st.open && (!c.openId || st.open.id === c.openId) ? st.open : null;
  if (src === "chat" && st.open && !c.openId) c.openId = st.open.id;
  const conv = (st.convs || []).find((x) => x.id === c.openId);
  const showPane = !notice && (open || c.openId);
  head.hidden = compose.hidden = msgsEl.hidden = !showPane;
  empty.hidden = !!showPane;
  empty.textContent = notice || ((st.convs || []).length ? "Escolha uma conversa." : "Nenhuma conversa ainda.");
  if (!showPane) return;

  $(".chat-name", root).textContent = (open && open.name) || (conv && conv.name) || "";
  const atBottom = msgsEl.scrollHeight - msgsEl.scrollTop - msgsEl.clientHeight < 30;
  msgsEl.textContent = "";
  const messages = (open && open.messages) || [];
  if (!messages.length && !c.pending.length) {
    const d = document.createElement("div");
    d.className = "msg-who";
    d.textContent = open && open.loaded === false ? "Carregando…" : src === "slack" && !open ? "Carregando…" : "";
    msgsEl.append(d);
  }
  // mensagens enviadas que ainda não voltaram do Slack/Chat
  c.pending = c.pending.filter((p) => !messages.some((m) => m.me && m.text === p.text) && Date.now() - p.at < 30000);
  let prevWho = null;
  for (const m of [...messages, ...c.pending.map((p) => ({ me: true, text: p.text, pending: true }))]) {
    const row = document.createElement("div");
    row.className = "msg" + (m.me ? " me" : "") + (m.pending ? " pending" : "");
    if (!m.me && m.who !== prevWho) {
      const who = document.createElement("div");
      who.className = "msg-who";
      who.textContent = [m.who, hhmm(m.ts || m.time)].filter(Boolean).join(" · ");
      row.append(who);
    }
    prevWho = m.me ? null : m.who;
    const t = document.createElement("div");
    t.className = "msg-text";
    t.textContent = m.text;
    row.append(t);
    msgsEl.append(row);
  }
  if (atBottom || c.justSent) { msgsEl.scrollTop = msgsEl.scrollHeight; c.justSent = false; }
  $(".chat-input", root).placeholder = `Responder ${(conv && conv.name) || ""}`.trim();
}

for (const src of Object.keys(chats)) {
  const root = $(`.chat-page[data-source="${src}"]`);
  const c = chats[src];
  const input = $(".chat-input", root);
  root.addEventListener("click", (e) => e.stopPropagation());
  // Cliques por delegação nos contêineres fixos (os botões são refeitos a cada estado).
  const bar = $(".chat-groups", root);
  bar.addEventListener("pointerdown", (e) => {
    const b = e.target.closest("[data-group]");
    if (!b) return;
    e.stopPropagation();
    c.group = b.dataset.group;
    c.listTop = 0;
    renderChat(src);
    const nb = bar.querySelector(`[data-group="${c.group}"]`);
    if (nb) {
      if (nb.offsetLeft < bar.scrollLeft + 8) bar.scrollLeft = nb.offsetLeft - 8;
      else if (nb.offsetLeft + nb.offsetWidth > bar.scrollLeft + bar.clientWidth - 14)
        bar.scrollLeft = nb.offsetLeft + nb.offsetWidth - bar.clientWidth + 14;
    }
  });
  $(".chat-list", root).addEventListener("pointerdown", (e) => {
    const b = e.target.closest("[data-conv]");
    if (!b || e.button !== 0) return;
    e.stopPropagation();
    c.openId = b.dataset.conv;
    c.pending = [];
    send({ t: c.ipc, cmd: "open", id: c.openId });
    renderChat(src);
  });
  // roda do mouse rola o carrossel na horizontal
  $(".chat-groups", root).addEventListener("wheel", (e) => {
    e.preventDefault();
    e.currentTarget.scrollLeft += e.deltaY || e.deltaX;
  }, { passive: false });
  $(".chat-compose", root).addEventListener("submit", (e) => {
    e.preventDefault();
    const text = input.value.trim();
    if (!text || !c.openId) return;
    send({ t: c.ipc, cmd: "send", id: c.openId, text });
    c.pending.push({ text, at: Date.now() });
    c.justSent = true;
    input.value = "";
    renderChat(src);
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { input.blur(); pinned = false; setOpen(false); }
  });
  $(".chat-app", root).addEventListener("click", (e) => {
    e.stopPropagation();
    if (src === "slack" && c.openId) send({ t: "slack", cmd: "app", id: c.openId });
    if (src === "chat") send({ t: "gchat", cmd: "show" });
  });
}

/* huddles ("reuniões rápidas") abertos nos espaços do Google Chat, na aba MEET */
function renderHuddles() {
  const st = chats.chat.state || {};
  const open = st.open || {};
  const list = (st.convs || []).filter((cv) => cv.huddle || (open.in_huddle && open.id === cv.id));
  $(".huddles").hidden = !list.length;
  const box = $(".huddle-list");
  box.textContent = "";
  for (const cv of list) {
    const inIt = open.in_huddle && open.id === cv.id;
    const item = document.createElement("div");
    item.className = "ag-item huddle";
    const main = document.createElement("div");
    main.className = "ag-main";
    const t = document.createElement("div");
    t.className = "ag-title";
    t.textContent = cv.name || cv.id;
    const w = document.createElement("div");
    w.className = "ag-when mono";
    w.textContent = inIt ? "Você está no huddle" : "Huddle em andamento";
    main.append(t, w);
    const b = document.createElement("button");
    b.className = "ag-join" + (inIt ? " leave" : "");
    b.textContent = inIt ? "Sair" : "Entrar";
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      send({ t: "gchat", cmd: inIt ? "huddle-leave" : "huddle-join", id: cv.id });
    });
    item.append(main, b);
    box.append(item);
  }
}

function onChatState(src, st) {
  const c = chats[src];
  const before = totalUnread();
  const json = JSON.stringify(st);
  if (json === c.lastJson) return;
  c.lastJson = json;
  c.state = st || {};
  renderChat(src);
  if (src === "chat") renderHuddles();
  renderHome();
  renderUnread();
  if (totalUnread() > before) surprise();
  if ((before > 0) !== (totalUnread() > 0)) { if (!isOpen) { lockHover(); sendHit(); } kick(); }
}
window.__slack = (st) => onChatState("slack", st);
window.__gchat = (st) => onChatState("chat", st);

function renderUnread() {
  const n = totalUnread();
  $(".closed-unread").hidden = n === 0;
  $(".closed-unread-n").textContent = n > 99 ? "99+" : String(n);
}

/* ---------- Home: resumo de música, agenda, Chat e Slack ---------- */

function setTile(kind, { v, side = "", state = "" }) {
  const t = $(`.hm-tile[data-kind="${kind}"]`);
  t.classList.toggle("live", state === "live");
  t.classList.toggle("soon", state === "soon");
  t.classList.toggle("unread", state === "unread");
  $(".hm-v", t).textContent = v;
  $(".hm-side", t).textContent = side;
}

function chatTile(kind, label) {
  const st = chats[kind].state || {};
  const ok = kind === "slack" ? st.configured : st.connected;
  if (!ok) return setTile(kind, { v: "Desconectado" });
  const unread = (st.convs || []).filter((cv) => cv.unread > 0);
  const n = unread.reduce((a, cv) => a + cv.unread, 0);
  if (!n) return setTile(kind, { v: "Tudo lido" });
  const names = unread.slice(0, 2).map((cv) => cv.name).join(", ");
  setTile(kind, { v: names + (unread.length > 2 ? ` +${unread.length - 2}` : ""), side: n > 99 ? "99+" : String(n), state: "unread" });
  void label;
}

function renderHome() {
  // música
  const card = $(".hm-music");
  const none = media.none;
  card.classList.toggle("empty", none);
  card.classList.toggle("playing", !none && media.playing);
  $(".hm-track").textContent = none ? "Nada tocando" : media.title || "Sem título";
  $(".hm-artist").textContent = none ? "Abra a biblioteca na aba Música" : media.artist || "";
  const art = $(".hm-art");
  const url = !none && media.art && /^https:\/\//.test(media.art) ? media.art : "";
  if (art.dataset.url !== url) {
    art.dataset.url = url;
    art.style.backgroundImage = url ? `url("${url.replace(/"/g, "")}")` : "";
  }

  // agenda / call
  const now = Date.now();
  if (meetState.phase === "call") {
    setTile("meet", { v: meetState.title || meetState.code || "Em call", side: meetState.joined_at ? fmtDuration(now - meetState.joined_at) : "", state: "live" });
  } else {
    const next = ((agenda && agenda.events) || []).find((e) => e.end > now);
    if (!next) setTile("meet", { v: "Nada na agenda" });
    else if (next.start <= now) setTile("meet", { v: next.title, side: "agora", state: "live" });
    else {
      const mins = Math.round((next.start - now) / 60000);
      const side = mins < 60 ? `${Math.max(1, mins)} min` : dayKey(next.start) !== dayKey(now) ? "amanhã" : hm(next.start);
      setTile("meet", { v: next.title, side, state: mins <= 10 ? "soon" : "" });
    }
  }

  chatTile("chat", "Chat");
  chatTile("slack", "Slack");
}

/* ---------- GitHub (marcadores do Gmail) ---------- */

let gmail = { labels: [], connected: false };
let ghGroup = "all";
const GH_NAMES = { deploy: "Deploy", atribuicao: "Atribuição", review: "Review", mencao: "Menção" };
const ghShort = (label) => label.split("/").pop();
const ghName = (label) => GH_NAMES[ghShort(label)] || ghShort(label);
function ghTotal() {
  return (gmail.labels || []).reduce((n, l) => n + (l.count || 0), 0);
}

// "[pixforce/platapix] Fix login (#123)" -> repo e título
function ghParse(title) {
  const m = (title || "").match(/^\[([^\]]+)\]\s*(.*)$/);
  return m ? { repo: m[1], text: m[2] } : { repo: "", text: title || "" };
}
function ghWhen(iso) {
  const d = new Date(iso);
  if (isNaN(d)) return "";
  const today = new Date().toDateString() === d.toDateString();
  return today ? timeFmt.format(d) : new Intl.DateTimeFormat("pt-BR", { day: "2-digit", month: "short" }).format(d);
}

function renderGithub() {
  const labels = gmail.labels || [];
  // cápsula fechada: total, em laranja se tem deploy esperando
  const total = ghTotal();
  const deploy = labels.filter((l) => ghShort(l.label) === "deploy").reduce((n, l) => n + l.count, 0);
  $(".closed-gh").hidden = total === 0;
  $(".closed-gh").classList.toggle("urgent", deploy > 0);
  $(".closed-gh-n").textContent = total > 99 ? "99+" : String(total);

  // carrossel: Tudo + um por marcador, com o número de não lidos
  const bar = $(".gh-groups");
  const keep = bar.scrollLeft;
  bar.textContent = "";
  const groups = [{ id: "all", name: "Tudo", count: total }, ...labels.map((l) => ({ id: l.label, name: ghName(l.label), count: l.count }))];
  if (!groups.some((g) => g.id === ghGroup)) ghGroup = "all";
  for (const g of groups) {
    const b = document.createElement("button");
    b.className = "grp" + (g.id === ghGroup ? " active" : "");
    b.dataset.group = g.id;
    b.textContent = g.name;
    if (g.count) {
      const n = document.createElement("span");
      n.className = "grp-n";
      n.textContent = g.count > 99 ? "99+" : String(g.count);
      b.append(n);
    }
    bar.append(b);
  }
  bar.scrollLeft = keep;

  // lista: um e-mail pode estar em dois marcadores; em "Tudo" aparece uma vez
  const list = $(".gh-list");
  const top = list.scrollTop;
  list.textContent = "";
  const seen = new Set();
  const items = [];
  for (const l of labels) {
    if (ghGroup !== "all" && l.label !== ghGroup) continue;
    for (const it of l.items || []) {
      if (seen.has(it.id)) continue;
      seen.add(it.id);
      items.push({ ...it, label: l.label });
    }
  }
  items.sort((a, b) => new Date(b.time) - new Date(a.time));
  const empty = $(".gh-empty");
  let msg = "";
  if (!gmail.connected) msg = gmail.extension === false ? "Instale a extensão do Chrome (veja o README)." : "Esperando a extensão ler o Gmail…";
  else if (!items.length) msg = labels.some((l) => l.error) ? `Não consegui ler: ${labels.find((l) => l.error).error}` : "Nada novo no GitHub. 🎉";
  empty.hidden = !msg;
  empty.textContent = msg;
  for (const it of items) {
    const p = ghParse(it.title);
    const b = document.createElement("button");
    b.className = "gh-item";
    b.dataset.link = it.link || "";
    const t = document.createElement("div");
    t.className = "gh-title";
    t.textContent = p.text;
    const s = document.createElement("div");
    s.className = "gh-sub";
    s.textContent = [p.repo, it.author, ghWhen(it.time)].filter(Boolean).join(" · ");
    const tg = document.createElement("span");
    tg.className = "gh-tag" + (ghShort(it.label) === "deploy" ? " deploy" : "");
    tg.textContent = ghName(it.label).toUpperCase();
    b.append(t, tg, s);
    list.append(b);
  }
  list.scrollTop = top;
}

$(".gh-groups").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-group]");
  if (!b) return;
  e.stopPropagation();
  ghGroup = b.dataset.group;
  $(".gh-list").scrollTop = 0;
  renderGithub();
});
$(".gh-groups").addEventListener("wheel", (e) => { e.preventDefault(); e.currentTarget.scrollLeft += e.deltaY || e.deltaX; }, { passive: false });
$(".gh-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-link]");
  if (!b || e.button !== 0 || !b.dataset.link) return;
  e.stopPropagation();
  send({ t: "gmail", cmd: "open", url: b.dataset.link });
  // abrir marca como lido: pede para reler logo
  setTimeout(() => send({ t: "gmail", cmd: "refresh" }), 4000);
});
$(".gh-page").addEventListener("click", (e) => e.stopPropagation());

window.__gmail = (g) => {
  const json = JSON.stringify(g);
  if (json === window.__gmailJson) return;
  const before = ghTotal() > 0;
  const beforeN = ghTotal();
  window.__gmailJson = json;
  gmail = g || gmail;
  renderGithub();
  if (ghTotal() > beforeN) surprise();
  if (before !== ghTotal() > 0) { if (!isOpen) { lockHover(); sendHit(); } kick(); }
};

/* ---------- água ---------- */

let water = { total: 0, goal: 2500, expected: 0, due: false };
const liters = (ml) => `${(ml / 1000).toFixed(2).replace(/\.?0+$/, "").replace(".", ",")} L`;

function renderWater() {
  const w = water;
  const frac = clamp(w.total / w.goal, 0, 1);
  const C = 2 * Math.PI * 52;
  const fg = $(".ring-fg");
  fg.style.strokeDasharray = `${C}`;
  fg.style.strokeDashoffset = `${C * (1 - frac)}`;
  // marca fina no anel: onde você deveria estar agora
  const exp = $(".ring-exp");
  const ef = clamp(w.expected / w.goal, 0, 1);
  exp.style.strokeDasharray = `1.5 ${C}`;
  exp.style.strokeDashoffset = `${-C * ef + 0.75}`;
  exp.style.opacity = ef > 0 && ef < 1 ? "1" : "0";
  $(".ring-big").textContent = liters(w.total);
  $(".ring-sub").textContent = `de ${liters(w.goal)} · ${Math.round(frac * 100)}%`;
  const done = w.total >= w.goal;
  $(".water-page").classList.toggle("done", done);
  const behind = w.expected - w.total;
  const r50 = (n) => Math.ceil(n / 50) * 50;
  $(".water-status").textContent = done
    ? "Meta batida! 🎉"
    : behind >= 50 ? `${r50(behind)} ml atrasado` : "No ritmo";
  // ritmo: a meta dividida pelo período (ex.: 3 L das 8h às 17h = 333 ml/h)
  const perMin = (w.per_min || 0).toFixed(1).replace(".", ",");
  $(".water-rate").textContent = w.per_hour
    ? `${w.per_hour} ml/h · ${perMin} ml/min · ${w.start}–${w.end}`
    : "";
  let sub = "";
  if (!done) {
    sub = `Agora: deveria ter ${liters(w.expected)}`;
    if (w.last) sub += ` · último gole às ${timeFmt.format(new Date(w.last))}`;
  } else if (w.last) sub = `Último gole às ${timeFmt.format(new Date(w.last))}`;
  $(".water-sub").textContent = sub;
  $(".w-goal-v").textContent = liters(w.goal);
  $(".w-undo").style.visibility = w.count ? "" : "hidden";

  // cápsula fechada: gota azul quando o lembrete está ativo
  $(".closed-water").hidden = !w.due;
  $(".closed-water-t").textContent = "Água";

  // bloco da Home
  const t = $('.hm-tile[data-kind="water"]');
  t.classList.toggle("due", !!w.due);
  t.classList.toggle("live", done);
  $(".hm-v", t).textContent = done ? `${liters(w.total)} · meta batida` : `${liters(w.total)} de ${liters(w.goal)}`;
}

window.__water = (w) => {
  const wasDue = water.due;
  const wasDone = water.total >= water.goal;
  water = w || water;
  renderWater();
  if (!wasDone && water.total >= water.goal) happy();
  if (wasDue !== !!water.due) { if (!isOpen) { lockHover(); sendHit(); } kick(); }
};

for (const b of $$("[data-ml]")) {
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    const ml = parseInt(b.dataset.ml, 10);
    // resposta imediata; o próximo estado do Rust confirma
    water = { ...water, total: water.total + ml, count: (water.count || 0) + 1, last: Date.now(), due: false };
    renderWater();
    send({ t: "water", cmd: "add", ml });
    if (!isOpen) sendHit();
    kick();
  });
}
$(".w-undo").addEventListener("click", (e) => { e.stopPropagation(); send({ t: "water", cmd: "undo" }); });
for (const b of $$("[data-step]")) {
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    const goal = clamp(water.goal + parseInt(b.dataset.step, 10), 500, 8000);
    water = { ...water, goal };
    renderWater();
    send({ t: "water", cmd: "goal", ml: goal });
  });
}

/* ---------- apps em segundo plano ---------- */

let appsState = [];
function renderApps() {
  const list = $(".apps-list");
  list.textContent = "";
  if (!appsState.length) {
    const d = document.createElement("div");
    d.className = "app-state";
    d.textContent = "Nenhum app gerenciado.";
    list.append(d);
  }
  for (const a of appsState) {
    const row = document.createElement("div");
    row.className = "app-row" + (a.running ? " on" : "");
    const dot = document.createElement("i");
    dot.className = "app-dot";
    const txt = document.createElement("div");
    const name = document.createElement("div");
    name.className = "app-name";
    name.textContent = a.name;
    const st = document.createElement("div");
    st.className = "app-state";
    st.textContent = a.running ? "Rodando em segundo plano" : a.stopped ? "Encerrado por você" : "Parado";
    txt.append(name, st);
    const open = document.createElement("button");
    open.className = "app-open";
    open.textContent = "Abrir";
    open.title = "Abrir a janela (fechar a janela não para a ilha)";
    open.dataset.app = a.id;
    open.dataset.cmd = "show";
    const x = document.createElement("button");
    x.className = "app-x";
    x.textContent = "×";
    x.title = "Encerrar (a ilha para de reabrir até você clicar em Abrir)";
    x.dataset.app = a.id;
    x.dataset.cmd = "quit";
    x.hidden = !a.running;
    row.append(dot, txt, open, x);
    list.append(row);
  }
}
$(".apps-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-app]");
  if (!b) return;
  e.stopPropagation();
  send({ t: "app", id: b.dataset.app, cmd: b.dataset.cmd });
});
$(".apps-pop").addEventListener("click", (e) => e.stopPropagation());
$(".apps-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  const pop = $(".apps-pop");
  pop.hidden = !pop.hidden;
  $(".apps-btn").classList.toggle("on", !pop.hidden);
  if (!pop.hidden) renderApps();
});
window.__apps = (list) => {
  const json = JSON.stringify(list);
  if (json === window.__appsJson) return;
  window.__appsJson = json;
  appsState = list || [];
  if (!$(".apps-pop").hidden) renderApps();
};

/* ---------- tarefas, lembretes, hábitos e pausa (Rust: tasks.rs) ---------- */

let tasksState = { tasks: [], timers: [], notes: [], habits: [], breaks: {} };
let tasksHold = 0; // depois de uma ação local, espera o Rust confirmar antes de redesenhar
let taskPrio = 0;
const PRIO_TIP = ["Prioridade normal", "Prioridade alta", "Urgente"];
const dayFmt = new Intl.DateTimeFormat("pt-BR", { weekday: "short", day: "2-digit", month: "short" });

function tasksCmd(cmd, fields = {}) {
  send({ t: "tasks", cmd, ...fields });
  tasksHold = Date.now() + 1200;
}

/* "ligar pro cliente em 30 min" -> { text: "ligar pro cliente", at }.
   Entende: em 30 min, em 2 h, em 1h30, daqui a 10 minutos, às 15h, 15:30, hoje 18h,
   amanhã 9h, amanhã (9h). Hora que já passou hoje vai para amanhã. */
function parseWhen(raw, now = new Date()) {
  let text = raw.trim();
  let at = null;
  let rel = false;
  const cut = (m) => (text.slice(0, m.index) + text.slice(m.index + m[0].length)).replace(/\s{2,}/g, " ").trim();
  let m = text.match(/(?:^|\s)(?:em|daqui a|daqui)\s+(\d+(?:[.,]\d+)?)\s*(minutos?|mins?|m|horas?|hrs?|h)(?:\s*(\d{1,2})\s*(?:min|m)?)?(?=\s|$|[.,!])/i);
  if (m) {
    const n = parseFloat(m[1].replace(",", "."));
    const ms = /^h/i.test(m[2]) ? n * 3600000 + (m[3] ? parseInt(m[3], 10) * 60000 : 0) : n * 60000;
    if (ms > 0) { at = now.getTime() + ms; rel = true; text = cut(m); }
  }
  if (at == null) {
    m = text.match(/(?:^|\s)(?:(amanh[ãa]|hoje)\s+)?(?:(?:[àa]s|as)\s+)?(\d{1,2})(?::(\d{2})|h(\d{2})?)(?=\s|$|[.,!])/i)
      || text.match(/(?:^|\s)(?:(amanh[ãa]|hoje)\s+)?(?:[àa]s|as)\s+(\d{1,2})()()(?=\s|$|[.,!])/i);
    if (m) {
      const h = parseInt(m[2], 10);
      const min = parseInt(m[3] || m[4] || "0", 10);
      if (h <= 23 && min <= 59) {
        const d = new Date(now);
        d.setHours(h, min, 0, 0);
        if (/^amanh/i.test(m[1] || "")) d.setDate(d.getDate() + 1);
        else if (!m[1] && d.getTime() <= now.getTime()) d.setDate(d.getDate() + 1);
        at = d.getTime();
        text = cut(m);
      }
    }
  }
  if (at == null) {
    m = text.match(/(?:^|\s)amanh[ãa](?=\s|$|[.,!])/i);
    if (m) {
      const d = new Date(now);
      d.setDate(d.getDate() + 1);
      d.setHours(9, 0, 0, 0);
      at = d.getTime();
      text = cut(m);
    }
  }
  text = text.replace(/^(me lembra(r)? de|lembrar de|lembra de|lembrete:?)\s+/i, "").trim();
  return { text: text || raw.trim(), at, rel };
}

function whenLabel(at, now = Date.now()) {
  const d = new Date(at);
  const today = dayKey(now) === dayKey(at);
  const tomorrow = dayKey(now + 86400000) === dayKey(at);
  const t = timeFmt.format(d);
  if (today) return t;
  if (tomorrow) return `amanhã ${t}`;
  return `${dayFmt.format(d).replace(/\./g, "")} ${t}`;
}

function renderTaskHint() {
  const raw = $(".task-input").value;
  const hint = $(".task-hint");
  if (!raw.trim()) { hint.textContent = ""; return; }
  const p = parseWhen(raw);
  hint.textContent = p.at ? `⏰ ${whenLabel(p.at)}${p.rel ? ` · em ${Math.round((p.at - Date.now()) / 60000)} min` : ""} · “${p.text}”` : "Sem horário · Enter adiciona";
}

function renderPrioBtn() {
  const b = $(".task-prio-btn");
  b.dataset.prio = String(taskPrio);
  b.textContent = ["·", "!", "!!"][taskPrio];
  b.title = PRIO_TIP[taskPrio];
}

function renderTasks() {
  const list = $(".task-list");
  const keep = list.scrollTop;
  list.textContent = "";
  const now = Date.now();
  const tasks = tasksState.tasks || [];
  if (!tasks.length) {
    const d = document.createElement("div");
    d.className = "ag-empty";
    d.textContent = "Nada pendente. Escreva acima; “em 30 min” ou “às 15h” vira lembrete.";
    list.append(d);
  }
  for (const t of tasks) {
    const row = document.createElement("div");
    row.className = "tk" + (t.done ? " done" : "") + (t.prio ? ` p${t.prio}` : "");
    row.dataset.id = t.id;
    const check = document.createElement("button");
    check.className = "tk-check";
    check.dataset.act = "toggle";
    check.title = t.done ? "Desmarcar" : "Feito";
    const prio = document.createElement("button");
    prio.className = "tk-prio mono";
    prio.dataset.act = "prio";
    prio.textContent = ["·", "!", "!!"][t.prio] || "·";
    prio.title = PRIO_TIP[t.prio] || PRIO_TIP[0];
    const text = document.createElement("div");
    text.className = "tk-text";
    text.textContent = t.text;
    row.append(check, prio, text);
    if (t.at) {
      const w = document.createElement("span");
      w.className = "tk-when mono" + (!t.done && t.at <= now ? " late" : "");
      w.textContent = whenLabel(t.at, now);
      row.append(w);
    } else {
      row.append(document.createElement("span"));
    }
    const x = document.createElement("button");
    x.className = "tk-x";
    x.dataset.act = "del";
    x.textContent = "×";
    x.title = "Apagar";
    row.append(x);
    list.append(row);
  }
  list.scrollTop = keep;

  // hábitos do dia
  const hl = $(".habit-list");
  hl.textContent = "";
  for (const h of tasksState.habits || []) {
    const b = document.createElement("button");
    b.className = "habit" + (h.done ? " done" : "");
    b.dataset.habit = h.name;
    const c = document.createElement("i");
    const n = document.createElement("span");
    n.textContent = h.name;
    b.append(c, n);
    hl.append(b);
  }

  // pausa
  const br = tasksState.breaks || {};
  const bt = $(".break-t");
  const bs = $(".break-sub");
  if (!br.every_min) {
    bt.textContent = "Pausas desligadas";
    bs.textContent = "breaks.every_min no config.json";
  } else if (br.due) {
    bt.textContent = "Hora de uma pausa!";
    bs.textContent = "Levante e alongue um pouco";
  } else if (br.idle) {
    bt.textContent = "Em pausa 😴";
    bs.textContent = "";
  } else {
    const left = Math.max(0, Math.ceil(((br.next || now) - now) / 60000));
    bt.textContent = `Pausa em ${left} min`;
    bs.textContent = `a cada ${br.every_min} min`;
  }
  if (br.count) bs.textContent += `${bs.textContent ? " · " : ""}${br.count} ${br.count === 1 ? "pausa" : "pausas"} hoje`;
  $(".break-box").classList.toggle("due", !!br.due);
  $(".break-done").hidden = !br.every_min;
}

/* tarefas com horário entram na agenda (aba Meet) */
function agendaTasks(now) {
  const limit = new Date(now);
  limit.setDate(limit.getDate() + 2);
  limit.setHours(0, 0, 0, 0);
  return (tasksState.tasks || [])
    .filter((t) => !t.done && t.at && t.at < limit.getTime())
    .map((t) => ({ title: t.text, start: t.at, end: t.at, task: t.id }));
}
function agendaTaskItem(ev, now) {
  const item = document.createElement("div");
  item.className = "ag-item task" + (ev.start <= now ? " late" : "");
  const main = document.createElement("div");
  main.className = "ag-main";
  const t = document.createElement("div");
  t.className = "ag-title";
  t.textContent = ev.title;
  const w = document.createElement("div");
  w.className = "ag-when mono";
  w.textContent = `${ev.start <= now ? "Atrasada" : "Tarefa"} · ${whenLabel(ev.start, now)}`;
  main.append(t, w);
  const b = document.createElement("button");
  b.className = "ag-join";
  b.textContent = "Feito";
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    const task = (tasksState.tasks || []).find((x) => x.id === ev.task);
    if (task) { task.done = true; renderTasks(); renderAgenda(); happy(); }
    tasksCmd("task-done", { id: ev.task });
  });
  item.append(main, b);
  return item;
}

/* tarefa vencida há pouco e não feita: aparece na cápsula */
function dueTask(now = Date.now()) {
  return (tasksState.tasks || []).find((t) => !t.done && t.at && t.at <= now && now - t.at < 15 * 60000) || null;
}

$(".task-input").addEventListener("input", renderTaskHint);
$(".task-prio-btn").addEventListener("click", (e) => { e.stopPropagation(); taskPrio = (taskPrio + 1) % 3; renderPrioBtn(); });
$(".task-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const input = $(".task-input");
  const p = parseWhen(input.value);
  if (!input.value.trim()) return;
  tasksState.tasks = [...(tasksState.tasks || []), { id: -Date.now(), text: p.text, prio: taskPrio, at: p.at, done: false }];
  tasksCmd("task-add", { text: p.text, num: p.at || undefined, prio: taskPrio });
  input.value = "";
  taskPrio = 0;
  renderPrioBtn();
  renderTaskHint();
  renderTasks();
  renderAgenda();
});
$(".task-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-act]");
  const row = e.target.closest("[data-id]");
  if (!b || !row || e.button !== 0) return;
  e.stopPropagation();
  const id = Number(row.dataset.id);
  const t = (tasksState.tasks || []).find((x) => x.id === id);
  if (!t || id < 0) return;
  if (b.dataset.act === "toggle") { t.done = !t.done; if (t.done) happy(); tasksCmd("task-toggle", { id }); }
  if (b.dataset.act === "prio") { t.prio = (t.prio + 1) % 3; tasksCmd("task-prio", { id }); }
  if (b.dataset.act === "del") { tasksState.tasks = tasksState.tasks.filter((x) => x.id !== id); tasksCmd("task-del", { id }); }
  renderTasks();
  renderAgenda();
  checkClosed();
});
$(".habit-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-habit]");
  if (!b) return;
  e.stopPropagation();
  const h = (tasksState.habits || []).find((x) => x.name === b.dataset.habit);
  if (h) { h.done = !h.done; if (h.done) happy(); }
  tasksCmd("habit-toggle", { text: b.dataset.habit });
  renderTasks();
});
$(".break-done").addEventListener("click", (e) => {
  e.stopPropagation();
  const br = tasksState.breaks || {};
  br.due = false;
  br.count = (br.count || 0) + 1;
  br.next = Date.now() + (br.every_min || 50) * 60000;
  tasksCmd("break-done");
  happy();
  renderTasks();
  checkClosed();
});
$(".tasks-page").addEventListener("click", (e) => e.stopPropagation());

/* ---------- timers com nome (aba Focus) ---------- */

function renderTimers() {
  const list = $(".timer-list");
  const now = Date.now();
  const timers = [...(tasksState.timers || [])].sort((a, b) => a.ends - b.ends);
  // só refaz a lista se mudou o conjunto; o tempo é atualizado no lugar
  const sig = timers.map((t) => t.id).join(",");
  if (list.dataset.sig !== sig) {
    list.dataset.sig = sig;
    list.textContent = "";
    if (!timers.length) {
      const d = document.createElement("div");
      d.className = "tm-empty";
      d.textContent = "Nenhum timer. Dê um nome e os minutos.";
      list.append(d);
    }
    for (const t of timers) {
      const chip = document.createElement("div");
      chip.className = "tm";
      chip.dataset.id = t.id;
      const n = document.createElement("span");
      n.className = "tm-name";
      n.textContent = t.name;
      const left = document.createElement("b");
      left.className = "tm-t mono";
      const bar = document.createElement("i");
      bar.className = "tm-bar";
      const plus = document.createElement("button");
      plus.dataset.act = "plus";
      plus.textContent = "+1";
      plus.title = "Mais 1 minuto";
      const x = document.createElement("button");
      x.dataset.act = "del";
      x.textContent = "×";
      x.title = "Cancelar";
      chip.append(bar, n, left, plus, x);
      list.append(chip);
    }
  }
  for (const chip of $$(".tm", list)) {
    const t = timers.find((x) => String(x.id) === chip.dataset.id);
    if (!t) continue;
    $(".tm-t", chip).textContent = fmtMs(t.ends - now);
    $(".tm-bar", chip).style.width = `${clamp((t.ends - now) / (t.total || 1), 0, 1) * 100}%`;
  }
  // cápsula: o timer que acaba primeiro
  const first = timers.find((t) => t.ends > now);
  const closed = $(".closed-timer");
  closed.hidden = !first;
  if (first) $(".closed-timer-t").textContent = `${first.name} ${fmtMs(first.ends - now)}`;
}

$(".timer-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const name = $(".timer-name").value.trim();
  const min = parseFloat($(".timer-min").value);
  if (!(min >= 0.5 && min <= 1440)) return;
  tasksState.timers = [...(tasksState.timers || []), { id: -Date.now(), name: name || "Timer", ends: Date.now() + min * 60000, total: min * 60000 }];
  tasksCmd("timer-add", { text: name, num: min });
  $(".timer-name").value = "";
  renderTimers();
  checkClosed();
});
$(".timer-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-act]");
  const chip = e.target.closest("[data-id]");
  if (!b || !chip) return;
  e.stopPropagation();
  const id = Number(chip.dataset.id);
  if (id < 0) return;
  const t = (tasksState.timers || []).find((x) => x.id === id);
  if (b.dataset.act === "plus" && t) { t.ends += 60000; t.total += 60000; tasksCmd("timer-plus", { id }); }
  if (b.dataset.act === "del") { tasksState.timers = tasksState.timers.filter((x) => x.id !== id); tasksCmd("timer-del", { id }); }
  renderTimers();
  checkClosed();
});
$(".timers").addEventListener("click", (e) => e.stopPropagation());

window.__tasks = (st) => {
  if (Date.now() < tasksHold) return;
  const json = JSON.stringify({ ...st, now: 0 });
  if (json === window.__tasksJson) return;
  window.__tasksJson = json;
  tasksState = st || tasksState;
  renderTasks();
  renderTimers();
  renderNotes();
  renderAgenda();
  checkClosed();
};

window.__ding = (d) => {
  if (d && (d.kind === "timer" || d.kind === "task")) { happy(); island.classList.add("ding"); setTimeout(() => island.classList.remove("ding"), 1400); }
  if (d && d.kind === "break") surprise();
};

/* ---------- copiados, textos rápidos e notas ---------- */

let clipState = { enabled: true, items: [], snippets: [] };
let editingNote = null;

function flashCopied(el) {
  el.classList.add("copied");
  setTimeout(() => el.classList.remove("copied"), 1100);
}

function renderClip() {
  const list = $(".clip-list");
  const keep = list.scrollTop;
  list.textContent = "";
  const items = clipState.items || [];
  if (!clipState.enabled || !items.length) {
    const d = document.createElement("div");
    d.className = "ag-empty";
    d.textContent = !clipState.enabled ? "Histórico desligado (clipboard: false no config.json)." : "O que você copiar aparece aqui (só na memória, some ao reiniciar).";
    list.append(d);
  }
  for (const it of items) {
    const row = document.createElement("div");
    row.className = "cl";
    row.dataset.id = it.id;
    row.title = "Clique para copiar de novo";
    const t = document.createElement("div");
    t.className = "cl-text";
    t.textContent = it.text + (it.len > it.text.length ? "…" : "");
    const w = document.createElement("span");
    w.className = "cl-when mono";
    w.textContent = timeFmt.format(new Date(it.at));
    const x = document.createElement("button");
    x.className = "tk-x";
    x.dataset.act = "del";
    x.textContent = "×";
    x.title = "Tirar do histórico";
    row.append(t, w, x);
    list.append(row);
  }
  list.scrollTop = keep;
  $(".clip-clear").hidden = !items.length;

  const sn = $(".snip-list");
  sn.textContent = "";
  sn.hidden = !(clipState.snippets || []).length;
  for (const name of clipState.snippets || []) {
    const b = document.createElement("button");
    b.className = "grp snip";
    b.dataset.snip = name;
    b.textContent = `Copiar ${name}`;
    sn.append(b);
  }
}

function renderNotes() {
  const list = $(".note-list");
  const keep = list.scrollTop;
  list.textContent = "";
  const notes = tasksState.notes || [];
  if (!notes.length) {
    const d = document.createElement("div");
    d.className = "ag-empty";
    d.textContent = "Nenhuma nota ainda.";
    list.append(d);
  }
  for (const n of notes) {
    const row = document.createElement("div");
    row.className = "nt" + (editingNote === n.id ? " editing" : "");
    row.dataset.id = n.id;
    const t = document.createElement("div");
    t.className = "nt-text";
    t.dataset.act = "edit";
    t.title = "Clique para editar";
    t.textContent = n.text;
    const c = document.createElement("button");
    c.className = "nt-btn";
    c.dataset.act = "copy";
    c.title = "Copiar";
    c.innerHTML = '<svg viewBox="0 0 20 20"><rect x="7" y="7" width="9.5" height="10" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M13 7V4.6A1.6 1.6 0 0 0 11.4 3H5.1A1.6 1.6 0 0 0 3.5 4.6v7.3A1.6 1.6 0 0 0 5.1 13.5H7" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>';
    const x = document.createElement("button");
    x.className = "tk-x";
    x.dataset.act = "del";
    x.textContent = "×";
    x.title = "Apagar";
    row.append(t, c, x);
    list.append(row);
  }
  list.scrollTop = keep;
  $(".note-label").textContent = editingNote ? "EDITANDO NOTA" : "NOTAS";
  $(".note-cancel").hidden = !editingNote;
}

function saveNote() {
  const input = $(".note-input");
  const text = input.value.trim();
  if (editingNote) {
    const n = (tasksState.notes || []).find((x) => x.id === editingNote);
    if (n) n.text = text;
    if (!text) tasksState.notes = tasksState.notes.filter((x) => x.id !== editingNote);
    tasksCmd("note-save", { id: editingNote, text });
  } else if (text) {
    tasksState.notes = [{ id: -Date.now(), text, updated: Date.now() }, ...(tasksState.notes || [])];
    tasksCmd("note-add", { text });
  }
  editingNote = null;
  input.value = "";
  renderNotes();
}

$(".note-input").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); saveNote(); }
});
$(".note-cancel").addEventListener("click", (e) => {
  e.stopPropagation();
  editingNote = null;
  $(".note-input").value = "";
  renderNotes();
});
$(".note-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-act]");
  const row = e.target.closest("[data-id]");
  if (!b || !row || e.button !== 0) return;
  e.stopPropagation();
  const id = Number(row.dataset.id);
  if (id < 0) return;
  const n = (tasksState.notes || []).find((x) => x.id === id);
  if (b.dataset.act === "copy") { send({ t: "tasks", cmd: "note-copy", id }); flashCopied(row); }
  if (b.dataset.act === "del") {
    tasksState.notes = tasksState.notes.filter((x) => x.id !== id);
    if (editingNote === id) { editingNote = null; $(".note-input").value = ""; }
    tasksCmd("note-del", { id });
    renderNotes();
  }
  if (b.dataset.act === "edit" && n) {
    editingNote = id;
    const input = $(".note-input");
    input.value = n.text;
    renderNotes();
    setTimeout(() => input.focus(), 0);
  }
});
$(".clip-list").addEventListener("pointerdown", (e) => {
  const row = e.target.closest("[data-id]");
  if (!row || e.button !== 0) return;
  e.stopPropagation();
  const id = Number(row.dataset.id);
  if (e.target.closest('[data-act="del"]')) {
    clipState.items = clipState.items.filter((x) => x.id !== id);
    send({ t: "clip", cmd: "del", id });
    renderClip();
    return;
  }
  send({ t: "clip", cmd: "copy", id });
  flashCopied(row);
});
$(".snip-list").addEventListener("pointerdown", (e) => {
  const b = e.target.closest("[data-snip]");
  if (!b) return;
  e.stopPropagation();
  send({ t: "clip", cmd: "snippet", name: b.dataset.snip });
  flashCopied(b);
});
$(".snip-list").addEventListener("wheel", (e) => { e.preventDefault(); e.currentTarget.scrollLeft += e.deltaY || e.deltaX; }, { passive: false });
$(".clip-clear").addEventListener("click", (e) => {
  e.stopPropagation();
  clipState.items = [];
  send({ t: "clip", cmd: "clear" });
  renderClip();
});
$(".notes-page").addEventListener("click", (e) => e.stopPropagation());

window.__clip = (st) => {
  const json = JSON.stringify(st);
  if (json === window.__clipJson) return;
  window.__clipJson = json;
  clipState = st || clipState;
  renderClip();
};

/* ---------- como está o PC (Rust: system.rs) ---------- */

let sys = {};
const gb = (b) => `${(b / 1e9).toFixed(b >= 1e11 ? 0 : 1).replace(".", ",")} GB`;
const mb = (b) => (b >= 1e9 ? gb(b) : `${Math.round(b / 1e6)} MB`);

function setMeter(key, value, frac, warn) {
  const m = $(`.pc-m[data-m="${key}"]`);
  $(".pc-v", m).textContent = value;
  $(".pc-bar i", m).style.width = `${clamp(frac || 0, 0, 1) * 100}%`;
  m.classList.toggle("warn", !!warn);
}

function renderPc() {
  const s = sys;
  const lim = s.limits || {};
  setMeter("cpu", s.cpu != null ? `${s.cpu}% · ${s.cores} núcleos` : "–", (s.cpu || 0) / 100, s.cpu >= 90);
  setMeter("mem", s.mem_total ? `${gb(s.mem_used)} de ${gb(s.mem_total)}` : "–", (s.mem_pct || 0) / 100, s.mem_pct >= lim.mem_pct);
  setMeter("temp", s.temp != null ? `${s.temp} °C` : "sem sensor", (s.temp || 0) / 100, s.temp >= lim.temp_c);
  const charging = { Charging: "carregando", Discharging: "na bateria", Full: "cheia", "Not charging": "na tomada" }[s.battery_status] || "";
  setMeter("bat", s.battery != null ? `${s.battery}%${charging ? ` · ${charging}` : ""}` : "sem bateria", (s.battery || 0) / 100,
    s.battery_status === "Discharging" && s.battery <= lim.battery_pct);
  setMeter("disk", s.disk_total ? `${gb(s.disk_free)} livres` : "–", (s.disk_pct || 0) / 100, s.disk_pct >= lim.disk_pct);

  const box = $(".pc-procs");
  box.textContent = "";
  for (const p of s.top || []) {
    const row = document.createElement("div");
    row.className = "pc-proc";
    const n = document.createElement("span");
    n.className = "pc-pn";
    n.textContent = p.name;
    const c = document.createElement("span");
    c.className = "pc-pc mono";
    c.textContent = `${String(p.cpu).replace(".", ",")}%`;
    const m = document.createElement("span");
    m.className = "pc-pm mono";
    m.textContent = mb(p.mem);
    row.append(n, c, m);
    box.append(row);
  }

  renderPcClosed();
}

window.__system = (st) => {
  const before = JSON.stringify(sys.sinks || []);
  sys = st || sys;
  if (isOpen && tab === "pc") renderPc();
  else renderPcClosed();
  if (!$(".dev-pop").hidden && JSON.stringify(sys.sinks || []) !== before) renderDevices();
  checkClosed();
};
function renderPcClosed() {
  const s = sys;
  $(".closed-pc").hidden = !s.alert;
  $(".closed-pc-t").textContent = { temp: `${s.temp}°`, mem: `RAM ${s.mem_pct}%`, battery: `${s.battery}%`, disk: "Disco" }[s.alert] || "";
}

/* ---------- onde tocar: Spotify Connect e saída do PC ---------- */

function renderDevices() {
  const sp = $(".dev-spotify");
  sp.textContent = "";
  const devs = spotify.devices || [];
  const note = (t) => { const d = document.createElement("div"); d.className = "app-state dev-note"; d.textContent = t; sp.append(d); };
  if (!spotify.connected) note("Conecte o Spotify na biblioteca para ver celular e caixas de som.");
  else if (!devs.length) note("Nenhum aparelho. Abra o Spotify no celular ou na caixa.");
  for (const d of devs) {
    const b = document.createElement("button");
    b.className = "dev-row" + (d.active ? " on" : "");
    b.dataset.dev = d.id;
    const icon = { Smartphone: "📱", Speaker: "🔊", Computer: "💻", TV: "📺", CastAudio: "🔊", CastVideo: "📺" }[d.type] || "🎵";
    b.textContent = `${icon}  ${d.name}`;
    sp.append(b);
  }
  const sk = $(".dev-sinks");
  sk.textContent = "";
  for (const s of sys.sinks || []) {
    const b = document.createElement("button");
    b.className = "dev-row" + (s.default ? " on" : "");
    b.dataset.sink = s.name;
    b.textContent = s.label;
    sk.append(b);
  }
  if (!(sys.sinks || []).length) { const d = document.createElement("div"); d.className = "app-state dev-note"; d.textContent = "Sem saídas de áudio."; sk.append(d); }
}
$(".dev-toggle").addEventListener("click", (e) => {
  e.stopPropagation();
  const pop = $(".dev-pop");
  pop.hidden = !pop.hidden;
  $(".dev-toggle").classList.toggle("on", !pop.hidden);
  if (!pop.hidden) { send({ t: "spotify", cmd: "devices" }); renderDevices(); }
});
$(".dev-pop").addEventListener("pointerdown", (e) => {
  e.stopPropagation();
  const b = e.target.closest("[data-dev],[data-sink]");
  if (!b) return;
  if (b.dataset.dev) {
    for (const d of spotify.devices || []) d.active = d.id === b.dataset.dev;
    send({ t: "spotify", cmd: "transfer", uri: b.dataset.dev });
  } else {
    for (const s of sys.sinks || []) s.default = s.name === b.dataset.sink;
    send({ t: "sink", name: b.dataset.sink });
  }
  renderDevices();
});
$(".dev-pop").addEventListener("click", (e) => e.stopPropagation());

/* ---------- Claude Code ao vivo (Rust: claude.rs, pelos hooks) ---------- */

let claudeState = { sessions: [] };
const claudeSeen = new Set(); // sessões terminadas que você já viu na aba
const PHASES = ["READ", "EDIT", "TEST", "DONE"];
const phaseOf = (p) => (p === "RUN" ? "TEST" : p);

function claudeTop() {
  const now = Date.now();
  return (claudeState.sessions || []).find((s) =>
    s.status === "waiting" || s.status === "working" ||
    (s.status === "done" && s.finished && now - s.finished < 5 * 60000 && !claudeSeen.has(`${s.id}:${s.finished}`))) || null;
}

function renderClaude() {
  const sessions = claudeState.sessions || [];
  $(".claude-empty").hidden = sessions.length > 0;
  const list = $(".claude-list");
  list.hidden = !sessions.length;
  const keep = list.scrollTop;
  list.textContent = "";
  const now = Date.now();
  for (const s of sessions.slice(0, 6)) {
    const card = document.createElement("div");
    card.className = `cs st-${s.status}`;
    const head = document.createElement("div");
    head.className = "cs-head";
    const proj = document.createElement("span");
    proj.className = "cs-proj";
    proj.textContent = s.project || "Claude Code";
    const pill = document.createElement("span");
    pill.className = "cs-pill mono";
    const took = fmtDuration((s.finished || now) - s.started);
    pill.textContent = { working: `TRABALHANDO · ${took}`, waiting: "PRECISA DE VOCÊ", done: `TERMINOU · ${took}`, idle: "PARADO" }[s.status] || s.status;
    head.append(proj, pill);
    const prompt = document.createElement("div");
    prompt.className = "cs-prompt";
    prompt.textContent = s.prompt || "Sessão aberta, esperando um pedido.";
    const tool = document.createElement("div");
    tool.className = "cs-tool mono";
    tool.textContent = s.status === "waiting" ? s.message : s.status === "done" ? `${s.tools} ferramentas` : s.tool ? `${s.tool} · ${s.tools}` : "";
    const ph = document.createElement("div");
    ph.className = "cs-phases mono";
    const seen = new Set((s.phases || []).map(phaseOf));
    if (s.status === "done") seen.add("DONE");
    PHASES.forEach((p, i) => {
      if (i) { const a = document.createElement("i"); a.textContent = "→"; ph.append(a); }
      const sp = document.createElement("span");
      sp.textContent = p;
      if (seen.has(p)) sp.className = "on";
      if (phaseOf(s.phase) === p && s.status !== "idle") sp.className = "on cur";
      ph.append(sp);
    });
    card.append(head, prompt, tool, ph);
    list.append(card);
  }
  list.scrollTop = keep;
  renderClaudeClosed();
}

function renderClaudeClosed() {
  const top = claudeTop();
  const el = $(".closed-claude");
  el.hidden = !top;
  el.classList.toggle("waiting", !!top && top.status === "waiting");
  el.classList.toggle("done", !!top && top.status === "done");
  if (!top) return;
  $(".closed-claude-t").textContent =
    top.status === "waiting" ? "precisa de você" : top.status === "done" ? "pronto ✓" : fmtDuration(Date.now() - top.started);
}

window.__claude = (st) => {
  const prevWaiting = (claudeState.sessions || []).some((s) => s.status === "waiting");
  const prevDone = (claudeState.sessions || []).filter((s) => s.status === "done").length;
  const json = JSON.stringify(st);
  if (json === window.__claudeJson) return;
  window.__claudeJson = json;
  claudeState = st || claudeState;
  const sessions = claudeState.sessions || [];
  if (!prevWaiting && sessions.some((s) => s.status === "waiting")) surprise();
  if (sessions.filter((s) => s.status === "done").length > prevDone) happy();
  if (isOpen && tab === "claude") markClaudeSeen();
  renderClaude();
  checkClosed();
};

function markClaudeSeen() {
  for (const s of claudeState.sessions || []) if (s.status === "done" && s.finished) claudeSeen.add(`${s.id}:${s.finished}`);
}

/* ---------- aba mostrada ---------- */

function onTabShown(id) {
  if (!isOpen) return;
  if (id === "claude") { markClaudeSeen(); renderClaudeClosed(); checkClosed(); }
  if (id === "pc") renderPc();
  if (id === "tasks") { renderTasks(); renderTaskHint(); }
  if (id !== "music" && $(".dev-pop")) { $(".dev-pop").hidden = true; $(".dev-toggle").classList.remove("on"); }
}

/* ---------- o que aparece na cápsula fechada ---------- */

function closedExtras() {
  const now = Date.now();
  const top = typeof claudeTop === "function" ? claudeTop() : null;
  return {
    claude: top ? top.status : "",
    timer: (tasksState.timers || []).some((t) => t.ends > now),
    task: !!dueTask(now),
    brk: !!(tasksState.breaks && tasksState.breaks.due),
    pc: !!sys.alert,
  };
}

let closedSig = "";
function checkClosed() {
  const t = dueTask();
  const el = $(".closed-task");
  el.hidden = !t;
  if (t) $(".closed-task-t").textContent = t.text;
  $(".closed-break").hidden = !(tasksState.breaks && tasksState.breaks.due);
  const x = closedExtras();
  const sig = JSON.stringify(x);
  if (sig !== closedSig) {
    closedSig = sig;
    if (!isOpen) { lockHover(); sendHit(); }
    kick();
  }
}

window.__resendHit = () => sendHit();

/* ---------- personalidade: os olhos ----------
   Sem animação CSS infinita: só classes trocadas de vez em quando. Olham para os lados,
   seguem o mouse, ficam felizes (timer, tarefa feita, meta de água), arregalados
   (mensagem nova, Claude pedindo algo) e cochilam quando você some do PC. */

const eyesEl = $(".eyes");
let moodTimer = 0;
let sleeping = false;
function setMood(mood, ms) {
  clearTimeout(moodTimer);
  island.classList.remove("mood-happy", "mood-wow");
  if (mood) island.classList.add(`mood-${mood}`);
  if (ms) moodTimer = setTimeout(() => island.classList.remove(`mood-${mood}`), ms);
}
function happy() { if (!sleeping) setMood("happy", 1800); }
function surprise() { if (!sleeping) setMood("wow", 1100); }
function look(x, y = 0) { eyesEl.style.translate = `${x}px ${y}px`; }

window.__idle = (idle) => {
  sleeping = !!idle;
  island.classList.toggle("mood-sleep", sleeping);
  if (!sleeping) { look(0); surprise(); }
  if (tasksState.breaks) tasksState.breaks.idle = sleeping;
};

island.addEventListener("pointermove", (e) => {
  if (isOpen || sleeping) return;
  const r = island.getBoundingClientRect();
  const dx = clamp((e.clientX - (r.left + r.width / 2)) / (r.width / 2), -1, 1);
  look(Math.round(dx * 4));
});
island.addEventListener("pointerleave", () => look(0));
setInterval(() => {
  if (isOpen || sleeping || Math.random() > 0.3) return;
  const dir = Math.random() < 0.5 ? -1 : 1;
  look(dir * 4, Math.random() < 0.3 ? -1 : 0);
  setTimeout(() => look(0), 1300);
}, 7000);
// "z" do cochilo sobe e desce devagar
setInterval(() => { if (sleeping) island.classList.toggle("zz-up"); }, 1600);

/* ---------- piscadas sem animação CSS infinita ----------
   Animações CSS infinitas fazem o WebKit redesenhar as ilhas a cada quadro (CPU alta e
   sombra piscando). Aqui só mudamos uma classe de vez em quando. */

setInterval(() => {
  island.classList.add("blink");
  setTimeout(() => island.classList.remove("blink"), 260);
}, 4600);
setInterval(() => {
  if (meetState.phase === "call" || upcoming) island.classList.toggle("dim");
  else island.classList.remove("dim");
}, 1000);

/* ---------- início ---------- */

renderMedia();
renderMeet();
renderAgenda();
renderHome();
renderWater();
renderGithub();
renderPrioBtn();
renderTasks();
renderTimers();
renderNotes();
renderClip();
renderClaude();

// Esc em qualquer campo novo fecha a ilha (como nos chats)
for (const el of $$(".task-input, .timer-name, .timer-min, .note-input")) {
  el.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { el.blur(); pinned = false; setOpen(false); }
  });
}

buildRuler();
selectTab("home");
tickClock();
renderFocus();
layout();
stepGlass(1);
let slowTick = 0;
setInterval(() => {
  tickClock();
  tickFocus();
  if (isOpen && tab === "music") renderMedia();
  if (meetState.phase === "call") renderMeet();
  tickUpcoming();
  if (isOpen && tab === "home") renderHome();
  renderTimers();
  renderClaudeClosed();
  if (isOpen && tab === "claude") renderClaude();
  checkClosed();
  slowTick++;
  if (slowTick % 20 === 0 && isOpen && tab === "tasks" && !$(".tasks-page").matches(":hover")) renderTasks();
}, 1000);
setInterval(renderAgenda, 30000);

const start = window.__ISLAND_START__ || {};
if (start.expand) {
  selectTab(start.expand);
  pinned = true;
  setOpen(true);
} else {
  sendHit();
}

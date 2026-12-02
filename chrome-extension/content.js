// Lê o estado da call do Google Meet nesta aba e manda para o background, que repassa
// para a Dynamic Island. Também executa os comandos que vêm da ilha (microfone, câmera
// e sair). O DOM do Meet muda com frequência, então os seletores usam atributos e
// textos acessíveis (aria-label) em vez de classes, em português e inglês.
"use strict";

const JOIN_KEY = "dynamic-island-joined-at";

const text = (el) => (el && el.textContent ? el.textContent.trim() : "");
const label = (el) => (el && el.getAttribute("aria-label")) || "";

function meetingCode() {
  const m = location.pathname.match(/^\/([a-z]{3,4}-[a-z]{3,4}-[a-z]{3,4})(?:$|[/?])/);
  return m ? m[1] : null;
}

function leaveButton() {
  return [...document.querySelectorAll("button[aria-label]")].find((b) =>
    /sair da chamada|leave call|encerrar chamada|end call/i.test(label(b))
  );
}

// Botões do microfone e da câmera têm o atributo data-is-muted.
function toggleButtons() {
  const all = [...document.querySelectorAll("[data-is-muted]")];
  const find = (re) => all.find((b) => re.test(label(b)) || re.test(label(b.closest("[aria-label]"))));
  return {
    mic: find(/microfone|microphone|\bmic\b/i) || all[0] || null,
    cam: find(/câmera|camera|câmara/i) || all[1] || null,
  };
}

function isMuted(btn) {
  return btn ? btn.getAttribute("data-is-muted") === "true" : null;
}

function meetingTitle(code) {
  const el = document.querySelector("[data-meeting-title]");
  const fromAttr = el && el.getAttribute("data-meeting-title");
  if (fromAttr) return fromAttr;
  // document.title costuma ser "Meet - abc-defg-hij" ou "Meet: Nome da reunião"
  const t = document.title.replace(/^(Google\s+)?Meet\s*[-–:]\s*/i, "").trim();
  return t && t !== code && !/^google meet$/i.test(t) ? t : null;
}

function participants() {
  // Número no botão "Mostrar todos"/"Pessoas" da barra inferior, quando existe.
  let count = null;
  for (const b of document.querySelectorAll("button[aria-label]")) {
    const l = label(b);
    if (/pessoas|participantes|people|participants|mostrar todos|show everyone/i.test(l)) {
      const n = (l.match(/\d+/) || text(b).match(/\d+/) || [])[0];
      if (n) { count = parseInt(n, 10); break; }
    }
  }
  const ids = new Set();
  const names = [];
  for (const tile of document.querySelectorAll("[data-participant-id]")) {
    const id = tile.getAttribute("data-participant-id");
    if (ids.has(id)) continue;
    ids.add(id);
    const nameEl = tile.querySelector("[data-self-name]");
    const name =
      (nameEl && nameEl.getAttribute("data-self-name")) ||
      text(tile.querySelector("[jsname] span, span")).split("\n")[0];
    if (name && name.length <= 60 && !names.includes(name)) names.push(name);
  }
  return { count: count || ids.size || null, names: names.slice(0, 12) };
}

function readState() {
  const code = meetingCode();
  if (!code) return { phase: "none" };
  const inCall = !!leaveButton();
  if (!inCall) {
    sessionStorage.removeItem(JOIN_KEY);
    return { phase: "lobby", code, title: meetingTitle(code) };
  }
  let joinedAt = parseInt(sessionStorage.getItem(JOIN_KEY) || "0", 10);
  if (!joinedAt) {
    joinedAt = Date.now();
    sessionStorage.setItem(JOIN_KEY, String(joinedAt));
  }
  const { mic, cam } = toggleButtons();
  const people = participants();
  return {
    phase: "call",
    code,
    title: meetingTitle(code),
    joined_at: joinedAt,
    mic_muted: isMuted(mic),
    cam_off: isMuted(cam),
    participants: people.count,
    names: people.names,
  };
}

function runCommand(cmd) {
  const { mic, cam } = toggleButtons();
  const target = cmd === "mic" ? mic : cmd === "cam" ? cam : cmd === "leave" ? leaveButton() : null;
  if (target) target.click();
  setTimeout(report, 150);
}

function report() {
  let state;
  try {
    state = readState();
  } catch (e) {
    state = { phase: "none", error: String(e) };
  }
  try {
    chrome.runtime.sendMessage({ type: "meet-state", state });
  } catch (_) {
    // extensão recarregada: este script ficou órfão
    clearInterval(timer);
  }
}

chrome.runtime.onMessage.addListener((msg) => {
  if (msg && msg.type === "meet-cmd") runCommand(msg.cmd);
});

const timer = setInterval(report, 1000);
report();

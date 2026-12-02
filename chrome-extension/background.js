// Ponte entre as abas (Meet e Google Chat) e a Dynamic Island (servidor local da ilha).
// - Meet: junta o estado das abas e manda para /meet; a resposta traz comandos do Meet.
// - Chat: repassa o estado do frame do Chat para /gchat.
// - A cada segundo pergunta em /poll se a ilha tem comandos (Meet e Chat) e entrega
//   na aba certa. Sem isso, um comando esperaria até a próxima mudança na página.
"use strict";

const ISLAND = "http://127.0.0.1:47823";
const tabs = new Map(); // Meet: tabId -> { state, at }
const chatFrames = new Map(); // Chat: "tabId:frameId" -> { tabId, frameId, state, at }
let sending = false;

async function post(path, body) {
  const res = await fetch(ISLAND + path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return res.ok ? res.json() : {};
}

/* ---------- Meet ---------- */

// A aba que importa: em call primeiro, depois a sala de espera.
function current() {
  let best = null;
  for (const [tabId, entry] of tabs) {
    if (Date.now() - entry.at > 5000) { tabs.delete(tabId); continue; }
    const rank = entry.state.phase === "call" ? 2 : entry.state.phase === "lobby" ? 1 : 0;
    if (rank && (!best || rank > best.rank)) best = { tabId, rank, state: entry.state };
  }
  return best;
}

async function pushMeet() {
  if (sending) return;
  sending = true;
  const best = current();
  try {
    const { commands = [] } = await post("/meet", best ? best.state : { phase: "none" });
    for (const cmd of commands) await runMeet(cmd, best);
  } catch (_) {
    // ilha fechada: tenta de novo no próximo estado
  } finally {
    sending = false;
  }
}

async function focusTab(tabId) {
  const tab = await chrome.tabs.update(tabId, { active: true });
  if (tab) await chrome.windows.update(tab.windowId, { focused: true });
}

async function runMeet(cmd, best) {
  if (!best) return;
  if (cmd === "show") await focusTab(best.tabId);
  else if (cmd === "mic" || cmd === "cam" || cmd === "leave") {
    chrome.tabs.sendMessage(best.tabId, { type: "meet-cmd", cmd }).catch(() => {});
  }
}

/* ---------- Google Chat ---------- */

// O Gmail pode ter vários frames do Chat: a lista de conversas pode estar num e a
// conversa aberta em outro. Juntamos os dois.
function liveFrames() {
  const out = [];
  for (const [key, f] of chatFrames) {
    if (Date.now() - f.at > 120000) chatFrames.delete(key);
    else out.push(f);
  }
  return out;
}
function listFrame() {
  return liveFrames().sort((a, b) => (b.state.convs || []).length - (a.state.convs || []).length)[0] || null;
}
function openFrame() {
  return liveFrames()
    .filter((f) => f.state.open && (f.state.open.messages || []).length)
    .sort((a, b) => b.at - a.at)[0] || null;
}
// E-mail da conta: o título da aba do Gmail é "… - fulano@empresa.com - … Mail".
let selfEmail = "";
async function updateSelfEmail() {
  const list = listFrame();
  if (!list) return;
  try {
    const tab = await chrome.tabs.get(list.tabId);
    const m = (tab.title || "").match(/[\w.+-]+@[\w-]+(\.[\w-]+)+/);
    if (m) selfEmail = m[0].toLowerCase();
  } catch (_) {}
}

function mergedChat() {
  const list = listFrame();
  const open = openFrame();
  let openState = open ? open.state.open : null;
  if (openState && selfEmail) {
    openState = {
      ...openState,
      messages: (openState.messages || []).map((m) => ({
        ...m,
        me: m.me || (m.email || "").toLowerCase() === selfEmail,
      })),
    };
  }
  return { convs: list ? list.state.convs : [], open: openState };
}

// Portas dos frames do Chat ("aba:frame"; na página oculta a aba é "bg").
const ports = new Map();
chrome.runtime.onConnect.addListener((p) => {
  if (!p.name.startsWith("gchat")) return;
  const fid = p.name.split(":")[1];
  const key = p.sender.tab ? `${p.sender.tab.id}:${p.sender.frameId}` : `bg:${fid}`;
  ports.set(key, p);
  p.onDisconnect.addListener(() => { if (ports.get(key) === p) ports.delete(key); });
});
// frames da página oculta chegam sem frameId: usamos o documentId
function frameKey(sender) {
  return sender.frameId != null ? sender.frameId : sender.documentId || "?";
}
const send = (f, cmd) => {
  const p = ports.get(`${f.tabId ?? "bg"}:${f.frameId}`);
  if (p) { try { p.postMessage({ type: "gchat-cmd", cmd }); return; } catch (_) {} }
  if (f.tabId != null) chrome.tabs.sendMessage(f.tabId, { type: "gchat-cmd", cmd }, { frameId: f.frameId }).catch(() => {});
};

// Abre o Chat numa aba (quando o Chat só está na página oculta, não há aba para mostrar).
async function showChatTab(id) {
  const url = "https://mail.google.com/mail/u/0/#chat/" + (id && /^(dm|space)\/[\w-]+$/.test(id) ? id : "home");
  const [tab] = await chrome.tabs.query({ url: "https://mail.google.com/*" });
  if (tab) return focusTab(tab.id);
  const wins = await chrome.windows.getAll();
  if (wins.length) {
    const t = await chrome.tabs.create({ url, windowId: wins[0].id });
    await chrome.windows.update(t.windowId, { focused: true });
  } else {
    await chrome.windows.create({ url, focused: true });
  }
}

async function runChat(cmd) {
  const list = listFrame();
  if (!list) return;
  if (cmd.cmd === "show") return list.tabId != null ? focusTab(list.tabId) : showChatTab();
  if (cmd.cmd === "probe") {
    // todos os frames do Chat respondem; juntamos e mandamos uma vez
    probes = [];
    for (const f of liveFrames()) send(f, cmd);
    setTimeout(() => post("/probe", { frames: probes }).catch(() => {}), 2500);
    return;
  }
  // abrir: muda o endereço do Gmail (frame de cima da aba)
  // aba do Gmail: muda o endereço; página oculta: clica no item da lista
  const openTop = () =>
    list.tabId != null ? send({ tabId: list.tabId, frameId: 0 }, { cmd: "open", id: cmd.id }) : send(list, { cmd: "open", id: cmd.id });
  if (cmd.cmd === "open") return openTop();
  // huddle: entrar pelo botão do item na lista; sair pelo botão da conversa aberta
  if (cmd.cmd === "huddle-join") {
    // entrar num huddle precisa de uma janela (microfone, câmera): abre o espaço numa aba
    if (list.tabId == null) return showChatTab(cmd.id);
    focusTab(list.tabId);
    return send(list, cmd);
  }
  if (cmd.cmd === "huddle-leave") {
    for (const f of liveFrames()) if (f.state.open && f.state.open.id === cmd.id) send(f, cmd);
    return;
  }
  // enviar: no frame em que essa conversa está aberta; se não estiver, abre e espera
  const frameWith = () =>
    liveFrames().find((f) => f.state.open && f.state.open.id === cmd.id) || null;
  let target = frameWith();
  if (!target) {
    openTop();
    for (let i = 0; i < 10 && !target; i++) {
      await new Promise((r) => setTimeout(r, 400));
      target = frameWith();
    }
  }
  if (target) send(target, cmd);
}
let probes = [];

/* ---------- comandos da ilha ---------- */

let chatPostedAt = 0;
async function postChat() {
  chatPostedAt = Date.now();
  if (!selfEmail) await updateSelfEmail();
  await post("/gchat", mergedChat());
}

async function poll() {
  // reenvia o Chat de vez em quando: a ilha pode ter reiniciado (aba do Gmail em segundo
  // plano manda pouco, porque o Chrome limita os timers dela)
  if (liveFrames().length && Date.now() - chatPostedAt > 5000) postChat().catch(() => {});
  try {
    // estado da extensão (a ilha registra no log quando muda): ajuda a achar problemas
    const status = {
      version: chrome.runtime.getManifest().version,
      frames: liveFrames().map((f) => `${f.tabId ?? "bg"}:${f.frameId}:${(f.state.convs || []).length}${f.state.open ? "+open" : ""}`),
      ports: [...ports.keys()],
      offscreen: lastOffscreen,
      diag: lastDiag,
      gmail: gmailDiag,
    };
    const { meet = [], gchat = [], gmail_labels, gmail_refresh } = await post("/poll", status);
    if (Array.isArray(gmail_labels) && gmail_labels.length && JSON.stringify(gmail_labels) !== JSON.stringify(gmailLabels)) {
      gmailLabels = gmail_labels;
      pollGmail();
    }
    if (gmail_refresh) pollGmail();
    if (meet.length) { const best = current(); for (const c of meet) await runMeet(c, best); }
    for (const c of gchat) await runChat(c);
  } catch (_) {
    // ilha fechada
  }
}
// Chamar uma API da extensão a cada 20 s mantém o service worker vivo.
setInterval(poll, 1000);
setInterval(() => chrome.runtime.getPlatformInfo(() => {}), 20000);

/* ---------- mensagens das abas ---------- */

chrome.runtime.onMessage.addListener((msg, sender) => {
  if (!msg) return;
  // frames da página oculta não têm aba: só o Chat vem de lá
  if (!sender.tab) {
    if (msg.type === "gchat-state") {
      const fk = msg.fid || frameKey(sender);
      chatFrames.set(`bg:${fk}`, { tabId: null, frameId: fk, state: msg.state, at: Date.now() });
      postChat().catch(() => {});
    } else if (msg.type === "gchat-probe") probes.push(msg.probe);
    else if (msg.type === "gchat-diag") lastDiag = msg.info;
    return;
  }
  if (msg.type === "meet-state") {
    tabs.set(sender.tab.id, { state: msg.state, at: Date.now() });
    pushMeet();
  } else if (msg.type === "gchat-state") {
    const key = `${sender.tab.id}:${sender.frameId}`;
    chatFrames.set(key, { tabId: sender.tab.id, frameId: sender.frameId, state: msg.state, at: Date.now() });
    postChat().catch(() => {});
  } else if (msg.type === "gchat-probe") {
    probes.push(msg.probe);
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  if (tabs.delete(tabId)) pushMeet();
  for (const key of [...chatFrames.keys()]) if (key.startsWith(`${tabId}:`)) chatFrames.delete(key);
});

/* ---------- atualização automática ----------
   Extensão sem compactação: os arquivos ficam em ~/Documentos/dynamic-island-extension.
   Quando a versão do manifest no disco muda, a extensão se recarrega sozinha e injeta os
   scripts de novo nas abas já abertas (sem precisar clicar em ↻ em chrome://extensions). */

async function checkUpdate() {
  try {
    const res = await fetch(chrome.runtime.getURL("manifest.json"), { cache: "no-store" });
    const disk = await res.json();
    if (disk.version !== chrome.runtime.getManifest().version) chrome.runtime.reload();
  } catch (_) {
    // arquivo sendo copiado: tenta de novo
  }
}
setInterval(checkUpdate, 5000);

async function injectIntoOpenTabs() {
  const jobs = [
    { url: "https://meet.google.com/*", file: "content.js", allFrames: false },
    { url: "https://mail.google.com/*", file: "chat.js", allFrames: true },
    { url: "https://chat.google.com/*", file: "chat.js", allFrames: true },
  ];
  for (const job of jobs) {
    for (const tab of await chrome.tabs.query({ url: job.url })) {
      chrome.scripting
        .executeScript({ target: { tabId: tab.id, allFrames: job.allFrames }, files: [job.file] })
        .catch(() => {});
    }
  }
}
chrome.runtime.onInstalled.addListener(injectIntoOpenTabs);

/* ---------- Chat sem aba aberta ----------
   Uma página oculta (offscreen) carrega o Google Chat num iframe. O Google proíbe ser
   carregado em iframe (X-Frame-Options e CSP frame-ancestors); uma regra de sessão tira
   esses cabeçalhos só das respostas que vão para frames sem aba, ou seja, a nossa página. */

let lastOffscreen = "ainda não";
let lastDiag = "";
async function ensureOffscreenChat() {
  try {
    await chrome.declarativeNetRequest.updateSessionRules({
      removeRuleIds: [1],
      addRules: [{
        id: 1,
        priority: 1,
        action: {
          type: "modifyHeaders",
          // o Google recusa (403) quando vê que é um iframe de outro site
          requestHeaders: [
            { header: "sec-fetch-dest", operation: "set", value: "document" },
            { header: "sec-fetch-site", operation: "set", value: "none" },
          ],
          responseHeaders: [
            { header: "x-frame-options", operation: "remove" },
            { header: "content-security-policy", operation: "remove" },
          ],
        },
        condition: {
          requestDomains: ["chat.google.com"],
          resourceTypes: ["sub_frame"],
          tabIds: [chrome.tabs.TAB_ID_NONE],
        },
      }],
    });
    if (!(await chrome.offscreen.hasDocument())) {
      await chrome.offscreen.createDocument({
        url: "offscreen.html",
        reasons: ["DOM_SCRAPING"],
        justification: "Manter o Google Chat lido pela Dynamic Island sem janela aberta.",
      });
    }
    lastOffscreen = "ok";
  } catch (e) {
    lastOffscreen = "erro: " + String((e && e.message) || e).slice(0, 200);
  }
}
ensureOffscreenChat();
chrome.runtime.onStartup.addListener(ensureOffscreenChat);
setInterval(ensureOffscreenChat, 60000);

/* ---------- Gmail por marcador ----------
   O Gmail tem um feed Atom por marcador com os e-mails NÃO LIDOS (até 20), que funciona
   com o login do Chrome em contas do Google Workspace. Lemos os marcadores que a ilha
   pede (config.json, "gmail": { "labels": [...] }) a cada minuto e mandamos para /gmail.
   Não depende da caixa de entrada: e-mails arquivados por filtro também aparecem. */

let gmailLabels = ["github/deploy", "github/atribuicao", "github/review", "github/mencao"];
let gmailDiag = "";
const decode = (s) =>
  (s || "")
    .replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, "$1")
    .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&#39;/g, "'")
    .replace(/&amp;/g, "&").trim();
const tag = (xml, name) => { const m = xml.match(new RegExp(`<${name}[^>]*>([\\s\\S]*?)</${name}>`)); return m ? decode(m[1]) : ""; };

// marcador aninhado "github/deploy": o feed aceita a barra codificada ou trocada por "-"
async function fetchLabel(label) {
  const variants = [encodeURIComponent(label), label.replace(/\//g, "-")];
  for (const v of variants) {
    try {
      const res = await fetch(`https://mail.google.com/mail/u/0/feed/atom/${v}`, { credentials: "include", cache: "no-store" });
      if (!res.ok) { gmailDiag = `${label}: HTTP ${res.status}`; continue; }
      const xml = await res.text();
      if (!xml.includes("<feed")) { gmailDiag = `${label}: sem feed (login?)`; continue; }
      const title = tag(xml, "title");
      // marcador inexistente: o Gmail devolve o feed da caixa de entrada
      if (!title.toLowerCase().includes(label.split("/").pop().toLowerCase())) { gmailDiag = `${label}: título "${title.slice(0, 60)}"`; continue; }
      const items = [...xml.matchAll(/<entry>([\s\S]*?)<\/entry>/g)].map(([, e]) => ({
        id: (e.match(/message_id=([0-9a-f]+)/) || [])[1] || tag(e, "id"),
        title: tag(e, "title"),
        summary: tag(e, "summary").slice(0, 300),
        author: tag(tag(e, "author") ? e.match(/<author>([\s\S]*?)<\/author>/)[1] : "", "name"),
        link: decode((e.match(/<link[^>]*href="([^"]+)"/) || [])[1] || ""),
        time: tag(e, "issued") || tag(e, "modified"),
      }));
      gmailDiag = "ok";
      return { label, count: parseInt(tag(xml, "fullcount") || "0", 10) || items.length, items };
    } catch (e) {
      gmailDiag = `${label}: ${String(e).slice(0, 80)}`;
    }
  }
  return { label, count: 0, items: [], error: gmailDiag };
}

async function pollGmail() {
  const labels = [];
  for (const l of gmailLabels) labels.push(await fetchLabel(l));
  post("/gmail", { labels }).catch(() => {});
}
setInterval(pollGmail, 60000);
setTimeout(pollGmail, 3000);

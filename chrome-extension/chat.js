// Lê o Google Chat (no Gmail ou em chat.google.com) e manda para a Dynamic Island:
// lista de conversas com não lidas e as mensagens da conversa aberta. Executa os
// comandos da ilha: abrir uma conversa e enviar uma mensagem nela.
//
// O Chat roda em iframes dentro do Gmail; este script entra em todos os frames e só
// reporta onde encontra a interface do Chat. O DOM do Google muda com frequência, então
// usamos atributos estáveis (data-group-id, data-message-id, role, aria-label).
"use strict";

// ID deste frame (os frames da página oculta não têm aba nem frameId para o background)
const FRAME_ID = Math.random().toString(36).slice(2, 10);
const clean = (t) => (t || "").replace(/\s+/g, " ").trim();
const label = (el) => (el && el.getAttribute && el.getAttribute("aria-label")) || "";
const UNREAD = /não lid|nao lid|unread|nova mensagem|new message/i;
// huddle ("reunião rápida") ativo num espaço: o item da lista ganha o botão "Participar"
const HUDDLE_JOIN = /participar da reunião rápida|entrar na reunião rápida|join huddle|participar do huddle/i;
const HUDDLE_LEAVE = /sair da reunião rápida|leave huddle|sair do huddle/i;
const huddleJoinButton = (el) => [...el.querySelectorAll("button[aria-label]")].find((b) => HUDDLE_JOIN.test(label(b)));
const huddleLeaveButton = () => [...document.querySelectorAll("button[aria-label], [role='switch'][aria-label]")].find((b) => HUDDLE_LEAVE.test(label(b)));

/* ---------- leitura ---------- */

function conversationItems() {
  // Itens da barra lateral: span[role=listitem][data-group-id="dm/..." ou "space/..."].
  // A lista pode estar fora da tela (aba em segundo plano), então não exigimos tamanho.
  const seen = new Set();
  const items = [];
  for (const el of document.querySelectorAll("[role='listitem'][data-group-id]")) {
    const id = el.getAttribute("data-group-id");
    if (!id || seen.has(id) || !/^(dm|space)\//.test(id)) continue;
    seen.add(id);
    items.push({ id, el });
  }
  return items;
}

const timeFmt = new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit" });
const dayFmt = new Intl.DateTimeFormat("pt-BR", { day: "2-digit", month: "short" });

function readConversation({ id, el }) {
  // nome: primeiro span dentro de span[jsname=dfY7oc]; textContent funciona mesmo sem render
  const nameEl = el.querySelector("[jsname='dfY7oc'] > span") || el.querySelector("[role='link'] span");
  const name = clean(nameEl ? nameEl.textContent : "") || id;
  // não lida: o Chat deixa o nome em negrito (e às vezes tem um aria-label "não lida")
  let unread = 0;
  const badge = [...el.querySelectorAll("[aria-label]")].map(label).find((l) => UNREAD.test(l));
  if (badge) unread = parseInt((badge.match(/\d+/) || ["1"])[0], 10) || 1;
  else if (nameEl && parseInt(getComputedStyle(nameEl).fontWeight, 10) >= 600) unread = 1;
  const ms = parseInt(el.getAttribute("data-display-timestamp") || "0", 10);
  let time = "";
  if (ms) {
    const d = new Date(ms);
    time = d.toDateString() === new Date().toDateString() ? timeFmt.format(d) : dayFmt.format(d);
  }
  return { id, name, unread, last: "", time, at: ms, huddle: !!huddleJoinButton(el) };
}

function messageText(group) {
  // copia a mensagem e tira cabeçalho (autor e hora), reações, dicas e botões
  const copy = group.cloneNode(true);
  copy.querySelectorAll(
    "[role='heading'], [role='tooltip'], [role='list'], [role='progressbar'], button, [role='button'], [aria-hidden='true']"
  ).forEach((el) => el.remove());
  // blocos (div, p, li) viram espaço, senão o texto de cartões sai grudado
  copy.querySelectorAll("div, p, li, br").forEach((el) => el.after(document.createTextNode(" ")));
  // o Chat repete a data e a hora no fim (texto para leitor de tela): "…, 9 de nov., 16:37,"
  return clean(copy.textContent)
    .replace(/,\s*((hoje|ontem|today|yesterday|\d{1,2} de [^,]{3,12}|[a-zç]{3,9}\.?),\s*)?\d{1,2}:\d{2},\s*$/i, "")
    .trim();
}

function openConversation() {
  // conversa aberta: div[role=main][data-group-id] (aria-label = nome da conversa)
  const main = document.querySelector("[role='main'][data-group-id]");
  if (!main) return null;
  const groups = [...main.querySelectorAll("[role='group'][data-id]")];
  const messages = [];
  let lastWho = "";
  let lastEmail = "";
  for (const g of groups.slice(-40)) {
    const head = g.querySelector("[role='heading'][data-name], [data-message-id][data-name]");
    // o Chat mostra "Você" no cabeçalho das suas mensagens; o background confirma pelo e-mail
    const headText = clean(head ? head.textContent : "");
    const me = /^(você|you)(?![a-zà-ú])/i.test(headText);
    const who = (head && head.getAttribute("data-name")) || lastWho;
    const email = (head && head.getAttribute("data-hovercard-id")) || lastEmail;
    lastWho = who;
    lastEmail = email;
    const tsEl = g.querySelector("[data-absolute-timestamp]");
    const ms = tsEl ? parseInt(tsEl.getAttribute("data-absolute-timestamp"), 10) : 0;
    const text = messageText(g);
    if (!text) continue;
    messages.push({ who, email, me, text: text.slice(0, 2000), time: ms ? timeFmt.format(new Date(ms)) : "" });
  }
  return {
    id: main.getAttribute("data-group-id"),
    name: clean(label(main)),
    messages,
    in_huddle: !!huddleLeaveButton(),
  };
}

function groupFromUrl() {
  const m = (location.href + " " + location.hash).match(/(dm|space)\/([A-Za-z0-9_-]+)/);
  return m ? `${m[1]}/${m[2]}` : null;
}

function composer() {
  return document.querySelector("div[role='textbox'][contenteditable='true'], div[contenteditable='true'][aria-label]");
}

function readState() {
  const convs = conversationItems()
    .map(readConversation)
    .sort((a, b) => b.at - a.at)
    .slice(0, 40);
  const open = openConversation();
  if (!convs.length && !open) return null; // este frame não é o Chat
  return { convs, open };
}

/* ---------- comandos ---------- */

async function openById(id) {
  // no Gmail, o jeito confiável é mudar o endereço (#chat/dm/... ou #chat/space/...)
  if (window === top && location.host === "mail.google.com") {
    if (/^(dm|space)\/[A-Za-z0-9_-]+$/.test(id)) location.hash = `#chat/${id}`;
    return true;
  }
  const item = conversationItems().find((c) => c.id === id);
  if (!item) return false;
  (item.el.querySelector("a, [role='link'], [role='button']") || item.el).click();
  return true;
}

async function send(id, text) {
  // o background só manda "send" para o frame em que a conversa já está aberta
  if (id && (openConversation() || {}).id !== id) return;
  const box = composer();
  if (!box || !text) return;
  box.focus();
  document.execCommand("insertText", false, text);
  await new Promise((r) => setTimeout(r, 120));
  const sendBtn = [...document.querySelectorAll("button[aria-label], [role='button'][aria-label]")].find((b) =>
    /^(enviar|send)( mensagem| message)?$/i.test(clean(label(b)))
  );
  if (sendBtn && !sendBtn.disabled) sendBtn.click();
  else box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
}

/* Diagnóstico: estrutura da página (sem o texto das mensagens) para ajustar os seletores. */
function probe() {
  const out = [];
  const pick = "[data-group-id],[data-message-id],[data-member-id],[data-name],[role],[contenteditable],[aria-label]";
  for (const el of [...document.querySelectorAll(pick)].slice(0, 1500)) {
    const attrs = {};
    for (const a of el.attributes) {
      if (a.name.startsWith("data-") || ["role", "aria-label", "aria-selected", "contenteditable", "jsname"].includes(a.name)) {
        attrs[a.name] = a.value.slice(0, a.name === "aria-label" ? 80 : 40);
      }
    }
    out.push({ tag: el.tagName.toLowerCase(), attrs, depth: depthOf(el), textLen: (el.innerText || "").length });
  }
  return { url: location.origin + location.pathname, frame: window !== top, count: out.length, nodes: out };
}
function depthOf(el) { let d = 0; while ((el = el.parentElement)) d++; return d; }

/* ---------- envio para o background ---------- */

let lastSent = "";
let lastAt = 0;
let trailing = 0;
function report(force) {
  if (!force && Date.now() - lastAt < 700) {
    // garante um envio depois da rajada de mudanças
    if (!trailing) trailing = setTimeout(() => { trailing = 0; report(false); }, 800);
    return;
  }
  let state;
  try { state = readState(); } catch (e) { return; }
  if (!state) {
    // sem interface do Chat neste frame: conta o que há aqui (para diagnóstico)
    if (Date.now() - (window.__diagAt || 0) > 10000) {
      window.__diagAt = Date.now();
      try {
        chrome.runtime.sendMessage({
          type: "gchat-diag",
          info: `${location.host}${location.pathname.slice(0, 30)} t=${document.title.slice(0, 40)} f=${document.querySelectorAll("iframe").length} n=${document.getElementsByTagName("*").length}`,
        });
      } catch (_) {}
    }
    return;
  }
  const json = JSON.stringify(state);
  if (!force && json === lastSent && Date.now() - lastAt < 20000) return;
  lastSent = json;
  lastAt = Date.now();
  try {
    chrome.runtime.sendMessage({ type: "gchat-state", state, fid: FRAME_ID });
  } catch (_) {
    observer.disconnect();
    clearInterval(timer);
  }
}

// Comandos chegam por uma porta (funciona também nos frames da página oculta, que não
// têm aba) e, por compatibilidade, por mensagem de aba.
function onCommand(msg) {
  if (!msg || msg.type !== "gchat-cmd") return;
  const c = msg.cmd || {};
  if (c.cmd === "open") openById(c.id).then(() => setTimeout(() => report(true), 600));
  else if (c.cmd === "huddle-join") {
    const item = conversationItems().find((x) => x.id === c.id);
    const b = item && huddleJoinButton(item.el);
    if (b) b.click();
    setTimeout(() => report(true), 1500);
  } else if (c.cmd === "huddle-leave") {
    const b = huddleLeaveButton();
    if (b && (openConversation() || {}).id === c.id) b.click();
    setTimeout(() => report(true), 1500);
  }
  else if (c.cmd === "send") send(c.id, String(c.text || "").slice(0, 4000)).then(() => setTimeout(() => report(true), 600));
  else if (c.cmd === "probe" && readState()) chrome.runtime.sendMessage({ type: "gchat-probe", probe: probe() });
}
chrome.runtime.onMessage.addListener(onCommand);
let port = null;
function connectPort() {
  try {
    port = chrome.runtime.connect({ name: "gchat:" + FRAME_ID });
    port.onMessage.addListener(onCommand);
    // o service worker reinicia de vez em quando: reconecta
    port.onDisconnect.addListener(() => { port = null; setTimeout(connectPort, 1000); });
  } catch (_) {
    port = null; // extensão recarregada: este script ficou órfão
  }
}
connectPort();

// Mudanças no DOM (mensagem nova) reportam na hora; o intervalo é só uma rede de segurança
// (abas em segundo plano têm timers limitados pelo Chrome).
const observer = new MutationObserver(() => report(false));
observer.observe(document.documentElement, { subtree: true, childList: true, characterData: true });
const timer = setInterval(() => report(false), 3000);
setTimeout(() => report(true), 1500);

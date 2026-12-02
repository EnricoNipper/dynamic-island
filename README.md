# Dynamic Island (Linux)

Ilha dinâmica no topo da tela para Linux com Wayland (feita e testada no Pop!_OS 24.04 com
COSMIC), inspirada no TwoCode. Referências em `docs/referencias.md`.

## Como funciona

- `src/main.rs`: janela GTK3 transparente presa no topo pelo wlr-layer-shell, por cima do
  painel, com uma WebView (WebKitGTK via `wry`). Só a área da ilha recebe o mouse; o resto
  deixa o clique passar. A interface informa essa área pela mensagem IPC `hit`.
- `ui/`: a ilha em HTML/CSS/JS, embutida no binário.
  - Mola para abrir e fechar (resposta 0,42 s e amortecimento 0,8 ao abrir; 1,0 ao fechar).
  - Vidro que muda de cor devagar até a cor da aba (Claude laranja, Focus roxo).
  - Abas: Home (três cards), Claude e Música (por enquanto vazias), Focus (Pomodoro com
    régua de 1 a 60 min).

## Dependências

```bash
sudo apt install libgtk-3-dev libwebkit2gtk-4.1-dev libgtk-layer-shell-dev \
  libsoup-3.0-dev libjavascriptcoregtk-4.1-dev pkg-config
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

## Rodar

```bash
cargo run                      # fechada; passe o mouse ou clique para abrir
cargo run -- --expand=focus    # já aberta numa aba (home, claude, music, meet, focus)
cargo run -- --simulate-reminder  # lembrete de teste: notificação + ilha âmbar
ISLAND_DEVTOOLS=1 cargo run    # com o inspetor da WebView
tools/shot.sh focus            # abre, tira screenshot e recorta a ilha
```

## Configuração e segredos

Dois arquivos em `~/.config/dynamic-island/`, nenhum deles no git:

- `.env`: segredos (endereço iCal, tokens do Slack, Client ID do Spotify). Copie
  `.env.example` e preencha. Variáveis do ambiente do processo valem mais que o arquivo;
  com `cargo run`, um `./.env` na pasta do projeto também é lido.
- `config.json`: preferências (meta de água, hábitos, limites do PC, textos rápidos).
  Veja `config.example.json`. Os campos antigos de segredo (`calendar_ics`,
  `slack.user_token`, `slack.app_token`, `spotify.client_id`) ainda funcionam, mas o
  `.env` tem prioridade.

O token do Spotify, gerado no login, fica em `~/.config/dynamic-island/spotify-token.json`
(permissão 600).

## Meet e agenda (aba MEET)

A aba mostra a call do Google Meet em que você está (nome, tempo, pessoas, microfone,
câmera, sair e ir para a aba) e as próximas reuniões do Google Agenda com botão Entrar.
Na call, a ilha fechada mostra o tempo e um ícone quando o microfone está mudo.

**Call ao vivo: extensão do Chrome (`chrome-extension/`)**

1. Abra `chrome://extensions` e ligue o "Modo do desenvolvedor".
2. "Carregar sem compactação" e escolha a pasta `chrome-extension/`.
3. Recarregue as abas do Meet que já estavam abertas.

A extensão lê a aba do Meet e conversa com a ilha em `127.0.0.1:47823`. A ilha só aceita
pedidos com o Origin da extensão (`chrome-extension://klopfhghminldaidgleabcoaoobfnhac`,
fixado pelo campo `key` do manifest).

**Agenda: endereço iCal secreto**

1. No Google Agenda: Configurações → sua agenda → "Integrar agenda" →
   "Endereço secreto no formato iCal". Copie.
2. Em `~/.config/dynamic-island/.env`:

   ```bash
   ISLAND_CALENDAR_ICS=https://calendar.google.com/calendar/ical/.../basic.ics
   ```

   Aceita vários endereços separados por espaço. A ilha atualiza a cada 5 minutos,
   expande reuniões recorrentes e esconde convites recusados e eventos de dia inteiro.

O endereço secreto dá acesso de leitura à agenda: não coloque no repositório.

## Google Chat e Slack (abas CHAT e SLACK)

As duas abas mostram as conversas recentes com não lidas, as mensagens da conversa e um
campo para responder. A cápsula fechada mostra o total de não lidas.

**Google Chat:** a extensão do Chrome (`chat.js`) lê o Chat do Gmail
(`mail.google.com`, aba Chat) e digita as respostas na conversa. Deixe uma aba do Gmail
aberta. Para ajustar os seletores, o comando `probe` grava a estrutura da página (sem o
texto das mensagens) em `$XDG_RUNTIME_DIR/island-gchat-probe.json`.

**Slack:** usa a API do Slack com Socket Mode.

1. Em https://api.slack.com/apps: Create New App → From a manifest → escolha o
   workspace → cole `docs/slack-app-manifest.json`.
2. Install to Workspace (pode precisar de aprovação do admin).
3. OAuth & Permissions → copie o **User OAuth Token** (`xoxp-...`).
4. Basic Information → App-Level Tokens → Generate, com o escopo `connections:write`
   → copie o token (`xapp-...`).
5. Em `~/.config/dynamic-island/.env`:

   ```bash
   ISLAND_SLACK_USER_TOKEN=xoxp-...
   ISLAND_SLACK_APP_TOKEN=xapp-...
   ```

   E, se quiser, no `config.json`: `{ "slack": { "channels": ["general", "random"] } }`.
   `channels` escolhe os canais que aparecem sempre, com todas as mensagens. Sem a
   lista, aparecem todos os canais de que você participa. Nos outros canais, só as
   menções a você.

A ilha recebe em tempo real DMs, grupos e menções a você em canais. Abrir uma conversa
na ilha marca como lida no Slack; responder envia como você.

## Tudo em segundo plano

- A ilha roda como serviço do systemd do usuário (`~/.config/systemd/user/dynamic-island.service`,
  ligado ao `graphical-session.target`): sobe no login e reinicia se cair.
  `systemctl --user restart dynamic-island` reinicia; o log sai em
  `journalctl --user -u dynamic-island`.
- Ela abre Spotify (`--minimized`), Chrome (`--no-startup-window`) e Slack (`--startup`)
  sem janela, e reabre escondido se algum fechar. O botão **+** da barra de abas lista
  os apps: **Abrir** mostra a janela; **×** encerra e a ilha para de reabrir até você
  clicar em Abrir (ou até o próximo login). `"apps": { "slack": false }` no config.json
  tira um app da lista.
- A extensão tem a permissão `background` (o Chrome continua rodando sem janela) e uma
  página oculta (`offscreen.html`) com o Google Chat num iframe, então o Chat funciona
  sem nenhuma aba aberta. Entrar num huddle abre o espaço numa janela.

## Tarefas, timers, notas, PC e Claude Code

- **TAREFAS**: escreva do seu jeito; “em 30 min”, “às 15h”, “15:30”, “hoje 18h”,
  “amanhã 9h” viram lembrete (aviso 10 min antes e na hora, com **Feito** e **+10 min**).
  O botão redondo troca a prioridade (normal, `!` alta, `!!` urgente). Tarefas com
  horário aparecem também na agenda da aba MEET. À direita, os hábitos do dia
  (`"habits": ["Exercício", "Leitura"]`) e o lembrete de pausa: depois de
  `"breaks": { "every_min": 50 }` minutos mexendo no PC sem parar (`0` desliga); ficar
  5 min parado conta como pausa. Estado em `~/.local/state/dynamic-island/tasks.json`.
- **FOCUS**: além do Pomodoro, timers com nome (“pizza”, 10 min) que correm na cápsula
  fechada e tocam um som ao acabar.
- **NOTAS**: histórico do que você copiou (só na memória, sem senhas marcadas pelo
  gerenciador de senhas; `"clipboard": false` desliga), textos rápidos
  (`"snippets": { "Pix": "..." }`, um clique copia) e notas (Enter salva, clique edita).
- **PC**: CPU, memória, temperatura, bateria, disco e os programas que mais pesam.
  Avisa quando passa dos limites (`"system": { "temp_c": 90, "mem_pct": 90,
  "battery_pct": 15, "disk_pct": 95 }`) e mostra o alerta na cápsula.
- **MÚSICA**: o botão de aparelho escolhe onde tocar: Spotify Connect (celular, caixa)
  ou a saída de áudio do PC.
- **CLAUDE**: cada sessão do Claude Code com o pedido, a ferramenta em uso e as fases
  READ → EDIT → TEST → DONE. Na cápsula: tempo trabalhando, “precisa de você” (âmbar)
  ou “pronto”. Notificação quando ele pede permissão ou termina uma tarefa de mais de
  30 s. Instale os hooks uma vez com `tools/install-claude-hooks.sh` (faz backup de
  `~/.claude/settings.json`; `--remove` desfaz). Os eventos chegam pelo socket
  `$XDG_RUNTIME_DIR/dynamic-island-claude.sock`.
- **Tela cheia**: a ilha some do monitor com janela em tela cheia (jogos, vídeos) e volta
  quando você sai. `"hide_fullscreen": false` desliga.
- **Olhos**: seguem o mouse, olham para os lados, ficam felizes (timer, tarefa feita,
  meta de água), arregalados (mensagem nova, Claude pedindo algo) e cochilam depois de
  5 min sem você mexer no PC.

## Etapas

1. Ilha base: janela, mola, cabeçalho, abas, vidro, Home e Focus. **(feito)**
2. Aba Claude: hook + socket local, olhos, timer, status, prompt, diff, fases.
3. Permissão na ilha (`PermissionRequest`), som e notificação ao terminar.
4. Música (MPRIS), letra sincronizada e as outras abas.

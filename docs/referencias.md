# Referências

Ilha dinâmica para Linux (Pop!_OS 24.04, COSMIC, Wayland), inspirada no TwoCode.
Arquivos de apoio em `docs/referencias/twocode/`.

## TwoCode (referência principal de visual e comportamento)

- Site: https://twocode.nl · Download: https://twocode.nl/download/ (só `TwoCode-Setup.exe`)
- Só Windows 10/11, pago (€9,99 uma vez), código fechado. O repo `levon-z/TwoCode` no
  GitHub não existe mais (404).
- Usar apenas como referência visual e de comportamento. Não copiar marca, nome nem o
  personagem Robo; não descompilar o app.
- Vídeo analisado: https://www.instagram.com/p/DfmGp5ZSFKK/ (cópia em `reel.mp4`, 10 s).

### Estados e telas

1. **Fechada:** cápsula escura colada no topo, só com dois olhos (pontos brancos).
2. **Abrindo:** cresce para baixo ao passar o mouse, com animação de mola.
3. **Cabeçalho (todas as abas):** `SUN 01 NOV / 6°` à esquerda, indicador de estado no
   centro (dois pontinhos laranja), hora e `•••` à direita.
4. **Barra de abas (embaixo):** `+` à esquerda, ícones no centro, volume à direita.
   A aba ativa vira pílula com ícone e nome; as outras ficam só no ícone. Passar o
   mouse num ícone mostra o nome (tooltip).
5. **Home:** três cards lado a lado.
   - Claude: timer `0:01`, "Editing", fundo laranja.
   - Música (maior): arte do álbum, título, artista, botão pausa.
   - Focus: `25:00`, "Ready", botão play, fundo roxo.
6. **Music:** capa à esquerda e o vidro inteiro com a cor dela. À direita: "título ·
   artista", verso atual da letra grande, próximo verso menor, tempo decorrido e
   restante (`0:41` / `-2:34`), anterior / pausa / próxima, botão de saída de áudio.
7. **Claude:** olhos, timer desde o prompt, status (`EDITING`), último prompt, card de
   diff com nome do arquivo e `+1 -1`, barra de fases READ → EDIT → TEST → DONE.
   Ilha laranja.
8. **Focus:** `25:00` grande, "Done at 10:17 AM", botão Start, régua de 0 a 60 min para
   escolher o tempo. Ilha roxa.

### Efeito de vidro (trecho mostrado no vídeo, Canvas 2D)

```js
// the glass takes the colour of what plays
const k = 1 - Math.pow(0.94, dt / 16.7);
rgb = rgb.map((v, i) => v + (target[i] - v) * k);
glow += ((target === QUIET ? 0.45 : 1) - glow) * k;

// what is behind it, blurred
if (seeThrough > 0 && behind) {
  ctx.globalAlpha = Math.min(seeThrough, light);
  ctx.drawImage(behind, 0, 0, innerWidth, innerHeight);
}

// light coming up through the glass
const up = ctx.createRadialGradient(cx, h * 1.32, 0, cx, h * 1.32, rad);
up.addColorStop(0, rgba(rgb, 0.55 * glow));
```

- A cor anda uma fração `k` por quadro até a cor alvo, com o passo ajustado ao tempo
  entre quadros (suave em 60 Hz ou 144 Hz).
- Cor alvo: capa da música, laranja (Claude), roxo (Focus). Sem nada ativo, o brilho cai
  para 45%.
- Fundo borrado atrás da ilha, com transparência.
- Luz subindo pelo vidro: gradiente radial com centro abaixo da borda inferior.
- No Wayland um app não pode capturar a tela para borrar; pedir blur ao compositor ou
  usar vidro translúcido com o brilho colorido.

## Como ligar com as IAs (padrão do notch-island, MIT)

https://github.com/MANISH007700/notch-island

```
Claude Code / Codex / Kiro --hooks--> island-hook --JSON--> socket local --> ilha
                                          ^                                   |
                                          +-------- allow / deny <------------+
```

- Hooks do Claude Code em `~/.claude/settings.json`
  (docs: https://code.claude.com/docs/en/hooks). Codex em `~/.codex/hooks.json`.
- Só `PermissionRequest` espera resposta (`hookSpecificOutput.decision`); o resto é
  enviado sem esperar.
- Se a ilha não estiver rodando, o hook sai na hora e o agente segue normal.
- Ao abrir, ler `~/.claude/sessions/` para achar sessões já em andamento.

### Mapeamento dos dados da aba Claude

| Elemento | Origem |
|---|---|
| Timer | hora do `UserPromptSubmit` |
| Status (READING / EDITING / RUNNING) | `PreToolUse`: `Read`, `Edit`/`Write`, `Bash` |
| Prompt | campo `prompt` do `UserPromptSubmit` |
| Diff | `old_string`/`new_string` do `Edit`, `content` do `Write` |
| Fases READ/EDIT/TEST/DONE | inferidas da sequência de ferramentas; `Stop` = DONE |

## Outras referências abertas

- Oyenza Studio (MIT, Windows e Mac, Rust): https://github.com/lucacadalora/oyenza-studio
  — molas, letras LRC (LRCLIB), Pomodoro, tema Diorama (`crates/studio-diorama`).
  Nome, logo e personagem Oyen não são MIT.
- Cosmic-notch (COSMIC, Rust): https://github.com/Nieuport-Labs/Cosmic-notch
  — como ficar sobre o painel do COSMIC (applet + layer surface), MPRIS, tema do COSMIC.

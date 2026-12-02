#!/usr/bin/env bash
# Instala os hooks que mandam os eventos do Claude Code para a ilha.
# Faz backup de ~/.claude/settings.json e só acrescenta o que falta (pode rodar de novo).
# Para desfazer: restaure o backup ou rode com --remove.
set -euo pipefail
hook="$(cd "$(dirname "$0")" && pwd)/claude-hook.sh"
settings="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/settings.json"
mkdir -p "$(dirname "$settings")"
[ -f "$settings" ] || echo '{}' >"$settings"
cp "$settings" "$settings.bak-island-$(date +%Y%m%d%H%M%S)"
chmod +x "$hook"
python3 - "$settings" "$hook" "${1:-}" <<'PY'
import json, sys
path, hook, mode = sys.argv[1], sys.argv[2], sys.argv[3]
with open(path) as f:
    cfg = json.load(f)
hooks = cfg.setdefault("hooks", {})
events = ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "Notification", "Stop", "SessionEnd"]
for ev in events:
    groups = hooks.setdefault(ev, [])
    # tira os nossos (para remover ou reinstalar sem duplicar)
    for g in groups:
        g["hooks"] = [h for h in g.get("hooks", []) if h.get("command") != hook]
    groups[:] = [g for g in groups if g.get("hooks")]
    if mode != "--remove":
        entry = {"hooks": [{"type": "command", "command": hook, "timeout": 5}]}
        if ev in ("PreToolUse", "PostToolUse"):
            entry["matcher"] = "*"
        groups.append(entry)
    if not groups:
        del hooks[ev]
if not hooks:
    del cfg["hooks"]
with open(path, "w") as f:
    json.dump(cfg, f, indent=2, ensure_ascii=False)
    f.write("\n")
print("hooks removidos" if mode == "--remove" else f"hooks instalados em {path}")
PY

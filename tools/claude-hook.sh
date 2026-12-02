#!/bin/sh
# Hook do Claude Code: repassa o evento (JSON na entrada padrão) para a ilha.
# Nunca bloqueia nem quebra o Claude: sem ilha rodando, só descarta o evento.
sock="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/dynamic-island-claude.sock"
if [ ! -S "$sock" ]; then cat >/dev/null; exit 0; fi
if command -v socat >/dev/null 2>&1; then
  timeout 2 socat -u - "UNIX-CONNECT:$sock" 2>/dev/null
else
  timeout 2 python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(sys.stdin.buffer.read()); s.close()' "$sock" 2>/dev/null
fi
exit 0

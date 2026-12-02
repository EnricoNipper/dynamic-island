//! Segredos por variáveis de ambiente.
//!
//! Tokens e endereços secretos podem ficar fora do `config.json`, em variáveis de
//! ambiente. No início, a ilha lê os arquivos `.env` abaixo (linhas `CHAVE=valor`,
//! `#` comenta) e define só as variáveis que ainda não existem. Ordem de prioridade:
//!
//! 1. o ambiente do processo (por exemplo, `Environment=` do systemd);
//! 2. `./.env` (na pasta onde a ilha foi aberta, útil com `cargo run`);
//! 3. `~/.config/dynamic-island/.env`.
//!
//! Variáveis (veja `.env.example`): `ISLAND_CALENDAR_ICS`, `ISLAND_SLACK_USER_TOKEN`,
//! `ISLAND_SLACK_APP_TOKEN` e `ISLAND_SPOTIFY_CLIENT_ID`. Quando definidas, valem mais
//! que o `config.json`.

use std::path::{Path, PathBuf};

fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let line = line.strip_prefix("export ").unwrap_or(line);
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let value = value.trim();
    // aspas em volta do valor saem
    let value = if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"')) || (value.starts_with('\'') && value.ends_with('\'')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    };
    Some((key.to_string(), value.to_string()))
}

fn load_file(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for (key, value) in text.lines().filter_map(parse_line) {
        if std::env::var_os(&key).is_none() {
            std::env::set_var(key, value);
        }
    }
}

/// Lê os `.env`. Chamar no começo do `main`, antes de abrir qualquer thread.
pub fn load() {
    load_file(Path::new(".env"));
    let config_env: PathBuf = crate::calendar::config_path().with_file_name(".env");
    load_file(&config_env);
}

/// Valor da variável, sem espaços nas pontas; `None` se não existir ou estiver vazia.
pub fn var(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::parse_line;

    #[test]
    fn linhas() {
        assert_eq!(parse_line("A=1"), Some(("A".into(), "1".into())));
        assert_eq!(parse_line("export B = \"dois dois\" "), Some(("B".into(), "dois dois".into())));
        assert_eq!(parse_line("C='x=y'"), Some(("C".into(), "x=y".into())));
        assert_eq!(parse_line("# comentário"), None);
        assert_eq!(parse_line("sem igual"), None);
        assert_eq!(parse_line("D-E=1"), None);
    }
}

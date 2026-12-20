//! Non-invasive remote SSH terminal prompt provisioning (Starship, Oh My Posh, Oh My Zsh).
//!
//! Probes the remote host over an independent exec channel, provisions binaries
//! and configs strictly under `~/.cache/aerotab/prompts` (or `/tmp/aerotab-<uid>/prompts`),
//! and launches the interactive shell via temporary wrapper flags (`--rcfile`,
//! `ZDOTDIR`, or `fish -C`) without touching the user's `~/.bashrc` or `~/.zshrc`.
//! Any failure degrades silently to a normal interactive shell.

use std::path::{Path, PathBuf};
use std::time::Duration;

use russh::client;
use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use super::TrustingClient;

const MAX_PROBE_BYTES: usize = 32 * 1024;
const MAX_DOWNLOAD_BYTES: usize = 32 * 1024 * 1024;
const UPLOAD_CHUNK_BYTES: usize = 32 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

const PROBE_SCRIPT: &str = r#"sh -c '
OS=$(uname -s 2>/dev/null || echo "")
ARCH=$(uname -m 2>/dev/null || echo "")
SHELL_PATH="${SHELL:-}"
if [ -z "$SHELL_PATH" ]; then
  SHELL_PATH=$(command -v bash 2>/dev/null || command -v zsh 2>/dev/null || command -v fish 2>/dev/null || echo "")
fi
HAS_TAR=$(command -v tar >/dev/null 2>&1 && echo 1 || echo 0)
HAS_GZIP=$(command -v gzip >/dev/null 2>&1 && echo 1 || echo 0)
EXISTING_STARSHIP=$(command -v starship 2>/dev/null || echo "")
EXISTING_OMP=$(command -v oh-my-posh 2>/dev/null || echo "")
UID_NUM=$(id -u 2>/dev/null || echo 0)
CACHE_DIR=""
if [ -n "${XDG_CACHE_HOME:-}" ]; then
  TRY="$XDG_CACHE_HOME/aerotab/prompts"
elif [ -n "${HOME:-}" ]; then
  TRY="$HOME/.cache/aerotab/prompts"
else
  TRY=""
fi
if [ -n "$TRY" ] && mkdir -p "$TRY" 2>/dev/null && [ -w "$TRY" ]; then
  CACHE_DIR="$TRY"
else
  TRY="/tmp/aerotab-$UID_NUM/prompts"
  if mkdir -p "$TRY" 2>/dev/null && [ -w "$TRY" ]; then
    CACHE_DIR="$TRY"
  fi
fi
CACHED_STARSHIP=0
CACHED_OMP=0
CACHED_OMZ=0
if [ -n "$CACHE_DIR" ]; then
  [ -x "$CACHE_DIR/bin/starship" ] && CACHED_STARSHIP=1
  [ -x "$CACHE_DIR/bin/oh-my-posh" ] && CACHED_OMP=1
  [ -f "$CACHE_DIR/oh-my-zsh/oh-my-zsh.sh" ] && CACHED_OMZ=1
fi
printf "OS=%s\nARCH=%s\nSHELL_PATH=%s\nHAS_TAR=%s\nHAS_GZIP=%s\nEXISTING_STARSHIP=%s\nEXISTING_OMP=%s\nCACHE_DIR=%s\nCACHED_STARSHIP=%s\nCACHED_OMP=%s\nCACHED_OMZ=%s\n" \
  "$OS" "$ARCH" "$SHELL_PATH" "$HAS_TAR" "$HAS_GZIP" "$EXISTING_STARSHIP" "$EXISTING_OMP" "$CACHE_DIR" "$CACHED_STARSHIP" "$CACHED_OMP" "$CACHED_OMZ"
'"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalPromptKind {
    #[default]
    None,
    Starship,
    OhMyPosh,
    OhMyZsh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PromptSymbolPreset {
    #[default]
    Plain,
    Nerd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TerminalPromptConfig {
    #[serde(default)]
    pub kind: TerminalPromptKind,
    #[serde(default)]
    pub symbol_preset: PromptSymbolPreset,
    #[serde(default)]
    pub custom_config: String,
    #[serde(default)]
    pub omz_theme: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteShellKind {
    Bash,
    Zsh,
    Fish,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteProbe {
    pub os: String,
    pub arch: String,
    pub shell_path: String,
    pub shell_kind: RemoteShellKind,
    pub has_tar: bool,
    pub has_gzip: bool,
    pub existing_starship: Option<String>,
    pub existing_omp: Option<String>,
    pub cache_dir: String,
    pub cached_starship: bool,
    pub cached_omp: bool,
    pub cached_omz: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub filename: &'static str,
    pub url: &'static str,
    pub is_tar_gz: bool,
}

const STARSHIP_PLAIN_TOML: &str = r#"$username$hostname$directory$git_branch$git_status$cmd_duration$line_break$character

[username]
show_always = true
format = "[$user]($style)"
style_user = "bold cyan"
style_root = "bold red"

[hostname]
ssh_only = false
format = "[@$hostname]($style) "
style = "bold green"

[directory]
truncation_length = 3
truncate_to_repo = true
format = "[$path]($style)[$read_only]($read_only_style) "
read_only = " [ro]"

[git_branch]
symbol = "git:"
format = "[$symbol$branch]($style) "
style = "bold purple"

[git_status]
format = '([\[$all_status$ahead_behind\]]($style) )'
conflicted = "="
ahead = "↑"
behind = "↓"
diverged = "↕"
untracked = "?"
stashed = "$"
modified = "!"
staged = "+"
renamed = "»"
deleted = "x"

[cmd_duration]
min_time = 2000
format = "took [$duration]($style) "

[character]
success_symbol = "[>](bold green)"
error_symbol = "[x](bold red)"
"#;

const STARSHIP_NERD_TOML: &str = r#"$username$hostname$directory$git_branch$git_status$cmd_duration$line_break$character

[username]
show_always = true
format = "[$user]($style)"
style_user = "bold cyan"
style_root = "bold red"

[hostname]
ssh_only = false
format = "[@$hostname]($style) "
style = "bold green"

[directory]
truncation_length = 3
truncate_to_repo = true
read_only = " 󰌾"

[git_branch]
symbol = " "
format = "[$symbol$branch]($style) "
style = "bold purple"

[cmd_duration]
min_time = 2000
format = "[$duration]($style) "

[character]
success_symbol = "[❯](bold green)"
error_symbol = "[❯](bold red)"
"#;

const OMP_PLAIN_JSON: &str = r#"{
  "$schema": "https://raw.githubusercontent.com/JanDeDobbeleer/oh-my-posh/main/themes/schema.json",
  "version": 3,
  "blocks": [
    {
      "type": "prompt",
      "alignment": "left",
      "segments": [
        {
          "type": "session",
          "style": "plain",
          "foreground": "cyan",
          "template": "{{ .UserName }}@{{ .HostName }} "
        },
        {
          "type": "path",
          "style": "plain",
          "foreground": "blue",
          "properties": { "style": "folder" },
          "template": "{{ .Path }} "
        },
        {
          "type": "git",
          "style": "plain",
          "foreground": "magenta",
          "template": "git:{{ .HEAD }} "
        },
        {
          "type": "status",
          "style": "plain",
          "foreground": "green",
          "foreground_templates": ["{{ if gt .Code 0 }}red{{ end }}"],
          "properties": { "always_enabled": true },
          "template": "> "
        }
      ]
    }
  ]
}
"#;

const OMP_NERD_JSON: &str = r##"{
  "$schema": "https://raw.githubusercontent.com/JanDeDobbeleer/oh-my-posh/main/themes/schema.json",
  "version": 3,
  "blocks": [
    {
      "type": "prompt",
      "alignment": "left",
      "segments": [
        {
          "type": "session",
          "style": "powerline",
          "powerline_symbol": "\ue0b0",
          "foreground": "#ffffff",
          "background": "#3b82f6",
          "template": " {{ .UserName }}@{{ .HostName }} "
        },
        {
          "type": "path",
          "style": "powerline",
          "powerline_symbol": "\ue0b0",
          "foreground": "#ffffff",
          "background": "#1f2937",
          "properties": { "style": "folder" },
          "template": " \uf07b {{ .Path }} "
        },
        {
          "type": "git",
          "style": "powerline",
          "powerline_symbol": "\ue0b0",
          "foreground": "#111827",
          "background": "#a78bfa",
          "template": " \ue725 {{ .HEAD }} "
        },
        {
          "type": "status",
          "style": "plain",
          "foreground": "#22c55e",
          "foreground_templates": ["{{ if gt .Code 0 }}#ef4444{{ end }}"],
          "properties": { "always_enabled": true },
          "template": " \u276f "
        }
      ]
    }
  ]
}
"##;

pub fn shell_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub fn is_safe_remote_path(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 512 && !raw.chars().any(|c| c.is_control() || c == '\'')
}

pub fn sanitize_omz_theme(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "robbyrussell".to_string();
    }
    let clean: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if clean.is_empty() {
        "robbyrussell".to_string()
    } else {
        clean
    }
}

pub fn detect_shell_kind(shell_path: &str) -> Option<RemoteShellKind> {
    let base = shell_path.rsplit('/').next().unwrap_or(shell_path).trim();
    match base {
        "bash" => Some(RemoteShellKind::Bash),
        "zsh" => Some(RemoteShellKind::Zsh),
        "fish" => Some(RemoteShellKind::Fish),
        _ => None,
    }
}

pub fn parse_probe(output: &str) -> Option<RemoteProbe> {
    let mut os = String::new();
    let mut arch = String::new();
    let mut shell_path = String::new();
    let mut has_tar = false;
    let mut has_gzip = false;
    let mut existing_starship = None;
    let mut existing_omp = None;
    let mut cache_dir = String::new();
    let mut cached_starship = false;
    let mut cached_omp = false;
    let mut cached_omz = false;

    for line in output.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "OS" => os = v.to_string(),
            "ARCH" => arch = v.to_string(),
            "SHELL_PATH" => shell_path = v.to_string(),
            "HAS_TAR" => has_tar = v == "1",
            "HAS_GZIP" => has_gzip = v == "1",
            "EXISTING_STARSHIP" if !v.is_empty() && is_safe_remote_path(v) => {
                existing_starship = Some(v.to_string())
            }
            "EXISTING_OMP" if !v.is_empty() && is_safe_remote_path(v) => {
                existing_omp = Some(v.to_string())
            }
            "CACHE_DIR" => cache_dir = v.to_string(),
            "CACHED_STARSHIP" => cached_starship = v == "1",
            "CACHED_OMP" => cached_omp = v == "1",
            "CACHED_OMZ" => cached_omz = v == "1",
            _ => {}
        }
    }

    if !is_safe_remote_path(&shell_path) || !is_safe_remote_path(&cache_dir) {
        return None;
    }
    let shell_kind = detect_shell_kind(&shell_path)?;
    Some(RemoteProbe {
        os,
        arch,
        shell_path,
        shell_kind,
        has_tar,
        has_gzip,
        existing_starship,
        existing_omp,
        cache_dir,
        cached_starship,
        cached_omp,
        cached_omz,
    })
}

pub fn resolve_release_asset(
    kind: TerminalPromptKind,
    os: &str,
    arch: &str,
) -> Option<ReleaseAsset> {
    match kind {
        TerminalPromptKind::None => None,
        TerminalPromptKind::Starship => match (os, arch) {
            ("Linux", "x86_64" | "amd64") => Some(ReleaseAsset {
                filename: "starship-x86_64-unknown-linux-musl.tar.gz",
                url: "https://github.com/starship/starship/releases/latest/download/starship-x86_64-unknown-linux-musl.tar.gz",
                is_tar_gz: true,
            }),
            ("Linux", "aarch64" | "arm64") => Some(ReleaseAsset {
                filename: "starship-aarch64-unknown-linux-musl.tar.gz",
                url: "https://github.com/starship/starship/releases/latest/download/starship-aarch64-unknown-linux-musl.tar.gz",
                is_tar_gz: true,
            }),
            ("Darwin", "x86_64") => Some(ReleaseAsset {
                filename: "starship-x86_64-apple-darwin.tar.gz",
                url: "https://github.com/starship/starship/releases/latest/download/starship-x86_64-apple-darwin.tar.gz",
                is_tar_gz: true,
            }),
            ("Darwin", "arm64" | "aarch64") => Some(ReleaseAsset {
                filename: "starship-aarch64-apple-darwin.tar.gz",
                url: "https://github.com/starship/starship/releases/latest/download/starship-aarch64-apple-darwin.tar.gz",
                is_tar_gz: true,
            }),
            _ => None,
        },
        TerminalPromptKind::OhMyPosh => match (os, arch) {
            ("Linux", "x86_64" | "amd64") => Some(ReleaseAsset {
                filename: "posh-linux-amd64",
                url: "https://github.com/JanDeDobbeleer/oh-my-posh/releases/latest/download/posh-linux-amd64",
                is_tar_gz: false,
            }),
            ("Linux", "aarch64" | "arm64") => Some(ReleaseAsset {
                filename: "posh-linux-arm64",
                url: "https://github.com/JanDeDobbeleer/oh-my-posh/releases/latest/download/posh-linux-arm64",
                is_tar_gz: false,
            }),
            ("Darwin", "x86_64") => Some(ReleaseAsset {
                filename: "posh-darwin-amd64",
                url: "https://github.com/JanDeDobbeleer/oh-my-posh/releases/latest/download/posh-darwin-amd64",
                is_tar_gz: false,
            }),
            ("Darwin", "arm64" | "aarch64") => Some(ReleaseAsset {
                filename: "posh-darwin-arm64",
                url: "https://github.com/JanDeDobbeleer/oh-my-posh/releases/latest/download/posh-darwin-arm64",
                is_tar_gz: false,
            }),
            _ => None,
        },
        TerminalPromptKind::OhMyZsh => match os {
            "Linux" | "Darwin" => Some(ReleaseAsset {
                filename: "ohmyzsh-master.tar.gz",
                url: "https://github.com/ohmyzsh/ohmyzsh/archive/refs/heads/master.tar.gz",
                is_tar_gz: true,
            }),
            _ => None,
        },
    }
}

pub fn render_prompt_config(config: &TerminalPromptConfig) -> Option<(&'static str, String)> {
    match config.kind {
        TerminalPromptKind::None | TerminalPromptKind::OhMyZsh => None,
        TerminalPromptKind::Starship => {
            let content = if !config.custom_config.trim().is_empty() {
                config.custom_config.clone()
            } else {
                match config.symbol_preset {
                    PromptSymbolPreset::Plain => STARSHIP_PLAIN_TOML.to_string(),
                    PromptSymbolPreset::Nerd => STARSHIP_NERD_TOML.to_string(),
                }
            };
            Some(("starship.toml", content))
        }
        TerminalPromptKind::OhMyPosh => {
            let content = if !config.custom_config.trim().is_empty() {
                config.custom_config.clone()
            } else {
                match config.symbol_preset {
                    PromptSymbolPreset::Plain => OMP_PLAIN_JSON.to_string(),
                    PromptSymbolPreset::Nerd => OMP_NERD_JSON.to_string(),
                }
            };
            Some(("omp.json", content))
        }
    }
}

pub fn build_wrapper_script(
    probe: &RemoteProbe,
    config: &TerminalPromptConfig,
    tool_path: &str,
) -> Option<(String, String)> {
    let q_tool = shell_quote(tool_path);
    let init_line = match (config.kind, probe.shell_kind) {
        (TerminalPromptKind::Starship, RemoteShellKind::Bash) => format!(
            "export STARSHIP_CONFIG={}\neval \"$({q_tool} init bash)\"\n",
            shell_quote(&format!("{}/starship.toml", probe.cache_dir))
        ),
        (TerminalPromptKind::Starship, RemoteShellKind::Zsh) => format!(
            "export STARSHIP_CONFIG={}\neval \"$({q_tool} init zsh)\"\n",
            shell_quote(&format!("{}/starship.toml", probe.cache_dir))
        ),
        (TerminalPromptKind::OhMyPosh, RemoteShellKind::Bash) => {
            format!(
                "eval \"$({q_tool} init bash --config {})\"\n",
                shell_quote(&format!("{}/omp.json", probe.cache_dir))
            )
        }
        (TerminalPromptKind::OhMyPosh, RemoteShellKind::Zsh) => {
            format!(
                "eval \"$({q_tool} init zsh --config {})\"\n",
                shell_quote(&format!("{}/omp.json", probe.cache_dir))
            )
        }
        (TerminalPromptKind::OhMyZsh, RemoteShellKind::Zsh) => {
            let theme = sanitize_omz_theme(&config.omz_theme);
            let q_zsh = shell_quote(&format!("{}/oh-my-zsh", probe.cache_dir));
            let q_zsh_cache = shell_quote(&format!("{}/omz-cache", probe.cache_dir));
            format!(
                "export ZSH={q_zsh}\n\
                 export ZSH_CACHE_DIR={q_zsh_cache}\n\
                 export DISABLE_AUTO_UPDATE=\"true\"\n\
                 export DISABLE_UPDATE_PROMPT=\"true\"\n\
                 export ZSH_THEME={}\n\
                 mkdir -p \"$ZSH_CACHE_DIR\" 2>/dev/null || true\n\
                 if [ -f \"$ZSH/oh-my-zsh.sh\" ]; then source \"$ZSH/oh-my-zsh.sh\"; fi\n",
                shell_quote(&theme)
            )
        }
        _ => return None,
    };

    match probe.shell_kind {
        RemoteShellKind::Bash => {
            let body = format!(
                "# Generated by AeroTab (non-invasive prompt wrapper)\n\
                 [ -f /etc/profile ] && . /etc/profile\n\
                 [ -f \"$HOME/.bashrc\" ] && . \"$HOME/.bashrc\"\n\
                 {init_line}"
            );
            Some((format!("{}/init.bashrc", probe.cache_dir), body))
        }
        RemoteShellKind::Zsh => {
            let body = format!(
                "# Generated by AeroTab (non-invasive prompt wrapper)\n\
                 export ZDOTDIR=\"${{AEROTAB_ORIG_ZDOTDIR:-$HOME}}\"\n\
                 [ -f \"$ZDOTDIR/.zshenv\" ] && source \"$ZDOTDIR/.zshenv\"\n\
                 [ -f \"$ZDOTDIR/.zprofile\" ] && source \"$ZDOTDIR/.zprofile\"\n\
                 [ -f \"$ZDOTDIR/.zshrc\" ] && source \"$ZDOTDIR/.zshrc\"\n\
                 {init_line}"
            );
            Some((format!("{}/zdotdir/.zshrc", probe.cache_dir), body))
        }
        RemoteShellKind::Fish => None,
    }
}

pub fn build_launch_command(
    probe: &RemoteProbe,
    config: &TerminalPromptConfig,
    tool_path: &str,
) -> Option<String> {
    let q_shell = shell_quote(&probe.shell_path);
    let q_tool = shell_quote(tool_path);
    match probe.shell_kind {
        RemoteShellKind::Bash => {
            if matches!(
                config.kind,
                TerminalPromptKind::None | TerminalPromptKind::OhMyZsh
            ) {
                return None;
            }
            let q_rc = shell_quote(&format!("{}/init.bashrc", probe.cache_dir));
            Some(format!("exec {q_shell} --rcfile {q_rc} -i"))
        }
        RemoteShellKind::Zsh => {
            if config.kind == TerminalPromptKind::None {
                return None;
            }
            let q_zdot = shell_quote(&format!("{}/zdotdir", probe.cache_dir));
            Some(format!(
                "AEROTAB_ORIG_ZDOTDIR=\"${{ZDOTDIR:-$HOME}}\" ZDOTDIR={q_zdot} exec {q_shell} -i"
            ))
        }
        RemoteShellKind::Fish => match config.kind {
            TerminalPromptKind::Starship => {
                let q_cfg = shell_quote(&format!("{}/starship.toml", probe.cache_dir));
                let init = format!("{q_tool} init fish | source");
                Some(format!(
                    "STARSHIP_CONFIG={q_cfg} exec {q_shell} -i -C {}",
                    shell_quote(&init)
                ))
            }
            TerminalPromptKind::OhMyPosh => {
                let q_cfg = shell_quote(&format!("{}/omp.json", probe.cache_dir));
                let init = format!("{q_tool} init fish --config {q_cfg} | source");
                Some(format!("exec {q_shell} -i -C {}", shell_quote(&init)))
            }
            TerminalPromptKind::None | TerminalPromptKind::OhMyZsh => None,
        },
    }
}

/// Probe remote SSH host, provision missing prompt assets under cache dir, and
/// return the shell bootstrap command to pass to `channel.exec(true, ...)`.
/// Returns `None` on disabled, unsupported, or any provisioning error so callers
/// fall back cleanly to `channel.request_shell(true)`.
pub async fn prepare_remote_prompt(
    handle: &client::Handle<TrustingClient>,
    config: &TerminalPromptConfig,
    local_cache_dir: Option<&Path>,
) -> Option<String> {
    if config.kind == TerminalPromptKind::None {
        return None;
    }

    let probe_out = match exec_collect(handle, PROBE_SCRIPT, PROBE_TIMEOUT).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(err) => {
            tracing::warn!(error = %err, "prompt probe failed; falling back to default shell");
            return None;
        }
    };
    let Some(probe) = parse_probe(&probe_out) else {
        tracing::info!(
            "remote shell unsupported for managed prompt; falling back to default shell"
        );
        return None;
    };
    if config.kind == TerminalPromptKind::OhMyZsh && probe.shell_kind != RemoteShellKind::Zsh {
        tracing::info!(shell = %probe.shell_path, "oh-my-zsh requires zsh; falling back to default shell");
        return None;
    }

    let tool_path = match resolve_or_provision_tool(handle, &probe, config.kind, local_cache_dir)
        .await
    {
        Ok(path) => path,
        Err(err) => {
            tracing::warn!(kind = ?config.kind, error = %err, "prompt tool provisioning failed; falling back to default shell");
            return None;
        }
    };

    if let Some((filename, content)) = render_prompt_config(config) {
        let remote_cfg = format!("{}/{}", probe.cache_dir, filename);
        if let Err(err) = upload_file(handle, &remote_cfg, content.as_bytes(), false).await {
            tracing::warn!(error = %err, "prompt config upload failed; falling back to default shell");
            return None;
        }
    }

    if let Some((wrapper_path, wrapper_body)) = build_wrapper_script(&probe, config, &tool_path) {
        if let Err(err) = upload_file(handle, &wrapper_path, wrapper_body.as_bytes(), false).await {
            tracing::warn!(error = %err, "prompt wrapper upload failed; falling back to default shell");
            return None;
        }
    }

    build_launch_command(&probe, config, &tool_path)
}

async fn resolve_or_provision_tool(
    handle: &client::Handle<TrustingClient>,
    probe: &RemoteProbe,
    kind: TerminalPromptKind,
    local_cache_dir: Option<&Path>,
) -> Result<String, String> {
    match kind {
        TerminalPromptKind::None => Err("disabled".into()),
        TerminalPromptKind::Starship => {
            if probe.cached_starship {
                return Ok(format!("{}/bin/starship", probe.cache_dir));
            }
            if let Some(existing) = &probe.existing_starship {
                return Ok(existing.clone());
            }
            let asset = resolve_release_asset(kind, &probe.os, &probe.arch)
                .ok_or_else(|| format!("unsupported target {}/{}", probe.os, probe.arch))?;
            if asset.is_tar_gz && (!probe.has_tar || !probe.has_gzip) {
                return Err("remote host lacks tar/gzip for starship archive".into());
            }
            let bytes = fetch_asset_bytes(asset, local_cache_dir).await?;
            let cmd = format!(
                "sh -c 'mkdir -p \"$1/bin\" && tar -xz -C \"$1/bin\" starship && chmod 755 \"$1/bin/starship\"' -- {}",
                shell_quote(&probe.cache_dir)
            );
            exec_upload(handle, &cmd, &bytes, UPLOAD_TIMEOUT).await?;
            Ok(format!("{}/bin/starship", probe.cache_dir))
        }
        TerminalPromptKind::OhMyPosh => {
            if probe.cached_omp {
                return Ok(format!("{}/bin/oh-my-posh", probe.cache_dir));
            }
            if let Some(existing) = &probe.existing_omp {
                return Ok(existing.clone());
            }
            let asset = resolve_release_asset(kind, &probe.os, &probe.arch)
                .ok_or_else(|| format!("unsupported target {}/{}", probe.os, probe.arch))?;
            let bytes = fetch_asset_bytes(asset, local_cache_dir).await?;
            let cmd = format!(
                "sh -c 'mkdir -p \"$1/bin\" && cat > \"$1/bin/oh-my-posh.tmp\" && chmod 755 \"$1/bin/oh-my-posh.tmp\" && mv -f \"$1/bin/oh-my-posh.tmp\" \"$1/bin/oh-my-posh\"' -- {}",
                shell_quote(&probe.cache_dir)
            );
            exec_upload(handle, &cmd, &bytes, UPLOAD_TIMEOUT).await?;
            Ok(format!("{}/bin/oh-my-posh", probe.cache_dir))
        }
        TerminalPromptKind::OhMyZsh => {
            if probe.cached_omz {
                return Ok(format!("{}/oh-my-zsh", probe.cache_dir));
            }
            if !probe.has_tar || !probe.has_gzip {
                return Err("remote host lacks tar/gzip for oh-my-zsh archive".into());
            }
            let asset = resolve_release_asset(kind, &probe.os, &probe.arch)
                .ok_or_else(|| format!("unsupported target {}/{}", probe.os, probe.arch))?;
            let bytes = fetch_asset_bytes(asset, local_cache_dir).await?;
            let cmd = format!(
                "sh -c 'rm -rf \"$1/oh-my-zsh.tmp\" && mkdir -p \"$1/oh-my-zsh.tmp\" && tar -xz --strip-components=1 -C \"$1/oh-my-zsh.tmp\" && rm -rf \"$1/oh-my-zsh\" && mv \"$1/oh-my-zsh.tmp\" \"$1/oh-my-zsh\"' -- {}",
                shell_quote(&probe.cache_dir)
            );
            exec_upload(handle, &cmd, &bytes, UPLOAD_TIMEOUT).await?;
            Ok(format!("{}/oh-my-zsh", probe.cache_dir))
        }
    }
}

async fn fetch_asset_bytes(
    asset: ReleaseAsset,
    local_cache_dir: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let cache_path: Option<PathBuf> =
        local_cache_dir.map(|d| d.join("prompt-cache").join(asset.filename));
    if let Some(path) = &cache_path {
        if let Ok(cached) = tokio::fs::read(path).await {
            if !cached.is_empty() && cached.len() <= MAX_DOWNLOAD_BYTES {
                return Ok(cached);
            }
        }
    }

    let builder = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent("AeroTab");
    let client = crate::sync::backends::cloud::apply_app_proxy(builder)
        .map_err(|e| format!("proxy config failed: {e}"))?
        .build()
        .map_err(|e| format!("http client build failed: {e}"))?;

    let mut resp = client
        .get(asset.url)
        .send()
        .await
        .map_err(|e| format!("download {} failed: {e}", asset.filename))?;
    if !resp.status().is_success() {
        return Err(format!(
            "download {} returned HTTP {}",
            asset.filename,
            resp.status()
        ));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_DOWNLOAD_BYTES {
            return Err(format!("asset {} exceeds size limit", asset.filename));
        }
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("download stream failed: {e}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_DOWNLOAD_BYTES {
            return Err(format!("asset {} exceeded size limit", asset.filename));
        }
        bytes.extend_from_slice(&chunk);
    }

    if let Some(path) = &cache_path {
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let tmp = path.with_extension("tmp");
        if tokio::fs::write(&tmp, &bytes).await.is_ok() {
            let _ = tokio::fs::rename(&tmp, path).await;
        }
    }

    Ok(bytes)
}

async fn upload_file(
    handle: &client::Handle<TrustingClient>,
    remote_path: &str,
    content: &[u8],
    executable: bool,
) -> Result<(), String> {
    if !is_safe_remote_path(remote_path) {
        return Err("unsafe remote path".into());
    }
    let parent = remote_path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or(".");
    let mode = if executable { "755" } else { "600" };
    let cmd = format!(
        "sh -c 'mkdir -p \"$1\" && cat > \"$2.tmp\" && chmod {mode} \"$2.tmp\" && mv -f \"$2.tmp\" \"$2\"' -- {} {}",
        shell_quote(parent),
        shell_quote(remote_path)
    );
    exec_upload(handle, &cmd, content, UPLOAD_TIMEOUT).await
}

async fn exec_collect(
    handle: &client::Handle<TrustingClient>,
    command: &str,
    limit: Duration,
) -> Result<Vec<u8>, String> {
    let mut channel = timeout(limit, handle.channel_open_session())
        .await
        .map_err(|_| "ssh channel open timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let collect = async {
        channel
            .exec(true, command)
            .await
            .map_err(|e| e.to_string())?;
        let mut stdout = Vec::new();
        let mut exit_status = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { ref data } => {
                    if stdout.len().saturating_add(data.len()) > MAX_PROBE_BYTES {
                        return Err("probe output exceeded limit".to_string());
                    }
                    stdout.extend_from_slice(data);
                }
                ChannelMsg::ExitStatus { exit_status: code } => exit_status = Some(code),
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok::<_, String>((stdout, exit_status))
    };
    let result = timeout(limit, collect).await;
    let _ = timeout(Duration::from_secs(1), channel.close()).await;
    let (stdout, exit_status) = result.map_err(|_| "ssh exec timed out".to_string())??;
    if matches!(exit_status, Some(code) if code != 0) {
        return Err(format!("probe exited with status {:?}", exit_status));
    }
    Ok(stdout)
}

async fn exec_upload(
    handle: &client::Handle<TrustingClient>,
    command: &str,
    payload: &[u8],
    limit: Duration,
) -> Result<(), String> {
    let mut channel = timeout(Duration::from_secs(5), handle.channel_open_session())
        .await
        .map_err(|_| "upload channel open timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let transfer = async {
        channel
            .exec(true, command)
            .await
            .map_err(|e| e.to_string())?;
        for chunk in payload.chunks(UPLOAD_CHUNK_BYTES) {
            channel.data(chunk).await.map_err(|e| e.to_string())?;
        }
        channel.eof().await.map_err(|e| e.to_string())?;
        let mut stderr = Vec::new();
        let mut exit_status = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::ExtendedData { ref data, ext: _ } if stderr.len() < 4096 => {
                    stderr.extend_from_slice(&data[..data.len().min(4096 - stderr.len())]);
                }
                ChannelMsg::ExitStatus { exit_status: code } => exit_status = Some(code),
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok::<_, String>((stderr, exit_status))
    };
    let result = timeout(limit, transfer).await;
    let _ = timeout(Duration::from_secs(1), channel.close()).await;
    let (stderr, exit_status) = result.map_err(|_| "upload timed out".to_string())??;
    if matches!(exit_status, Some(code) if code != 0) {
        let msg = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if msg.is_empty() {
            format!("upload exited with status {:?}", exit_status)
        } else {
            format!("upload failed: {msg}")
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_parses_supported_shells_and_rejects_busybox_ash() {
        let raw = "\
OS=Linux
ARCH=x86_64
SHELL_PATH=/bin/bash
HAS_TAR=1
HAS_GZIP=1
EXISTING_STARSHIP=
EXISTING_OMP=/usr/local/bin/oh-my-posh
CACHE_DIR=/home/ioe/.cache/aerotab/prompts
CACHED_STARSHIP=1
CACHED_OMP=0
CACHED_OMZ=0
";
        let probe = parse_probe(raw).expect("bash probe should parse");
        assert_eq!(probe.shell_kind, RemoteShellKind::Bash);
        assert!(probe.cached_starship);
        assert_eq!(
            probe.existing_omp.as_deref(),
            Some("/usr/local/bin/oh-my-posh")
        );

        let ash = raw.replace("/bin/bash", "/bin/ash");
        assert!(parse_probe(&ash).is_none());
    }

    #[test]
    fn shell_quote_and_omz_theme_sanitize_untrusted_input() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(sanitize_omz_theme("agnoster; rm -rf /"), "agnosterrm-rf");
        assert_eq!(sanitize_omz_theme("   "), "robbyrussell");
    }

    #[test]
    fn wrapper_and_launch_commands_are_non_invasive() {
        let probe = RemoteProbe {
            os: "Linux".into(),
            arch: "x86_64".into(),
            shell_path: "/bin/zsh".into(),
            shell_kind: RemoteShellKind::Zsh,
            has_tar: true,
            has_gzip: true,
            existing_starship: None,
            existing_omp: None,
            cache_dir: "/home/u/.cache/aerotab/prompts".into(),
            cached_starship: true,
            cached_omp: false,
            cached_omz: true,
        };
        let cfg = TerminalPromptConfig {
            kind: TerminalPromptKind::OhMyZsh,
            omz_theme: "robbyrussell".into(),
            ..Default::default()
        };
        let (path, body) =
            build_wrapper_script(&probe, &cfg, "/home/u/.cache/aerotab/prompts/oh-my-zsh").unwrap();
        assert_eq!(path, "/home/u/.cache/aerotab/prompts/zdotdir/.zshrc");
        assert!(body.contains("export ZDOTDIR=\"${AEROTAB_ORIG_ZDOTDIR:-$HOME}\""));
        assert!(body.contains("DISABLE_AUTO_UPDATE=\"true\""));
        let cmd =
            build_launch_command(&probe, &cfg, "/home/u/.cache/aerotab/prompts/oh-my-zsh").unwrap();
        assert!(cmd.contains("ZDOTDIR='/home/u/.cache/aerotab/prompts/zdotdir' exec '/bin/zsh' -i"));

        let fish_probe = RemoteProbe {
            shell_path: "/usr/bin/fish".into(),
            shell_kind: RemoteShellKind::Fish,
            ..probe
        };
        let starship_cfg = TerminalPromptConfig {
            kind: TerminalPromptKind::Starship,
            ..Default::default()
        };
        let fish_cmd =
            build_launch_command(&fish_probe, &starship_cfg, "/usr/bin/starship").unwrap();
        assert!(fish_cmd.contains("STARSHIP_CONFIG="));
        assert!(fish_cmd.contains("init fish | source"));
    }

    #[test]
    fn release_asset_allowlist_and_custom_config_override() {
        assert!(resolve_release_asset(TerminalPromptKind::Starship, "Linux", "x86_64").is_some());
        assert!(resolve_release_asset(TerminalPromptKind::OhMyPosh, "Darwin", "arm64").is_some());
        assert!(resolve_release_asset(TerminalPromptKind::Starship, "FreeBSD", "x86_64").is_none());

        let cfg = TerminalPromptConfig {
            kind: TerminalPromptKind::Starship,
            custom_config: "format = '$directory$character'".into(),
            ..Default::default()
        };
        let (name, body) = render_prompt_config(&cfg).unwrap();
        assert_eq!(name, "starship.toml");
        assert_eq!(body, "format = '$directory$character'");
    }
}

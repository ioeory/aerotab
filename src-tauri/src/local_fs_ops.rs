//! Desktop local filesystem helpers used by the SFTP file browser:
//! editor discovery, OS open/reveal actions, recursive copy, and archive create/extract.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DetectedEditor {
    pub id: String,
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    TarGz,
    Zip,
}

fn validate_non_empty_no_nul(value: &str, label: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(format!("invalid {label}"));
    }
    Ok(())
}

#[cfg(windows)]
fn apply_no_window(cmd: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn apply_no_window(_cmd: &mut tokio::process::Command) {}

#[cfg(windows)]
fn escape_powershell_literal(value: &str) -> String {
    value.replace('\'', "''")
}

pub fn validate_external_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) || trimmed.len() > 8192 {
        return Err("invalid external URL".into());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "invalid external URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https" | "mailto")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("unsupported external URL scheme".into());
    }
    Ok(parsed.into())
}

/// Open an external http/https/mailto URL in the OS default browser without blocking.
pub fn open_external_url_in_browser(url: &str) -> Result<(), String> {
    let safe_owned = validate_external_url(url)?;
    let safe = safe_owned.as_str();
    #[cfg(target_os = "windows")]
    {
        let escaped = escape_powershell_literal(safe);
        let mut cmd = std::process::Command::new("powershell.exe");
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &format!("Start-Process -FilePath '{escaped}'"),
        ]);
        cmd.spawn().map_err(|e| format!("open browser: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(safe)
            .spawn()
            .map_err(|e| format!("open browser: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(safe)
            .spawn()
            .map_err(|e| format!("open browser: {e}"))?;
        Ok(())
    }
}

/// Open a local path using the OS default application.
pub async fn open_with_default_app(path: &str) -> Result<(), String> {
    validate_non_empty_no_nul(path, "path")?;
    #[cfg(target_os = "windows")]
    {
        let escaped = escape_powershell_literal(path);
        let mut cmd = tokio::process::Command::new("powershell.exe");
        apply_no_window(&mut cmd);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &format!("Start-Process -LiteralPath '{escaped}'"),
        ]);
        cmd.spawn().map_err(|e| format!("open default: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        tokio::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("open default: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        tokio::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("open default: {e}"))?;
        Ok(())
    }
}

/// Show the OS "Open with..." dialog for a local file on Windows, or fall back cleanly.
pub async fn open_with_dialog(path: &str) -> Result<(), String> {
    validate_non_empty_no_nul(path, "path")?;
    #[cfg(target_os = "windows")]
    {
        let mut cmd = tokio::process::Command::new("rundll32.exe");
        cmd.args(["shell32.dll,OpenAs_RunDLL", path]);
        cmd.spawn().map_err(|e| format!("open with: {e}"))?;
        return Ok(());
    }
    #[cfg(not(target_os = "windows"))]
    {
        open_with_default_app(path).await
    }
}

/// Reveal a local file or open its directory in the OS file manager.
pub async fn reveal_in_file_manager(path: &str) -> Result<(), String> {
    validate_non_empty_no_nul(path, "path")?;
    let p = Path::new(path);
    #[cfg(target_os = "windows")]
    {
        let mut cmd = tokio::process::Command::new("explorer.exe");
        if p.is_dir() {
            cmd.arg(path);
        } else {
            cmd.arg(format!("/select,{path}"));
        }
        cmd.spawn().map_err(|e| format!("reveal: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = tokio::process::Command::new("open");
        if !p.is_dir() {
            cmd.arg("-R");
        }
        cmd.arg(path);
        cmd.spawn().map_err(|e| format!("reveal: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = if p.is_dir() {
            p.to_string_lossy().into_owned()
        } else {
            p.parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/".to_string())
        };
        tokio::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("reveal: {e}"))?;
        Ok(())
    }
}

/// Launch a detected or user-configured external editor on `target_path`.
pub async fn launch_editor(command: &str, target_path: &str) -> Result<(), String> {
    validate_non_empty_no_nul(command, "editor command")?;
    validate_non_empty_no_nul(target_path, "target path")?;
    let trimmed = command.trim();

    #[cfg(windows)]
    {
        let lower = trimmed.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let mut cmd = tokio::process::Command::new("cmd.exe");
            apply_no_window(&mut cmd);
            cmd.args(["/C", trimmed, target_path]);
            cmd.spawn()
                .map_err(|e| format!("launch editor '{trimmed}': {e}"))?;
            return Ok(());
        }
    }

    let mut cmd = tokio::process::Command::new(trimmed);
    apply_no_window(&mut cmd);
    cmd.arg(target_path);
    cmd.spawn()
        .map_err(|e| format!("launch editor '{trimmed}': {e}"))?;
    Ok(())
}

/// Detect common desktop editors/IDEs available on PATH or standard install locations.
pub fn detect_editors() -> Vec<DetectedEditor> {
    let mut out = Vec::new();
    let mut seen_cmds = HashSet::new();

    for (id, name, bins, candidates) in editor_candidates() {
        let found = bins
            .iter()
            .find_map(|bin| find_on_path(bin))
            .or_else(|| candidates.into_iter().find(|p| Path::new(p).is_file()));
        if let Some(command) = found {
            let key = command.to_lowercase();
            if seen_cmds.insert(key) {
                out.push(DetectedEditor {
                    id: id.to_string(),
                    name: name.to_string(),
                    command,
                });
            }
        }
    }
    out
}

fn find_on_path(bin: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        #[cfg(windows)]
        let names = [bin.to_string(), format!("{bin}.exe"), format!("{bin}.cmd")];
        #[cfg(not(windows))]
        let names = [bin.to_string()];
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn editor_candidates() -> Vec<(
    &'static str,
    &'static str,
    &'static [&'static str],
    Vec<String>,
)> {
    #[allow(unused_mut)]
    let mut specs: Vec<(
        &'static str,
        &'static str,
        &'static [&'static str],
        Vec<String>,
    )> = vec![
        ("trae", "Trae", &["trae"][..], Vec::new()),
        ("vscode", "VS Code", &["code"][..], Vec::new()),
        ("cursor", "Cursor", &["cursor"][..], Vec::new()),
        ("windsurf", "Windsurf", &["windsurf"][..], Vec::new()),
        ("zed", "Zed", &["zed"][..], Vec::new()),
        ("notepadpp", "Notepad++", &["notepad++"][..], Vec::new()),
        ("sublime", "Sublime Text", &["subl"][..], Vec::new()),
    ];

    #[cfg(windows)]
    {
        let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let prog_files =
            std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
        let prog_x86 =
            std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| "C:\\Program Files (x86)".into());
        for (id, _, _, list) in &mut specs {
            match *id {
                "trae" if !local_app.is_empty() => {
                    list.push(format!("{local_app}\\Programs\\Trae\\Trae.exe"));
                    list.push(format!("{prog_files}\\Trae\\Trae.exe"));
                }
                "vscode" if !local_app.is_empty() => {
                    list.push(format!(
                        "{local_app}\\Programs\\Microsoft VS Code\\Code.exe"
                    ));
                    list.push(format!("{prog_files}\\Microsoft VS Code\\Code.exe"));
                }
                "cursor" if !local_app.is_empty() => {
                    list.push(format!("{local_app}\\Programs\\cursor\\Cursor.exe"));
                    list.push(format!("{local_app}\\Programs\\Cursor\\Cursor.exe"));
                }
                "windsurf" if !local_app.is_empty() => {
                    list.push(format!("{local_app}\\Programs\\Windsurf\\Windsurf.exe"));
                }
                "zed" if !local_app.is_empty() => {
                    list.push(format!("{local_app}\\Programs\\Zed\\Zed.exe"));
                }
                "notepadpp" => {
                    list.push(format!("{prog_files}\\Notepad++\\notepad++.exe"));
                    list.push(format!("{prog_x86}\\Notepad++\\notepad++.exe"));
                }
                "sublime" => {
                    list.push(format!("{prog_files}\\Sublime Text\\sublime_text.exe"));
                    list.push(format!("{prog_files}\\Sublime Text 3\\sublime_text.exe"));
                }
                _ => {}
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        for (id, _, _, list) in &mut specs {
            match *id {
                "trae" => list.push("/Applications/Trae.app/Contents/MacOS/Electron".into()),
                "vscode" => {
                    list.push(
                        "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"
                            .into(),
                    );
                }
                "cursor" => list.push("/Applications/Cursor.app/Contents/MacOS/Cursor".into()),
                "windsurf" => {
                    list.push("/Applications/Windsurf.app/Contents/MacOS/Windsurf".into());
                }
                "zed" => list.push("/Applications/Zed.app/Contents/MacOS/cli".into()),
                "sublime" => {
                    list.push(
                        "/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl".into(),
                    );
                }
                _ => {}
            }
        }
    }

    specs
}

/// Recursively copy local files/directories into `dest_dir`.
pub async fn copy_local_recursive(sources: &[String], dest_dir: &str) -> Result<(), String> {
    validate_non_empty_no_nul(dest_dir, "dest_dir")?;
    if sources.is_empty() {
        return Err("no source paths specified".into());
    }
    let dest_root = PathBuf::from(dest_dir);
    let dest_canon = tokio::fs::canonicalize(&dest_root)
        .await
        .map_err(|e| format!("destination '{dest_dir}': {e}"))?;

    for src in sources {
        validate_non_empty_no_nul(src, "source")?;
        let src_path = PathBuf::from(src);
        let name = src_path
            .file_name()
            .ok_or_else(|| format!("invalid source name '{src}'"))?;
        let mut target = dest_root.join(name);
        if let Ok(src_canon) = tokio::fs::canonicalize(&src_path).await {
            if dest_canon == src_canon || dest_canon.starts_with(&src_canon) {
                if src_canon.is_dir()
                    && dest_canon.starts_with(&src_canon)
                    && dest_canon != src_canon
                {
                    return Err(format!("cannot copy folder '{src}' into itself"));
                }
                target = unique_copy_target(&dest_root, name);
            } else if target.exists() {
                target = unique_copy_target(&dest_root, name);
            }
        } else if target.exists() {
            target = unique_copy_target(&dest_root, name);
        }
        copy_entry_iterative(src_path, target).await?;
    }
    Ok(())
}

fn unique_copy_target(dest_dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("copy");
    let ext = p.extension().and_then(|e| e.to_str());
    for n in 1..=999 {
        let candidate_name = match (n, ext) {
            (1, Some(ext)) => format!("{stem} - Copy.{ext}"),
            (1, None) => format!("{stem} - Copy"),
            (_, Some(ext)) => format!("{stem} - Copy ({n}).{ext}"),
            (_, None) => format!("{stem} - Copy ({n})"),
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dest_dir.join(name)
}

async fn copy_entry_iterative(src: PathBuf, dst: PathBuf) -> Result<(), String> {
    let mut stack = vec![(src, dst)];
    while let Some((cur_src, cur_dst)) = stack.pop() {
        let meta = tokio::fs::symlink_metadata(&cur_src)
            .await
            .map_err(|e| format!("stat '{}': {e}", cur_src.display()))?;
        if meta.is_dir() {
            tokio::fs::create_dir_all(&cur_dst)
                .await
                .map_err(|e| format!("mkdir '{}': {e}", cur_dst.display()))?;
            let mut rd = tokio::fs::read_dir(&cur_src)
                .await
                .map_err(|e| format!("readdir '{}': {e}", cur_src.display()))?;
            while let Some(entry) = rd
                .next_entry()
                .await
                .map_err(|e| format!("next entry '{}': {e}", cur_src.display()))?
            {
                let child_src = entry.path();
                let child_dst = cur_dst.join(entry.file_name());
                stack.push((child_src, child_dst));
            }
        } else {
            if let Some(parent) = cur_dst.parent() {
                if !parent.is_dir() {
                    tokio::fs::create_dir_all(parent)
                        .await
                        .map_err(|e| format!("mkdir '{}': {e}", parent.display()))?;
                }
            }
            tokio::fs::copy(&cur_src, &cur_dst).await.map_err(|e| {
                format!(
                    "copy '{}' -> '{}': {e}",
                    cur_src.display(),
                    cur_dst.display()
                )
            })?;
        }
    }
    Ok(())
}

/// Compress one or more local entries inside `base_dir` into `archive_path`.
pub async fn compress_local(
    base_dir: &str,
    names: &[String],
    archive_path: &str,
    format: ArchiveFormat,
) -> Result<(), String> {
    validate_non_empty_no_nul(base_dir, "base_dir")?;
    validate_non_empty_no_nul(archive_path, "archive_path")?;
    if names.is_empty() {
        return Err("select at least one item to compress".into());
    }
    for name in names {
        if name.trim().is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
        {
            return Err(format!("invalid archive member name '{name}'"));
        }
    }

    match format {
        ArchiveFormat::TarGz => run_tar_compress(base_dir, names, archive_path, false).await,
        ArchiveFormat::Zip => {
            #[cfg(windows)]
            {
                if run_tar_compress(base_dir, names, archive_path, true)
                    .await
                    .is_ok()
                {
                    return Ok(());
                }
                let literal_paths = names
                    .iter()
                    .map(|n| {
                        format!(
                            "'{}'",
                            escape_powershell_literal(
                                &Path::new(base_dir).join(n).to_string_lossy()
                            )
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let dest = escape_powershell_literal(archive_path);
                let mut cmd = tokio::process::Command::new("powershell.exe");
                apply_no_window(&mut cmd);
                cmd.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &format!("Compress-Archive -LiteralPath {literal_paths} -DestinationPath '{dest}' -Force"),
                ]);
                let out = cmd
                    .output()
                    .await
                    .map_err(|e| format!("Compress-Archive: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
                Ok(())
            }
            #[cfg(not(windows))]
            {
                let mut cmd = tokio::process::Command::new("zip");
                cmd.current_dir(base_dir)
                    .arg("-r")
                    .arg(archive_path)
                    .args(names);
                let out = cmd.output().await.map_err(|e| format!("zip: {e}"))?;
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
                Ok(())
            }
        }
    }
}

async fn run_tar_compress(
    base_dir: &str,
    names: &[String],
    archive_path: &str,
    auto_zip: bool,
) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new("tar");
    apply_no_window(&mut cmd);
    if auto_zip {
        cmd.arg("-a");
    } else {
        cmd.arg("-z");
    }
    cmd.args(["-cf", archive_path, "-C", base_dir]).args(names);
    let out = cmd.output().await.map_err(|e| format!("tar: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("tar exited with {}", out.status)
        } else {
            err
        });
    }
    Ok(())
}

/// Extract a local `.zip`, `.tar.gz`, `.tgz`, or `.tar` archive into `dest_dir`.
pub async fn extract_local(archive_path: &str, dest_dir: &str) -> Result<(), String> {
    validate_non_empty_no_nul(archive_path, "archive_path")?;
    validate_non_empty_no_nul(dest_dir, "dest_dir")?;
    tokio::fs::create_dir_all(dest_dir)
        .await
        .map_err(|e| format!("mkdir '{dest_dir}': {e}"))?;
    let lower = archive_path.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        #[cfg(not(windows))]
        {
            let mut cmd = tokio::process::Command::new("unzip");
            cmd.args(["-o", archive_path, "-d", dest_dir]);
            let out = cmd.output().await.map_err(|e| format!("unzip: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            return Ok(());
        }
        #[cfg(windows)]
        {
            let mut cmd = tokio::process::Command::new("tar");
            apply_no_window(&mut cmd);
            cmd.args(["-xf", archive_path, "-C", dest_dir]);
            let out = cmd.output().await.map_err(|e| format!("tar: {e}"))?;
            if out.status.success() {
                return Ok(());
            }
            let src = escape_powershell_literal(archive_path);
            let dst = escape_powershell_literal(dest_dir);
            let mut ps = tokio::process::Command::new("powershell.exe");
            apply_no_window(&mut ps);
            ps.args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &format!("Expand-Archive -LiteralPath '{src}' -DestinationPath '{dst}' -Force"),
            ]);
            let ps_out = ps
                .output()
                .await
                .map_err(|e| format!("Expand-Archive: {e}"))?;
            if !ps_out.status.success() {
                return Err(String::from_utf8_lossy(&ps_out.stderr).trim().to_string());
            }
            return Ok(());
        }
    }

    let mut cmd = tokio::process::Command::new("tar");
    apply_no_window(&mut cmd);
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        cmd.arg("-xzf");
    } else if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") {
        cmd.arg("-xjf");
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        cmd.arg("-xJf");
    } else {
        cmd.arg("-xf");
    }
    cmd.args([archive_path, "-C", dest_dir]);
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("tar extract: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("tar exited with {}", out.status)
        } else {
            err
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn copy_local_recursive_duplicates_and_prevents_self_nesting() {
        let base = std::env::temp_dir().join(format!("aerotab-localfs-{}", uuid::Uuid::new_v4()));
        let src_dir = base.join("folder");
        let dest_dir = base.join("dest");
        tokio::fs::create_dir_all(src_dir.join("nested"))
            .await
            .unwrap();
        tokio::fs::create_dir_all(&dest_dir).await.unwrap();
        tokio::fs::write(src_dir.join("nested/a.txt"), b"hello")
            .await
            .unwrap();

        copy_local_recursive(
            &[src_dir.to_string_lossy().into_owned()],
            &dest_dir.to_string_lossy(),
        )
        .await
        .expect("copy dir");
        assert_eq!(
            tokio::fs::read(dest_dir.join("folder/nested/a.txt"))
                .await
                .unwrap(),
            b"hello"
        );

        let err = copy_local_recursive(
            &[src_dir.to_string_lossy().into_owned()],
            &src_dir.join("nested").to_string_lossy(),
        )
        .await
        .expect_err("self-nesting must fail");
        assert!(err.contains("into itself"), "{err}");

        let _ = tokio::fs::remove_dir_all(&base).await;
    }

    #[tokio::test]
    async fn compress_and_extract_tar_gz_roundtrips() {
        let base = std::env::temp_dir().join(format!("aerotab-archive-{}", uuid::Uuid::new_v4()));
        let work = base.join("work");
        let out_dir = base.join("out");
        tokio::fs::create_dir_all(&work).await.unwrap();
        tokio::fs::write(work.join("sample.txt"), b"aerotab-zip-test")
            .await
            .unwrap();

        let archive = base.join("bundle.tar.gz");
        compress_local(
            &work.to_string_lossy(),
            &["sample.txt".to_string()],
            &archive.to_string_lossy(),
            ArchiveFormat::TarGz,
        )
        .await
        .expect("compress tar.gz");
        assert!(archive.is_file());

        extract_local(&archive.to_string_lossy(), &out_dir.to_string_lossy())
            .await
            .expect("extract tar.gz");
        assert_eq!(
            tokio::fs::read(out_dir.join("sample.txt")).await.unwrap(),
            b"aerotab-zip-test"
        );

        let _ = tokio::fs::remove_dir_all(&base).await;
    }

    #[test]
    fn validate_external_url_allows_only_safe_http_https_mailto() {
        assert_eq!(
            validate_external_url(" https://baidu.com/path?a=1&b=2 ").unwrap(),
            "https://baidu.com/path?a=1&b=2"
        );
        assert!(validate_external_url("mailto:ops@example.com").is_ok());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("https://user:pass@example.com").is_err());
        assert!(validate_external_url("https://example.com\n").is_ok());
        assert!(validate_external_url("https://example.com/a\nb").is_err());
    }
}

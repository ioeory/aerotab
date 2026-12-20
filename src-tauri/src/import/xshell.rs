use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::DeflateDecoder;

use crate::profile::ProfileKind;
use crate::ssh::{AuthMethod, SshProfile};

use super::common::{build_profile, error_candidate, home_dir, ready_candidate};
use super::types::{ImportCandidate, ImportDetectPath, ImportDetectResult, ImportPreviewResult};

const SOURCE: &str = "xshell";
const IMPORT_TAG: &str = "import:xshell";
const MAX_XSH_FILES: usize = 2_000;
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_XSH_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOTAL_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024;

pub fn detect_xshell_paths() -> ImportDetectResult {
    let mut paths = Vec::new();
    if let Some(home) = home_dir() {
        let docs = home.join("Documents");
        if docs.is_dir() {
            collect_xshell_dirs(&docs, &mut paths);
        }
        let legacy = docs.join("NetSarang").join("Xshell").join("Sessions");
        push_dir_path(&mut paths, &legacy, "Xshell Sessions");
    }
    ImportDetectResult { paths }
}

fn collect_xshell_dirs(root: &Path, out: &mut Vec<ImportDetectPath>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains("NetSarang") {
            find_sessions_subdirs(&path, out, 0);
        }
    }
}

fn find_sessions_subdirs(root: &Path, out: &mut Vec<ImportDetectPath>, depth: usize) {
    if depth > 5 {
        return;
    }
    let sessions = root.join("Xshell").join("Sessions");
    if sessions.is_dir() {
        push_dir_path(out, &sessions, "Xshell Sessions");
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.path().is_dir() {
            find_sessions_subdirs(&entry.path(), out, depth + 1);
        }
    }
}

fn push_dir_path(out: &mut Vec<ImportDetectPath>, path: &Path, label: &str) {
    if !path.is_dir() {
        return;
    }
    out.push(ImportDetectPath {
        path: path.display().to_string(),
        label: label.into(),
    });
}

struct XshInput {
    source_id: String,
    stem: String,
    group: Option<String>,
    text: String,
}

pub fn preview_xshell_at(path: &Path) -> Result<ImportPreviewResult, String> {
    if path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("xts"))
    {
        return preview_xts_file(path);
    }

    let files = collect_xsh_files(path)?;
    if files.is_empty() {
        return Err("no .xsh session files found".into());
    }
    let sessions_root = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().unwrap_or(path).to_path_buf()
    };
    let candidates = files
        .into_iter()
        .filter_map(|file| {
            let bytes = std::fs::read(&file).ok()?;
            let text = decode_xsh_bytes(&bytes);
            let stem = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("session")
                .to_string();
            Some(map_xsh_input(XshInput {
                source_id: file.display().to_string(),
                stem,
                group: group_from_path(&sessions_root, &file),
                text,
            }))
        })
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Err("no readable Xshell session files found".into());
    }
    Ok(ImportPreviewResult {
        source: SOURCE.into(),
        path: Some(path.display().to_string()),
        stats: super::types::preview_stats(&candidates),
        candidates,
    })
}

fn preview_xts_file(path: &Path) -> Result<ImportPreviewResult, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if meta.len() > MAX_ARCHIVE_BYTES as u64 {
        return Err(format!(
            "Xshell .xts archive exceeds size limit ({} MiB)",
            MAX_ARCHIVE_BYTES / (1024 * 1024)
        ));
    }
    let archive = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let entries = extract_xts_entries(&archive)?;
    if entries.is_empty() {
        return Err("no .xsh session files found inside .xts archive".into());
    }
    let archive_prefix = path.display().to_string();
    let candidates = entries
        .into_iter()
        .map(|entry| {
            let source_id = format!("{archive_prefix}#{}", entry.relative_path);
            let text = decode_xsh_bytes(&entry.bytes);
            map_xsh_input(XshInput {
                source_id,
                stem: entry.stem,
                group: entry.group,
                text,
            })
        })
        .collect::<Vec<_>>();
    Ok(ImportPreviewResult {
        source: SOURCE.into(),
        path: Some(path.display().to_string()),
        stats: super::types::preview_stats(&candidates),
        candidates,
    })
}

struct XtsEntry {
    relative_path: String,
    stem: String,
    group: Option<String>,
    bytes: Vec<u8>,
}

fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    let slice = buf.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let slice = buf.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn decode_zip_filename(raw: &[u8], utf8_flag: bool) -> String {
    if utf8_flag {
        return String::from_utf8_lossy(raw).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    let (decoded, _, _) = encoding_rs::GB18030.decode(raw);
    decoded.into_owned()
}

fn normalize_xts_entry_path(raw: &str) -> Option<(String, Option<String>, String)> {
    let normalized = raw.replace('\\', "/");
    let mut parts: Vec<&str> = normalized
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    // Many .xts exports wrap entries under a top-level "Sessions/" folder.
    if parts.len() > 1 && parts[0].eq_ignore_ascii_case("sessions") {
        parts.remove(0);
    }
    let file_name = *parts.last()?;
    if !file_name.to_ascii_lowercase().ends_with(".xsh") {
        return None;
    }
    let stem = file_name[..file_name.len() - 4].to_string();
    let stem = if stem.is_empty() {
        "session".to_string()
    } else {
        stem
    };
    let group = if parts.len() > 1 {
        Some(parts[..parts.len() - 1].join("/"))
    } else {
        None
    };
    Some((parts.join("/"), group, stem))
}

fn find_zip_eocd(archive: &[u8]) -> Result<usize, String> {
    if archive.len() < 22 {
        return Err("invalid .xts archive: file is too small to be a ZIP archive".into());
    }
    let min_pos = archive.len().saturating_sub(22 + 65_535);
    for pos in (min_pos..=archive.len() - 22).rev() {
        if archive.get(pos..pos + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            let comment_len = read_u16_le(archive, pos + 20).unwrap_or(0) as usize;
            if pos + 22 + comment_len == archive.len() {
                return Ok(pos);
            }
        }
    }
    Err("invalid .xts archive: ZIP central directory not found".into())
}

fn extract_xts_entries(archive: &[u8]) -> Result<Vec<XtsEntry>, String> {
    let eocd = find_zip_eocd(archive)?;
    let entry_count = read_u16_le(archive, eocd + 10).ok_or("corrupt .xts EOCD")? as usize;
    let cd_size = read_u32_le(archive, eocd + 12).ok_or("corrupt .xts EOCD")? as usize;
    let cd_offset = read_u32_le(archive, eocd + 16).ok_or("corrupt .xts EOCD")? as usize;
    if entry_count == u16::MAX as usize || cd_offset == u32::MAX as usize {
        return Err("Zip64 .xts archives are not supported".into());
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .filter(|end| *end <= eocd)
        .ok_or("corrupt .xts central directory bounds")?;

    let mut cursor = cd_offset;
    let mut out = Vec::new();
    let mut encrypted_xsh = 0usize;
    let mut total_decompressed = 0usize;

    for _ in 0..entry_count {
        if cursor + 46 > cd_end
            || archive.get(cursor..cursor + 4) != Some(&[0x50, 0x4b, 0x01, 0x02])
        {
            return Err("corrupt .xts central directory header".into());
        }
        let flags = read_u16_le(archive, cursor + 8).ok_or("corrupt .xts entry flags")?;
        let method = read_u16_le(archive, cursor + 10).ok_or("corrupt .xts entry method")?;
        let comp_size = read_u32_le(archive, cursor + 20).ok_or("corrupt .xts comp size")? as usize;
        let uncomp_size =
            read_u32_le(archive, cursor + 24).ok_or("corrupt .xts uncomp size")? as usize;
        let name_len = read_u16_le(archive, cursor + 28).ok_or("corrupt .xts name len")? as usize;
        let extra_len = read_u16_le(archive, cursor + 30).ok_or("corrupt .xts extra len")? as usize;
        let comment_len =
            read_u16_le(archive, cursor + 32).ok_or("corrupt .xts comment len")? as usize;
        let local_offset =
            read_u32_le(archive, cursor + 42).ok_or("corrupt .xts local offset")? as usize;

        let name_start = cursor + 46;
        let next_cursor = name_start
            .checked_add(name_len)
            .and_then(|v| v.checked_add(extra_len))
            .and_then(|v| v.checked_add(comment_len))
            .filter(|end| *end <= cd_end)
            .ok_or("corrupt .xts central directory entry length")?;

        let raw_name = &archive[name_start..name_start + name_len];
        let decoded_name = decode_zip_filename(raw_name, (flags & 0x0800) != 0);
        cursor = next_cursor;

        if decoded_name.ends_with('/') || decoded_name.ends_with('\\') {
            continue;
        }
        let Some((rel_path, group, stem)) = normalize_xts_entry_path(&decoded_name) else {
            continue;
        };

        if (flags & 0x0001) != 0 {
            encrypted_xsh += 1;
            continue;
        }
        if uncomp_size > MAX_XSH_FILE_BYTES {
            return Err(format!(
                "Xshell session entry {rel_path} exceeds maximum size"
            ));
        }

        if local_offset + 30 > cd_offset
            || archive.get(local_offset..local_offset + 4) != Some(&[0x50, 0x4b, 0x03, 0x04])
        {
            return Err(format!("corrupt local header for {rel_path}"));
        }
        let lh_name_len =
            read_u16_le(archive, local_offset + 26).ok_or("corrupt local name len")? as usize;
        let lh_extra_len =
            read_u16_le(archive, local_offset + 28).ok_or("corrupt local extra len")? as usize;
        let data_start = local_offset + 30 + lh_name_len + lh_extra_len;
        let data_end = data_start
            .checked_add(comp_size)
            .filter(|end| *end <= cd_offset)
            .ok_or_else(|| format!("corrupt data bounds for {rel_path}"))?;
        let comp_data = &archive[data_start..data_end];

        let bytes = match method {
            0 => comp_data.to_vec(),
            8 => {
                let mut decoder =
                    DeflateDecoder::new(comp_data).take((MAX_XSH_FILE_BYTES + 1) as u64);
                let mut buf = Vec::with_capacity(uncomp_size.min(MAX_XSH_FILE_BYTES));
                decoder
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("decompress {rel_path}: {e}"))?;
                if buf.len() > MAX_XSH_FILE_BYTES {
                    return Err(format!(
                        "Xshell session entry {rel_path} exceeds maximum size"
                    ));
                }
                buf
            }
            other => {
                return Err(format!(
                    "unsupported ZIP compression method {other} for {rel_path}"
                ))
            }
        };

        total_decompressed += bytes.len();
        if total_decompressed > MAX_TOTAL_DECOMPRESSED_BYTES {
            return Err("Xshell .xts decompressed content exceeds limit".into());
        }
        if out.len() >= MAX_XSH_FILES {
            return Err(format!("too many .xsh files (limit {MAX_XSH_FILES})"));
        }
        out.push(XtsEntry {
            relative_path: rel_path,
            stem,
            group,
            bytes,
        });
    }

    if out.is_empty() && encrypted_xsh > 0 {
        return Err(
            "encrypted .xts archive is not supported; export from Xshell without a master password or extract .xsh files first"
                .into(),
        );
    }

    out.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(out)
}

fn decode_xsh_bytes(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (decoded, _, _) = encoding_rs::UTF_16LE.decode(rest);
        return decoded.into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (decoded, _, _) = encoding_rs::UTF_16BE.decode(rest);
        return decoded.into_owned();
    }
    // BOM-less UTF-16LE heuristic (common in some Xshell exports).
    if bytes.len() >= 4 && bytes.len() % 2 == 0 {
        let odd_zeros = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
        let pairs = bytes.len() / 2;
        if odd_zeros * 3 >= pairs {
            let (decoded, _, _) = encoding_rs::UTF_16LE.decode(bytes);
            return decoded.into_owned();
        }
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let (decoded, _, _) = encoding_rs::GB18030.decode(bytes);
    decoded.into_owned()
}

fn collect_xsh_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    if path.is_file() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "xsh" {
            return Ok(vec![path.to_path_buf()]);
        }
        return Err(format!(
            "expected .xsh or .xts file, got {}",
            path.display()
        ));
    }
    if !path.is_dir() {
        return Err(format!("path not found: {}", path.display()));
    }
    let mut files = Vec::new();
    collect_xsh_recursive(path, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_xsh_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if out.len() >= MAX_XSH_FILES {
        return Err(format!("too many .xsh files (limit {MAX_XSH_FILES})"));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read dir {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_xsh_recursive(&path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("xsh"))
        {
            out.push(path);
            if out.len() >= MAX_XSH_FILES {
                return Err(format!("too many .xsh files (limit {MAX_XSH_FILES})"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn map_xsh_file(path: &Path, sessions_root: &Path, text: &str) -> ImportCandidate {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();
    map_xsh_input(XshInput {
        source_id: path.display().to_string(),
        stem,
        group: group_from_path(sessions_root, path),
        text: text.to_string(),
    })
}

fn map_xsh_input(input: XshInput) -> ImportCandidate {
    let XshInput {
        source_id,
        stem,
        group,
        text,
    } = input;
    let tags = vec![IMPORT_TAG.to_string()];

    let fields = parse_xsh_fields(&text);
    if fields.is_empty() || looks_binary(&text) {
        return error_candidate(
            SOURCE,
            source_id,
            stem,
            "unreadable or encrypted Xshell session file".into(),
            tags,
        );
    }

    let explicit_name = field(&fields, &["name", "sessionname"]).or_else(|| {
        field(
            &fields,
            &[
                "sessioninfo.description",
                "session.description",
                "description",
            ],
        )
        .filter(|d| !d.eq_ignore_ascii_case("xshell session file"))
    });
    let name = explicit_name.unwrap_or(stem);

    let protocol = field(&fields, &["connection.protocol", "protocol", "type"])
        .unwrap_or_else(|| "ssh".into())
        .to_ascii_lowercase();

    if !matches!(protocol.as_str(), "ssh" | "ssh2" | "sftp" | "") {
        return error_candidate(
            SOURCE,
            source_id,
            name,
            format!("unsupported Xshell protocol: {protocol}"),
            tags,
        );
    }

    let Some(host) = field(
        &fields,
        &["connection.host", "connection.hostname", "host", "hostname"],
    ) else {
        return error_candidate(SOURCE, source_id, name, "missing Host".into(), tags);
    };
    let port = field(&fields, &["connection.port", "port"])
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(22);
    let user_field = field(
        &fields,
        &[
            "connection:authentication.username",
            "connection:authentication.user",
            "connection.username",
            "username",
            "user",
        ],
    );
    let user = user_field.clone().unwrap_or_else(|| "root".into());

    let mut warnings = vec!["password not imported; using ssh-agent".into()];
    if user_field.is_none() {
        warnings.push("no UserName; defaulting to root".into());
    }

    let auth = field(
        &fields,
        &[
            "connection:authentication.userkey",
            "userkey",
            "publickey",
            "identityfile",
        ],
    )
    .map(|key| AuthMethod::PublicKey {
        key_path: PathBuf::from(key),
        passphrase: None,
    })
    .unwrap_or(AuthMethod::Agent);

    let ssh = SshProfile {
        host,
        port,
        user,
        auth,
        jump_via: vec![],
        jump_profile_ids: vec![],
        proxy_id: None,
        resolved_proxy: None,
        inherit: vec![],
    };
    let profile = build_profile(
        name.clone(),
        group.clone(),
        tags.clone(),
        Some("Imported from Xshell".into()),
        ProfileKind::Ssh { ssh },
    );
    ready_candidate(
        SOURCE,
        source_id,
        name,
        group,
        tags,
        Some("Imported from Xshell".into()),
        "ssh",
        profile,
        warnings,
    )
}

fn looks_binary(text: &str) -> bool {
    text.bytes().filter(|b| *b == 0).take(3).count() >= 1
}

fn parse_xsh_fields(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        if !section.is_empty() {
            out.insert(format!("{section}.{key}"), value.clone());
        }
        // Keep the first flat occurrence so trailing [CONNECTION:PROXY]/[SERIAL]
        // sections do not clobber [CONNECTION]'s Host/Port.
        out.entry(key).or_insert(value);
    }
    out
}

fn field(fields: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(v) = fields.get(*key) {
            if !v.is_empty() {
                return Some(v.clone());
            }
        }
    }
    None
}

fn group_from_path(sessions_root: &Path, file: &Path) -> Option<String> {
    let parent = file.parent()?;
    let rel = parent.strip_prefix(sessions_root).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    Some(rel.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write;

    const SAMPLE: &str = r#"
[Session]
Host=10.0.0.8
Port=2222
UserName=dev
Protocol=SSH
Description=build host
"#;

    fn build_test_zip(entries: &[(&str, &[u8], u16, bool)]) -> Vec<u8> {
        let mut archive = Vec::new();
        let mut central = Vec::new();
        for (name, data, method, encrypted) in entries {
            let local_offset = archive.len() as u32;
            let comp = if *method == 8 {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(data).unwrap();
                enc.finish().unwrap()
            } else {
                data.to_vec()
            };
            let flags: u16 = 0x0800 | if *encrypted { 0x0001 } else { 0 };
            let name_bytes = name.as_bytes();
            let comp_len = comp.len() as u32;
            let uncomp_len = data.len() as u32;

            // Local file header
            archive.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            archive.extend_from_slice(&20u16.to_le_bytes());
            archive.extend_from_slice(&flags.to_le_bytes());
            archive.extend_from_slice(&method.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u32.to_le_bytes());
            archive.extend_from_slice(&comp_len.to_le_bytes());
            archive.extend_from_slice(&uncomp_len.to_le_bytes());
            archive.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(name_bytes);
            archive.extend_from_slice(&comp);

            // Central directory header
            central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&comp_len.to_le_bytes());
            central.extend_from_slice(&uncomp_len.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = archive.len() as u32;
        let cd_size = central.len() as u32;
        archive.extend_from_slice(&central);

        // End of central directory
        let count = entries.len() as u16;
        archive.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&count.to_le_bytes());
        archive.extend_from_slice(&count.to_le_bytes());
        archive.extend_from_slice(&cd_size.to_le_bytes());
        archive.extend_from_slice(&cd_offset.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive
    }

    #[test]
    fn parses_ini_like_xsh() {
        let path = PathBuf::from("/tmp/Sessions/Prod/web.xsh");
        let candidate = map_xsh_file(&path, Path::new("/tmp/Sessions"), SAMPLE);
        assert_eq!(candidate.name, "build host");
        assert_eq!(candidate.group.as_deref(), Some("Prod"));
        assert_eq!(candidate.kind, "ssh");
    }

    #[test]
    fn rejects_non_ssh_protocol() {
        let text = "Host=1.1.1.1\nPort=22\nProtocol=RDP\n";
        let candidate = map_xsh_file(Path::new("/tmp/a.xsh"), Path::new("/tmp"), text);
        assert_eq!(
            candidate.status,
            super::super::types::ImportCandidateStatus::Error
        );
    }

    #[test]
    fn connection_section_not_clobbered_by_proxy_and_ignores_default_description() {
        let xsh = "\
[SessionInfo]
Version=7.0
Description=Xshell session file

[CONNECTION]
Host=10.20.30.40
Port=2202
Protocol=SSH

[CONNECTION:AUTHENTICATION]
UserName=ops

[CONNECTION:PROXY]
Host=127.0.0.1
Port=1080
UserName=proxyuser
";
        let candidate = map_xsh_file(
            Path::new("/tmp/Sessions/Cluster/app-01.xsh"),
            Path::new("/tmp/Sessions"),
            xsh,
        );
        assert_eq!(candidate.name, "app-01");
        assert_eq!(candidate.group.as_deref(), Some("Cluster"));
        let profile = candidate.profile.unwrap();
        match profile.spec {
            ProfileKind::Ssh { ssh } => {
                assert_eq!(ssh.host, "10.20.30.40");
                assert_eq!(ssh.port, 2202);
                assert_eq!(ssh.user, "ops");
            }
            _ => panic!("expected ssh"),
        }
    }

    #[test]
    fn previews_xts_zip_archive_including_utf16le_and_deflate() {
        let xsh_utf8 = b"[CONNECTION]\nHost=192.168.1.10\nPort=22\nProtocol=SSH\n[CONNECTION:AUTHENTICATION]\nUserName=admin\n";
        let mut xsh_utf16 = vec![0xFF, 0xFE];
        for unit in "[CONNECTION]\r\nHost=192.168.1.20\r\nPort=2222\r\nProtocol=SSH\r\n[CONNECTION:AUTHENTICATION]\r\nUserName=ubuntu\r\n".encode_utf16() {
            xsh_utf16.extend_from_slice(&unit.to_le_bytes());
        }
        let zip_bytes = build_test_zip(&[
            ("Sessions/Prod/api.xsh", xsh_utf8, 8, false),
            ("Sessions/Staging/db.xsh", &xsh_utf16, 0, false),
            ("Sessions/readme.txt", b"ignored", 0, false),
        ]);
        let dir = std::env::temp_dir().join(format!("aerotab-xts-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let xts_path = dir.join("xbackup20261218.xts");
        std::fs::write(&xts_path, zip_bytes).unwrap();

        let preview = preview_xshell_at(&xts_path).unwrap();
        assert_eq!(preview.candidates.len(), 2);
        assert_eq!(preview.candidates[0].name, "api");
        assert_eq!(preview.candidates[0].group.as_deref(), Some("Prod"));
        assert_eq!(preview.candidates[1].name, "db");
        assert_eq!(preview.candidates[1].group.as_deref(), Some("Staging"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn encrypted_xts_returns_clear_error() {
        let zip_bytes = build_test_zip(&[("Sessions/secret.xsh", b"enc", 0, true)]);
        let err = extract_xts_entries(&zip_bytes).err().unwrap();
        assert!(err.contains("encrypted .xts"));
    }
}

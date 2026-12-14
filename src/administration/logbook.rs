use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Administrator, Refusal};
use crate::api::Platform;
use crate::storage::Location;

const MAX_BYTES: u64 = 52_428_800;
const MAX_FILES: usize = 1000;
const LEVELS: [(&str, &str); 10] = [
    ("debug", "info"),
    ("info", "info"),
    ("notice", "info"),
    ("warning", "warning"),
    ("error", "danger"),
    ("critical", "danger"),
    ("alert", "danger"),
    ("emergency", "danger"),
    ("processed", "info"),
    ("failed", "warning"),
];

fn stamp(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let shape = b"[0000-00-00 00:00:00";
    let shaped = bytes.len() > shape.len()
        && shape.iter().zip(bytes).all(|(expected, actual)| {
            if *expected == b'0' {
                actual.is_ascii_digit()
            } else {
                expected == actual
            }
        });
    let zoned = matches!(bytes.get(20), Some(b'+' | b'-'))
        && bytes
            .get(21..25)
            .is_some_and(|digits| digits.iter().all(u8::is_ascii_digit));
    let end = if zoned { 25 } else { 20 };
    (shaped && bytes.get(end) == Some(&b']')).then(|| (&text[1..end], &text[end + 1..]))
}

fn heading(line: &str) -> Option<usize> {
    line.match_indices('[')
        .map(|(index, _)| index)
        .find(|index| stamp(&line[*index..]).is_some())
}

fn context_before(lower: &str, needle: &str) -> Option<(usize, usize)> {
    lower.match_indices(needle).find_map(|(index, _)| {
        let dotted = lower[..index].strip_suffix('.')?;
        let length = dotted
            .bytes()
            .rev()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            .count();
        (length > 0).then_some((index, length))
    })
}

fn message(text: &str) -> &str {
    let tail = text.rsplit_once(':').filter(|(_, digits)| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    let Some((head, _)) = tail else {
        return text;
    };
    head.find(" in ").map_or(text, |index| &text[..index])
}

fn entry(heading: &str, level: &str, class: &str, stack: &str) -> Option<Value> {
    let (date, rest) = stamp(heading)?;
    let lower = rest.to_ascii_lowercase();
    let needle = format!("{level}: ");
    let (index, length) =
        context_before(&lower, &needle).or_else(|| lower.find(&needle).map(|index| (index, 0)))?;
    let context = if length == 0 {
        ""
    } else {
        &rest[index - 1 - length..index - 1]
    };
    let text = message(&rest[index + needle.len()..]);
    Some(
        json!({"context": context, "level": level, "level_class": class, "date": date, "text": text, "stack": stack.trim_start_matches('\n')}),
    )
}

#[must_use]
pub fn entries(text: &str) -> Vec<Value> {
    let mut headings = Vec::new();
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        let Some(index) = heading(line) else {
            current.push_str(line);
            continue;
        };
        current.push_str(&line[..index]);
        chunks.push(std::mem::take(&mut current));
        headings.push(line[index..].trim_end_matches('\n'));
        current.push_str(&line[line.trim_end_matches('\n').len()..]);
    }
    chunks.push(current);
    if chunks[0].as_str() < "1" {
        chunks.remove(0);
    }
    let mut found: Vec<Value> = headings
        .iter()
        .zip(
            chunks
                .iter()
                .map(String::as_str)
                .chain(std::iter::repeat("")),
        )
        .flat_map(|(heading, stack)| {
            let lower = heading.to_ascii_lowercase();
            LEVELS
                .iter()
                .filter(move |(level, _)| {
                    lower.contains(&format!(".{level}")) || lower.contains(&format!("{level}:"))
                })
                .filter_map(move |(level, class)| entry(heading, level, class, stack))
        })
        .collect();
    if found.is_empty() {
        found = text
            .split('\n')
            .enumerate()
            .map(|(index, line)| json!({"context": "", "level": "", "level_class": "", "date": index + 1, "text": line, "stack": ""}))
            .collect();
    }
    found.reverse();
    found
}

fn platform_admin(administrator: &Administrator) -> Result<(), Refusal> {
    administrator
        .is_platform_admin()
        .then_some(())
        .ok_or_else(|| {
            Refusal::new(
                StatusCode::FORBIDDEN,
                "No tienes permiso para ver los registros.",
            )
        })
}

async fn listed(platform: &Platform) -> Result<Vec<String>, Refusal> {
    let mut files: Vec<String> = platform
        .storage
        .files(&Location::logs(), MAX_FILES)
        .await?
        .into_iter()
        .filter(|file| file.to_ascii_lowercase().ends_with(".log"))
        .collect();
    files.reverse();
    Ok(files)
}

async fn known(
    platform: &Platform,
    administrator: &Administrator,
    file: &str,
) -> Result<Location, Refusal> {
    platform_admin(administrator)?;
    let location = listed(platform)
        .await?
        .iter()
        .any(|listed| listed == file)
        .then(|| Location::log(file))
        .flatten();
    location.ok_or_else(|| Refusal::new(StatusCode::NOT_FOUND, "Archivo no encontrado."))
}

pub async fn index(
    State(platform): State<Platform>,
    administrator: Administrator,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Refusal> {
    platform_admin(&administrator)?;
    let files = listed(&platform).await?;
    let current = query
        .get("file")
        .filter(|file| files.contains(file))
        .or(files.first())
        .cloned();
    let location = current.as_deref().and_then(Location::log);
    let logs = match location {
        None => json!([]),
        Some(location) if platform.storage.size(&location).await? > MAX_BYTES => Value::Null,
        Some(location) => {
            let bytes = platform.storage.read(&location).await?.unwrap_or_default();
            json!(entries(&String::from_utf8_lossy(&bytes)))
        }
    };
    Ok(Json(
        json!({"files": files, "current_file": current, "logs": logs}),
    ))
}

pub async fn download(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(file): Path<String>,
) -> Result<Response, Refusal> {
    let location = known(&platform, &administrator, &file).await?;
    let bytes = platform.storage.read(&location).await?.unwrap_or_default();
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{file}\""))
        .unwrap_or(HeaderValue::from_static("attachment"));
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response())
}

pub async fn clean(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(file): Path<String>,
) -> Result<StatusCode, Refusal> {
    let location = known(&platform, &administrator, &file).await?;
    platform.storage.write(&location, b"").await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(
    State(platform): State<Platform>,
    administrator: Administrator,
    Path(file): Path<String>,
) -> Result<StatusCode, Refusal> {
    let location = known(&platform, &administrator, &file).await?;
    platform.storage.remove(&location).await?;
    Ok(StatusCode::NO_CONTENT)
}

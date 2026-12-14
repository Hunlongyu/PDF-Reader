//! OpenAI-compatible chat completions. SSE framing is independent of HTTP
//! chunks, and even services accepting stream=true may return ordinary JSON.
use super::*;
use std::io::{BufRead, BufReader};

// A typical stream has a JSON envelope per token. Bound the wire traffic as
// well as individual events and the decoded answer, including empty heartbeats.
const MAX_WIRE: usize = 8 * 1024 * 1024;

pub(super) enum Fallback {
    Omit,
    Disable,
}

pub(super) fn fallback(raw: &[u8]) -> Option<Fallback> {
    let Ok(data) = serde_json::from_slice::<Value>(raw) else {
        // A few local servers return a short plain-text rejection.
        return matches!(
            std::str::from_utf8(raw)
                .unwrap_or_default()
                .trim()
                .trim_end_matches('.')
                .to_ascii_lowercase()
                .as_str(),
            "streaming not supported"
                | "streaming is not supported"
                | "stream not supported"
                | "stream is not supported"
                | "不支持流式输出"
        )
        .then_some(Fallback::Disable);
    };
    if !data["choices"].is_null() {
        return None;
    }
    let error = data
        .get("error")
        .or_else(|| data.get("detail"))
        .unwrap_or(&data);
    if let Some(items) = error.as_array() {
        return matches!(items.as_slice(), [issue] if issue["type"] == "extra_forbidden"
            && issue["loc"] == json!(["body", "stream"]))
        .then_some(Fallback::Omit);
    }
    if let Some(param) = error["param"].as_str() {
        if param != "stream" {
            return None;
        }
        match error["code"].as_str() {
            Some("unsupported_parameter" | "unknown_parameter") => return Some(Fallback::Omit),
            Some("unsupported_value") => return Some(Fallback::Disable),
            _ => {}
        }
    }
    let message = error["message"].as_str().or_else(|| error.as_str())?;
    // Avoid matching "upstream", "stream_options", or unrelated model errors.
    let words = message
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let words = format!(" {words} ");
    if [
        " stream parameter is not supported ",
        " unsupported stream parameter ",
        " unsupported parameter stream ",
        " unknown parameter stream ",
        " unrecognized request argument supplied stream ",
    ]
    .iter()
    .any(|&phrase| words.contains(phrase))
    {
        return Some(Fallback::Omit);
    }
    (message.contains("不支持流式")
        || [
            " streaming is not supported ",
            " streaming not supported ",
            " stream is not supported ",
            " stream not supported ",
            " does not support streaming ",
            " does not support stream ",
            " stream must be false ",
        ]
        .iter()
        .any(|&phrase| words.contains(phrase)))
    .then_some(Fallback::Disable)
}

pub(super) fn parse(
    reader: impl Read,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<String, &'static str> {
    let mut input = BufReader::new(Cancellable(reader, cancel));
    let mut line = String::new();
    let mut data = String::new();
    let mut text = String::new();
    let mut bytes = 0;
    let mut first = true;
    loop {
        line.clear();
        let read = input
            .by_ref()
            .take(MAX_RESPONSE as u64 + 1)
            .read_line(&mut line);
        check(cancel)?;
        let n = read.map_err(|error| match error.kind() {
            io::ErrorKind::InvalidData => RESPONSE,
            _ => NETWORK,
        })?;
        bytes += n;
        if n > MAX_RESPONSE || bytes > MAX_WIRE {
            return Err(LIMIT);
        }
        let field = line
            .trim_end_matches(['\r', '\n'])
            .trim_start_matches('\u{feff}');
        if first && !field.trim().is_empty() {
            first = false;
            if field.trim_start().starts_with('{') {
                let body = line.trim_start_matches('\u{feff}').as_bytes().chain(input);
                let raw = read_body(body, cancel, MAX_RESPONSE)?;
                return answer(&raw, false);
            }
        }
        if let Some(value) = field.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            if data.len() > MAX_RESPONSE {
                return Err(LIMIT);
            }
        } else if field.is_empty() && !data.is_empty() {
            let done = event(data.trim(), &mut text, cancel, on_delta)?;
            check(cancel)?;
            if done {
                return if text.trim().is_empty() {
                    Err(RESPONSE)
                } else {
                    Ok(text)
                };
            }
            data.clear();
        }
        // A truncated stream must not become a successful history entry.
        if n == 0 {
            return Err(RESPONSE);
        }
    }
}

fn event(
    data: &str,
    text: &mut String,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<bool, &'static str> {
    if data == "[DONE]" {
        return Ok(true);
    }
    let chunk: Value = serde_json::from_str(data).map_err(|_| RESPONSE)?;
    let Some((choice, done)) = first_choice(&chunk)? else {
        return Ok(false); // Usage-only frame.
    };
    // Role-only, reasoning and other provider-specific deltas stay private.
    let content = &choice["delta"]["content"];
    if !content.is_null() {
        let delta = content.as_str().ok_or(RESPONSE)?;
        if text.len() + delta.len() > MAX_RESPONSE {
            return Err(LIMIT);
        }
        if !delta.is_empty() {
            check(cancel)?;
            text.push_str(delta);
            on_delta(delta);
        }
    }
    Ok(done)
}

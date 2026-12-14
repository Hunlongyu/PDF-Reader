//! Derive catalog paths from the configured chat endpoint. Never use a
//! different host, a response-supplied URL, or a list of fallback providers.
use super::*;

const MAX_MODELS: usize = 4096;
const CHAT: &str = "/chat/completions";
const ALI_BASE: &str = "/compatible-mode/v1";

fn aliyun(host: &str) -> bool {
    matches!(
        host,
        "dashscope.aliyuncs.com" | "dashscope-intl.aliyuncs.com" | "dashscope-us.aliyuncs.com"
    ) || host.ends_with(".maas.aliyuncs.com")
}

// Expand common SDK base URLs. Preserve full endpoints (including custom
// routes) verbatim, as the credential store is keyed by the full string.
pub(crate) fn chat_endpoint(raw: &str) -> Result<String, &'static str> {
    let (mut url, _) = endpoint(raw)?;
    let path = url.path().trim_end_matches('/');
    let host = url.host_str().unwrap_or_default();
    let base = match path {
        "" => match host {
            "api.deepseek.com" => "",
            "generativelanguage.googleapis.com" => "/v1beta/openai",
            "api.groq.com" => "/openai/v1",
            "openrouter.ai" => "/api/v1",
            "open.bigmodel.cn" | "api.z.ai" => "/api/paas/v4",
            "ark.cn-beijing.volces.com" => "/api/v3",
            _ if aliyun(host) => ALI_BASE,
            _ => "/v1",
        },
        "/v1beta" if host == "generativelanguage.googleapis.com" => "/v1beta/openai",
        p if p.ends_with("/models") => p.strip_suffix("/models").unwrap(),
        p if p.ends_with("/v1beta/openai")
            || matches!(p.rsplit('/').next(), Some("v1" | "v2" | "v3" | "v4")) =>
        {
            p
        }
        _ => return Ok(raw.to_owned()),
    };
    url.set_path(&format!("{base}{CHAT}"));
    validate(url.as_str())?;
    Ok(url.into())
}

fn list_endpoint(raw: &str) -> Result<(String, bool), &'static str> {
    let (mut url, _) = endpoint(raw)?;
    let base = url
        .path()
        .trim_end_matches('/')
        .strip_suffix(CHAT)
        .ok_or("pro.models.unsupported")?;
    let host = url.host_str().unwrap_or_default();
    let dashscope = base == ALI_BASE && aliyun(host) && !host.starts_with("token-plan.");
    let path = if dashscope {
        "/api/v1/models".to_string()
    } else {
        format!("{base}/models")
    };
    url.set_path(&path);
    Ok((url.into(), dashscope))
}

fn model_id(value: &Value) -> Option<&str> {
    let id = value.as_str()?;
    if id.len() > 512 || id.chars().any(char::is_control) || id.trim().is_empty() {
        return None;
    }
    Some(id.trim())
}

fn supports_text_chat(entry: &Value) -> bool {
    // Many services only publish an id. Never infer capabilities from its name.
    let outputs = entry["output_modalities"]
        .as_array()
        .or_else(|| entry["modalities"]["output_modalities"].as_array())
        .or_else(|| entry["architecture"]["output_modalities"].as_array());
    entry["capabilities"]["completion_chat"].as_bool() != Some(false)
        && outputs.is_none_or(|kinds| {
            kinds.iter().any(|kind| {
                kind.as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("text"))
            })
        })
}

/// Discover models without requiring a current model or sending any user text.
pub(crate) fn list_models(
    mut service: Service,
    cancel: &AtomicBool,
) -> Result<Vec<String>, &'static str> {
    let (address, dashscope) = list_endpoint(&service.endpoint)?;
    service.endpoint = address;
    if dashscope {
        return dashscope_pages(|page| get_models_page(&service, cancel, Some(page)));
    }
    let data = get_models_page(&service, cancel, None)?;
    let entries = data["data"].as_array().ok_or(INVALID_CATALOG)?;
    let mut ids: Vec<_> = entries
        .iter()
        .filter(|entry| supports_text_chat(entry))
        .filter_map(|entry| model_id(&entry["id"]))
        .collect();
    if ids.is_empty() {
        return Err("pro.models.empty");
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids
        .into_iter()
        .take(MAX_MODELS)
        .map(str::to_owned)
        .collect())
}

// Model Studio paginates the text generation catalog under output.models.
// Limit requests even when the upstream total is inconsistent.
fn dashscope_pages(
    mut fetch: impl FnMut(u32) -> Result<Value, &'static str>,
) -> Result<Vec<String>, &'static str> {
    let mut names = std::collections::BTreeSet::new();
    let mut seen = 0;
    for page in 1..=20 {
        let result = fetch(page)?;
        let output = &result["output"];
        let entries = output["models"].as_array().ok_or(INVALID_CATALOG)?;
        let before = names.len();
        names.extend(
            entries
                .iter()
                .filter_map(|item| model_id(&item["model"]).map(str::to_owned))
                .take(MAX_MODELS - before),
        );
        seen += entries.len() as u64;
        if names.len() == before
            || names.len() == MAX_MODELS
            || seen >= output["total"].as_u64().unwrap_or(seen)
        {
            break;
        }
    }
    if names.is_empty() {
        return Err("pro.models.empty");
    }
    Ok(names.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_and_models_share_origin_and_provider_prefix() {
        for (raw, base) in [
            ("https://api.openai.com", "https://api.openai.com/v1"),
            ("https://api.deepseek.com/", "https://api.deepseek.com"),
            (
                "https://generativelanguage.googleapis.com/v1beta/openai/",
                "https://generativelanguage.googleapis.com/v1beta/openai",
            ),
            (
                "https://ark.cn-beijing.volces.com/api/v3",
                "https://ark.cn-beijing.volces.com/api/v3",
            ),
            ("https://api.groq.com", "https://api.groq.com/openai/v1"),
            (
                "https://test.example/custom/v1/models",
                "https://test.example/custom/v1",
            ),
            ("http://localhost:11434", "http://localhost:11434/v1"),
            (
                "http://[::1]:1234/tenant%20A/v1",
                "http://[::1]:1234/tenant%20A/v1",
            ),
        ] {
            let chat = chat_endpoint(raw).unwrap();
            assert_eq!(chat, format!("{base}{CHAT}"));
            assert_eq!(chat_endpoint(&chat).unwrap(), chat);
            assert_eq!(
                list_endpoint(&chat).unwrap(),
                (format!("{base}/models"), false)
            );
        }
        assert_eq!(
            list_endpoint("https://proxy.example/foo/chat/completions/").unwrap(),
            ("https://proxy.example/foo/models".to_owned(), false)
        );
        let custom = "https://proxy.example/tenant/action";
        assert_eq!(chat_endpoint(custom).unwrap(), custom);
        assert_eq!(list_endpoint(custom), Err("pro.models.unsupported"));
        for raw in [
            "https://user:pass@example.com/v1",
            "https://example.com/v1?key=secret",
            "http://not-local.test/v1",
        ] {
            assert_eq!(chat_endpoint(raw), Err(ENDPOINT));
        }
    }

    #[test]
    fn model_studio_is_limited_to_official_domains_and_paths() {
        for host in [
            "dashscope.aliyuncs.com",
            "dashscope-intl.aliyuncs.com",
            "ws.cn-beijing.maas.aliyuncs.com",
        ] {
            let chat = chat_endpoint(&format!("https://{host}")).unwrap();
            assert_eq!(
                list_endpoint(&chat).unwrap(),
                (format!("https://{host}/api/v1/models"), true)
            );
        }
        let proxy = "https://dashscope.aliyuncs.com.example/compatible-mode/v1/chat/completions";
        let token = "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1";
        assert_eq!(
            list_endpoint(&chat_endpoint(token).unwrap()).unwrap(),
            (format!("{token}/models"), false)
        );
        assert_eq!(
            list_endpoint(proxy).unwrap(),
            (
                "https://dashscope.aliyuncs.com.example/compatible-mode/v1/models".to_owned(),
                false
            )
        );
    }

    #[test]
    fn model_studio_pagination_stops_at_total_and_deduplicates() {
        let names = dashscope_pages(|page| {
            Ok(match page {
                1 => json!({"output":{"total":3,"models":[{"model":"qwen-b"},{"model":"qwen-a"}]}}),
                2 => json!({"output":{"total":3,"models":[{"model":"qwen-a"}]}}),
                _ => panic!("read beyond the last page"),
            })
        })
        .unwrap();
        assert_eq!(names, ["qwen-a", "qwen-b"]);
        assert_eq!(
            dashscope_pages(|_| Ok(json!({"output":{}}))),
            Err(INVALID_CATALOG)
        );
    }
}

//! Which AI services Flash can talk to, where their keys live and how to
//! reach them. Port of the tables in `app/providers.js`, `app/gateway-url.js`
//! and the endpoints in each provider module.

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// OpenAI Chat Completions, which most gateways speak.
    Chat,
    /// OpenAI's Responses API. Its current models call tools only through it.
    Responses,
}

#[derive(Debug, Clone, Copy)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub endpoint: &'static str,
    pub format: Format,
    /// Where the encrypted key is stored. Two ways to use a service share one.
    pub slot: &'static str,
    pub env: &'static str,
    pub default_model: &'static str,
    pub key_page: &'static str,
}

/// Services this build can run. Live voice, ChatGPT sign-in and on-device
/// models are still only in the Electron build.
pub const PROVIDERS: [Provider; 7] = [
    Provider {
        id: "openai",
        label: "OpenAI",
        endpoint: "https://api.openai.com/v1/responses",
        format: Format::Responses,
        slot: "secret",
        env: "OPENAI_API_KEY",
        default_model: "gpt-6.1-terra",
        key_page: "https://platform.openai.com/api-keys",
    },
    Provider {
        id: "google",
        label: "Google",
        endpoint: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
        format: Format::Chat,
        slot: "geminiSecret",
        env: "GEMINI_API_KEY",
        default_model: "gemini-4-neon",
        key_page: "https://aistudio.google.com/apikey",
    },
    Provider {
        id: "openrouter",
        label: "OpenRouter",
        endpoint: "https://openrouter.ai/api/v1/chat/completions",
        format: Format::Chat,
        slot: "routerSecret",
        env: "OPENROUTER_API_KEY",
        default_model: "openai/gpt-6.1-terra",
        key_page: "https://openrouter.ai/settings/keys",
    },
    Provider {
        id: "vercel",
        label: "Vercel AI Gateway",
        endpoint: "https://ai-gateway.vercel.sh/v1/chat/completions",
        format: Format::Chat,
        slot: "gatewaySecret",
        env: "AI_GATEWAY_API_KEY",
        default_model: "openai/gpt-6.1-terra",
        key_page: "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys&title=AI+Gateway+API+Keys",
    },
    Provider {
        id: "deepseek",
        label: "DeepSeek",
        endpoint: "https://api.deepseek.com/chat/completions",
        format: Format::Chat,
        slot: "deepseekSecret",
        env: "DEEPSEEK_API_KEY",
        default_model: "deepseek-flash",
        key_page: "https://platform.deepseek.com/api_keys",
    },
    Provider {
        id: "trustedrouter",
        label: "TrustedRouter",
        endpoint: "https://api.trustedrouter.com/v1/chat/completions",
        format: Format::Chat,
        slot: "trustedRouterSecret",
        env: "TRUSTEDROUTER_API_KEY",
        default_model: "anthropic/claude-haiku-5.5",
        key_page: "https://trustedrouter.com/console/api-keys",
    },
    Provider {
        id: "custom",
        label: "Custom gateway",
        endpoint: "",
        format: Format::Chat,
        slot: "customSecret",
        env: "OPENSKY_CUSTOM_API_KEY",
        default_model: "",
        key_page: "",
    },
];

/// Services from the Electron build that this build can't run yet.
pub const NOT_YET: [(&str, &str); 8] = [
    ("chatgpt", "ChatGPT"),
    ("api", "OpenAI Realtime"),
    ("gemini", "Gemini Live"),
    ("routerlive", "Gemini Live through OpenRouter"),
    ("here", "Flash on this Mac"),
    ("ollama", "Ollama"),
    ("studio", "MonstarX Studio"),
    ("minicpm", "MiniCPM Live"),
];

pub fn find(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// Keep the existing fallback order, so adding a key doesn't reroute requests.
/// `has_key` answers whether a key exists for a provider id.
pub fn available_key(has_key: impl Fn(&str) -> bool) -> Option<&'static str> {
    [
        "gemini",
        "api",
        "openrouter",
        "vercel",
        "deepseek",
        "trustedrouter",
    ]
    .into_iter()
    .find(|id| has_key(id))
}

/// The slot that stores a provider's key, including the live variants.
pub fn slot(id: &str) -> Option<&'static str> {
    match id {
        "api" => Some("secret"),
        "gemini" => Some("geminiSecret"),
        "routerlive" => Some("routerSecret"),
        _ => find(id).map(|p| p.slot),
    }
}

pub fn env_var(id: &str) -> Option<&'static str> {
    match id {
        "api" => Some("OPENAI_API_KEY"),
        "gemini" => Some("GEMINI_API_KEY"),
        "routerlive" => Some("OPENROUTER_API_KEY"),
        _ => find(id).map(|p| p.env),
    }
}

pub fn model(config: &Map<String, Value>, id: &str) -> String {
    config
        .get("models")
        .and_then(|m| m.get(id))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| find(id).map(|p| p.default_model.to_string()))
        .unwrap_or_default()
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Addresses that only exist inside a home or office network.
pub fn is_private_host(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        let a: u32 = parts[0].parse().unwrap_or(999);
        let b: u32 = parts[1].parse().unwrap_or(999);
        return a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168);
    }
    let v6 = regex::Regex::new(r"^\[(?:f[cd][0-9a-f]{2}|fe[89ab][0-9a-f]):").unwrap();
    let local = regex::Regex::new(r"^[a-z0-9-]+\.local$").unwrap();
    v6.is_match(host) || local.is_match(host)
}

/// Normalize a custom gateway address. Rejects credentials, queries and
/// fragments, and plain HTTP except on this computer or a private network.
pub fn normalize_base_url(value: &str) -> Result<String, String> {
    let bad = "Enter a base URL like https://gateway.example.com/v1 without credentials, a query or a fragment.";
    let input = value.trim();
    let lower = input.to_ascii_lowercase();
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("https://") {
        ("https", &input[input.len() - r.len()..])
    } else if let Some(r) = lower.strip_prefix("http://") {
        ("http", &input[input.len() - r.len()..])
    } else {
        return Err(bad.into());
    };
    if rest.is_empty()
        || rest.starts_with('/')
        || input
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '\\' | '?' | '#'))
    {
        return Err(bad.into());
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err(bad.into());
    }
    let authority = authority.to_ascii_lowercase();
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    if host.is_empty() {
        return Err(bad.into());
    }
    if scheme == "http" && !is_loopback(&host) && !is_private_host(&host) {
        return Err("Use an address that starts with https://. Without it, only servers on your own network are allowed.".into());
    }
    let mut path = path.trim_end_matches('/').to_string();
    if let Some(p) = path.strip_suffix("/chat/completions") {
        path = p.trim_end_matches('/').to_string();
    }
    if path.ends_with("/chat/completions") {
        return Err("Enter the base URL without repeated /chat/completions paths.".into());
    }
    // Drop default ports the way URL.origin does.
    let authority = authority
        .strip_suffix(if scheme == "https" { ":443" } else { ":80" })
        .map(str::to_string)
        .unwrap_or(authority);
    Ok(format!("{scheme}://{authority}{path}"))
}

pub fn custom_endpoint(root: &str) -> String {
    let azure = regex::Regex::new(r"^https://[a-z0-9-]+\.openai\.azure\.com$").unwrap();
    if azure.is_match(root) {
        format!("{root}/openai/v1/chat/completions")
    } else {
        format!("{root}/chat/completions")
    }
}

/// Extra request fields and headers for a service.
pub fn extras(id: &str) -> (Value, Vec<(&'static str, &'static str)>) {
    match id {
        "google" => (json!({ "reasoning_effort": "low" }), vec![]),
        "openrouter" => (json!({}), vec![("X-Title", "Flash")]),
        _ => (json!({}), vec![]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_addresses() {
        assert_eq!(
            normalize_base_url("https://gw.example.com/v1/").unwrap(),
            "https://gw.example.com/v1"
        );
        assert_eq!(
            normalize_base_url("https://gw.example.com/v1/chat/completions").unwrap(),
            "https://gw.example.com/v1"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/v1").unwrap(),
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            normalize_base_url("http://192.168.1.20:8000").unwrap(),
            "http://192.168.1.20:8000"
        );
        assert!(normalize_base_url("http://example.com/v1").is_err());
        assert!(normalize_base_url("https://user:pw@example.com").is_err());
        assert!(normalize_base_url("https://example.com/v1?x=1").is_err());
        assert!(normalize_base_url("ftp://example.com").is_err());
        assert!(normalize_base_url("http://8.8.8.8").is_err());
        assert!(is_private_host("172.20.0.1"));
        assert!(!is_private_host("172.40.0.1"));
        assert_eq!(
            custom_endpoint("https://acme.openai.azure.com"),
            "https://acme.openai.azure.com/openai/v1/chat/completions"
        );
    }

    #[test]
    fn key_fallback_order() {
        assert_eq!(
            available_key(|id| id == "deepseek" || id == "vercel"),
            Some("vercel")
        );
        assert_eq!(available_key(|_| false), None);
        assert_eq!(slot("routerlive"), Some("routerSecret"));
    }
}

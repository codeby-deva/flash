//! Services people can pick on the "Connect your AI" screen. Each one is an
//! OpenAI-compatible address, so they all connect the same way as your own
//! server: the address, a key and a model.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    /// Where requests go. Chat completions are sent to `{root}/chat/completions`.
    pub root: &'static str,
    /// Where to get a key. Opened only from this list, never from page text.
    #[serde(rename = "keyPage")]
    pub key_page: &'static str,
}

pub const PRESETS: [Preset; 9] = [
    Preset {
        id: "openai",
        name: "OpenAI",
        root: "https://api.openai.com/v1",
        key_page: "https://platform.openai.com/api-keys",
    },
    Preset {
        id: "anthropic",
        name: "Claude",
        root: "https://api.anthropic.com/v1",
        key_page: "https://console.anthropic.com/settings/keys",
    },
    Preset {
        id: "google",
        name: "Google",
        root: "https://generativelanguage.googleapis.com/v1beta/openai",
        key_page: "https://aistudio.google.com/apikey",
    },
    Preset {
        id: "xai",
        name: "xAI Grok",
        root: "https://api.x.ai/v1",
        key_page: "https://console.x.ai",
    },
    Preset {
        id: "openrouter",
        name: "OpenRouter",
        root: "https://openrouter.ai/api/v1",
        key_page: "https://openrouter.ai/settings/keys",
    },
    Preset {
        id: "deepseek",
        name: "DeepSeek",
        root: "https://api.deepseek.com/v1",
        key_page: "https://platform.deepseek.com/api_keys",
    },
    Preset {
        id: "mistral",
        name: "Mistral",
        root: "https://api.mistral.ai/v1",
        key_page: "https://console.mistral.ai/api-keys",
    },
    Preset {
        id: "groq",
        name: "Groq",
        root: "https://api.groq.com/openai/v1",
        key_page: "https://console.groq.com/keys",
    },
    Preset {
        id: "vercel",
        name: "Vercel",
        root: "https://ai-gateway.vercel.sh/v1",
        key_page: "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys&title=AI+Gateway+API+Keys",
    },
];

pub fn find(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// The preset an address belongs to, so Settings can name it.
pub fn for_root(root: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.root == root)
}

/// Anthropic reads its key from its own header on some endpoints.
pub fn is_anthropic(root: &str) -> bool {
    root.starts_with("https://api.anthropic.com/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::normalize_base_url;

    #[test]
    fn every_root_is_already_normalized() {
        // A preset saved as typed must match itself when read back.
        for p in PRESETS {
            assert_eq!(
                normalize_base_url(p.root).as_deref(),
                Ok(p.root),
                "{}",
                p.id
            );
            assert!(p.key_page.starts_with("https://"), "{}", p.id);
        }
    }

    #[test]
    fn finds_by_id_and_root() {
        assert_eq!(find("xai").map(|p| p.name), Some("xAI Grok"));
        assert_eq!(
            for_root("https://api.anthropic.com/v1").map(|p| p.id),
            Some("anthropic")
        );
        assert!(find("devin").is_none());
        assert!(is_anthropic("https://api.anthropic.com/v1"));
        assert!(!is_anthropic("https://api.anthropic.com.evil.test/v1"));
    }
}

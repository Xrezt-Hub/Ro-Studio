//! Persistent settings for the built-in dockable AI Assistant panel.
//! Stored in `$XDG_CONFIG_HOME/rostudio/assistant.json` (0600 on Unix).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

fn default_temperature() -> f32 {
    0.7
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Gemini,
    OpenAi,
    Claude,
    OpenRouter,
    Custom,
}

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::Gemini,
        Provider::OpenAi,
        Provider::Claude,
        Provider::OpenRouter,
        Provider::Custom,
    ];

    pub fn storage_key(self) -> &'static str {
        match self {
            Provider::Gemini => "gemini",
            Provider::OpenAi => "openai",
            Provider::Claude => "claude",
            Provider::OpenRouter => "openrouter",
            Provider::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Gemini => "Google Gemini",
            Provider::OpenAi => "OpenAI",
            Provider::Claude => "Anthropic Claude",
            Provider::OpenRouter => "OpenRouter",
            Provider::Custom => "Custom (OpenAI-compatible)",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Provider::Gemini => "gemini-2.5-flash",
            Provider::OpenAi => "gpt-4o-mini",
            Provider::Claude => "claude-sonnet-4-20250514",
            Provider::OpenRouter => "google/gemini-2.5-flash",
            Provider::Custom => "llama3.1",
        }
    }

    pub fn known_models(self) -> &'static [&'static str] {
        match self {
            Provider::Gemini => &[
                "gemini-2.5-pro",
                "gemini-2.5-flash",
                "gemini-2.5-flash-lite",
                "gemini-2.0-flash",
                "gemini-2.0-flash-lite",
                "gemini-1.5-pro",
                "gemini-1.5-flash",
            ],
            Provider::OpenAi => &[
                "gpt-4.1",
                "gpt-4.1-mini",
                "gpt-4.1-nano",
                "gpt-4o",
                "gpt-4o-mini",
                "o4-mini",
                "o3-mini",
                "o3",
            ],
            Provider::Claude => &[
                "claude-opus-4-20250514",
                "claude-sonnet-4-20250514",
                "claude-3-7-sonnet-20250219",
                "claude-3-5-sonnet-20241022",
                "claude-3-5-haiku-20241022",
            ],
            Provider::OpenRouter => &[
                "google/gemini-2.5-flash",
                "google/gemini-2.5-pro",
                "anthropic/claude-sonnet-4",
                "openai/gpt-4.1",
                "openai/gpt-4o-mini",
                "deepseek/deepseek-r1",
            ],
            Provider::Custom => &["llama3.1", "qwen2.5-coder", "deepseek-r1"],
        }
    }

    pub fn default_endpoint(self) -> &'static str {
        match self {
            Provider::Gemini => {
                "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
            }
            Provider::OpenAi => "https://api.openai.com/v1/chat/completions",
            Provider::Claude => "https://api.anthropic.com/v1/messages",
            Provider::OpenRouter => "https://openrouter.ai/api/v1/chat/completions",
            Provider::Custom => "http://127.0.0.1:11434/v1/chat/completions",
        }
    }

    pub fn key_hint(self) -> &'static str {
        match self {
            Provider::Gemini => "AIza...",
            Provider::OpenAi => "sk-...",
            Provider::Claude => "sk-ant-...",
            Provider::OpenRouter => "sk-or-...",
            Provider::Custom => "Optional API key",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AssistantSettings {
    pub provider: Provider,
    pub api_key: String,
    #[serde(default)]
    pub provider_keys: BTreeMap<String, String>,
    pub model: String,
    pub custom_endpoint: String,
    pub include_selection: bool,
    pub max_tool_rounds: usize,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default)]
    pub custom_instructions: String,
}

impl Default for AssistantSettings {
    fn default() -> Self {
        Self {
            provider: Provider::Gemini,
            api_key: String::new(),
            provider_keys: BTreeMap::new(),
            model: Provider::Gemini.default_model().to_string(),
            custom_endpoint: Provider::Custom.default_endpoint().to_string(),
            include_selection: true,
            max_tool_rounds: 12,
            temperature: default_temperature(),
            custom_instructions: String::new(),
        }
    }
}

impl AssistantSettings {
    pub fn endpoint(&self) -> String {
        if self.provider == Provider::Custom {
            let trimmed = self.custom_endpoint.trim();
            if trimmed.is_empty() {
                Provider::Custom.default_endpoint().to_string()
            } else if trimmed.ends_with("/chat/completions") || trimmed.ends_with("/messages") {
                trimmed.to_string()
            } else {
                format!("{}/chat/completions", trimmed.trim_end_matches('/'))
            }
        } else {
            self.provider.default_endpoint().to_string()
        }
    }

    pub fn effective_model(&self) -> &str {
        let m = self.model.trim();
        if m.is_empty() {
            self.provider.default_model()
        } else {
            m
        }
    }

    /// Compact label for the inline model switcher pill.
    pub fn short_model_name(&self) -> String {
        let raw = self.effective_model();
        let stripped = raw.strip_prefix("models/").unwrap_or(raw);
        let tail = stripped.rsplit('/').next().unwrap_or(stripped);
        tail.to_string()
    }

    pub fn is_configured(&self) -> bool {
        self.provider == Provider::Custom || !self.api_key.trim().is_empty()
    }

    /// Keeps `provider_keys` in sync with the active `provider` + `api_key`.
    pub fn sync_current_provider_key(&mut self) {
        let key = self.provider.storage_key().to_string();
        if self.api_key.trim().is_empty() {
            self.provider_keys.remove(&key);
        } else {
            self.provider_keys.insert(key, self.api_key.clone());
        }
    }

    /// Switches to `next` provider while preserving per-provider API keys.
    pub fn switch_provider(&mut self, next: Provider) {
        if self.provider == next {
            return;
        }
        self.sync_current_provider_key();
        self.provider = next;
        self.api_key = self
            .provider_keys
            .get(next.storage_key())
            .cloned()
            .unwrap_or_default();
        self.model = next.default_model().to_string();
    }

    pub fn config_path() -> Option<PathBuf> {
        if let Ok(p) = std::env::var("ROSTUDIO_ASSISTANT_SETTINGS") {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        #[cfg(target_os = "android")]
        {
            return Some(rostudio_core::android_dirs::config_dir().join("assistant.json"));
        }
        #[cfg(not(target_os = "android"))]
        {
            dirs::config_dir().map(|d| d.join("rostudio").join("assistant.json"))
        }
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut s: Self = serde_json::from_str(&text).unwrap_or_default();
        let pk = s.provider.storage_key().to_string();
        if !s.api_key.trim().is_empty() {
            s.provider_keys
                .entry(pk)
                .or_insert_with(|| s.api_key.clone());
        } else if let Some(stored) = s.provider_keys.get(&pk) {
            s.api_key = stored.clone();
        }
        s.temperature = s.temperature.clamp(0.0, 2.0);
        s
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::config_path() else {
            return Err("Config directory is unavailable".into());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create config folder: {e}"))?;
        }
        let mut to_save = self.clone();
        to_save.sync_current_provider_key();
        to_save.temperature = to_save.temperature.clamp(0.0, 2.0);
        let json = serde_json::to_string_pretty(&to_save)
            .map_err(|e| format!("Could not serialize Assistant settings: {e}"))?;
        std::fs::write(&path, json)
            .map_err(|e| format!("Could not save Assistant settings: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_endpoints_and_custom_normalization() {
        let mut s = AssistantSettings::default();
        assert_eq!(s.provider, Provider::Gemini);
        assert!(s.endpoint().contains("generativelanguage.googleapis.com"));
        assert!(!s.is_configured());
        assert!((s.temperature - 0.7).abs() < 1e-6);

        s.provider = Provider::Custom;
        s.custom_endpoint = "http://localhost:11434/v1/".into();
        assert_eq!(s.endpoint(), "http://localhost:11434/v1/chat/completions");
        assert!(s.is_configured());
    }

    #[test]
    fn provider_key_switching_preserves_keys() {
        let mut s = AssistantSettings::default();
        s.api_key = "AIza-test".into();
        s.switch_provider(Provider::OpenAi);
        assert!(s.api_key.is_empty());
        assert_eq!(s.provider_keys.get("gemini").map(String::as_str), Some("AIza-test"));

        s.api_key = "sk-openai-test".into();
        s.switch_provider(Provider::Gemini);
        assert_eq!(s.api_key, "AIza-test");
        assert_eq!(s.provider_keys.get("openai").map(String::as_str), Some("sk-openai-test"));
    }
}

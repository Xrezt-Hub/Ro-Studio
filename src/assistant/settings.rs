//! Persistent settings for the built-in dockable AI Assistant panel.
//! Stored in `$XDG_CONFIG_HOME/rostudio/assistant.json` (0600 on Unix).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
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

    pub fn default_endpoint(self) -> &'static str {
        match self {
            Provider::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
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
    pub model: String,
    pub custom_endpoint: String,
    pub include_selection: bool,
    pub max_tool_rounds: usize,
}

impl Default for AssistantSettings {
    fn default() -> Self {
        Self {
            provider: Provider::Gemini,
            api_key: String::new(),
            model: Provider::Gemini.default_model().to_string(),
            custom_endpoint: Provider::Custom.default_endpoint().to_string(),
            include_selection: true,
            max_tool_rounds: 12,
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

    pub fn is_configured(&self) -> bool {
        self.provider == Provider::Custom || !self.api_key.trim().is_empty()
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
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::config_path() else {
            return Err("Config directory is unavailable".into());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create config folder: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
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

        s.provider = Provider::Custom;
        s.custom_endpoint = "http://localhost:11434/v1/".into();
        assert_eq!(s.endpoint(), "http://localhost:11434/v1/chat/completions");
        assert!(s.is_configured());
    }
}

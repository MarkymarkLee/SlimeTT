use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// "RightOption", "RightCommand", or a chord like "Ctrl+Alt+Space".
    pub hotkey: String,
    /// Optional second hotkey, same format; "" = none.
    pub hotkey2: String,
    /// Key into asr::CATALOG.
    pub asr_model: String,
    /// Keys into asr::LANGUAGES, the main language first. Whisper only writes in these.
    pub languages: Vec<String>,
    pub llm_enabled: bool,
    /// Key into llm::PROVIDERS: "custom" (the server at llm_url/llm_model) or a hosted provider.
    pub llm_backend: String,
    /// API key for a hosted provider.
    // shortcut: kept in settings.toml (readable only by the user), move to the Keychain if that isn't enough
    pub llm_key: String,
    /// Model for a hosted provider; "" = that provider's default.
    pub llm_hosted_model: String,
    pub llm_url: String,
    pub llm_model: String,
    pub polish: bool,
    /// "bottom" | "top"
    pub popup_position: String,
    /// "" = system default input device
    pub input_device: String,
    pub sounds: bool,
    /// Welcome/permissions window was completed or dismissed once.
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "RightOption".into(),
            hotkey2: String::new(),
            asr_model: crate::asr::DEFAULT_MODEL.into(),
            languages: vec!["en".into()],
            llm_enabled: false, // nothing to clean up with until a server or a key is set
            llm_backend: "custom".into(),
            llm_key: String::new(),
            llm_hosted_model: String::new(),
            llm_url: "http://127.0.0.1:11434".into(),
            llm_model: "Qwen3.6-35B-A3B-MLX-4bit".into(),
            polish: false,
            popup_position: "bottom".into(),
            input_device: String::new(),
            sounds: true,
            onboarded: false,
        }
    }
}

pub fn app_dir() -> PathBuf {
    let d = dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("stt");
    std::fs::create_dir_all(&d).ok();
    d
}

pub fn models_dir() -> PathBuf {
    let d = app_dir().join("models");
    std::fs::create_dir_all(&d).ok();
    d
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(app_dir().join("settings.toml"))
            .ok()
            .and_then(|s| toml::from_str(&s).map_err(|e| log::warn!("settings.toml: {e}")).ok())
            .map(|mut s: Self| {
                // settings from before the move to Whisper name a model that no longer exists: set up again
                if crate::asr::spec(&s.asr_model).is_none() {
                    s.asr_model = crate::asr::DEFAULT_MODEL.into();
                    s.onboarded = false;
                }
                // "openai" used to mean any OpenAI-compatible server, and Apple's on-device model is gone
                if matches!(s.llm_backend.as_str(), "openai" | "apple") {
                    s.llm_backend = "custom".into();
                }
                s
            })
            .unwrap_or_default()
    }
    pub fn save(&self) {
        use std::os::unix::fs::PermissionsExt;
        let path = app_dir().join("settings.toml");
        let done = std::fs::write(&path, toml::to_string_pretty(self).unwrap())
            .and_then(|_| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))); // it can hold an API key
        if let Err(e) = done {
            log::error!("save settings: {e}");
        }
    }
}

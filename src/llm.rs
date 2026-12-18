//! OpenAI-compatible chat client for the cleanup pass: the user's own server, or a hosted provider with an API key.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::time::Duration;

pub const STRICT_PROMPT: &str = include_str!("../assets/prompts/cleanup.txt");
pub const POLISH_EXTRA: &str = include_str!("../assets/prompts/polish.txt");

pub struct Provider {
    /// What settings.toml stores.
    pub key: &'static str,
    pub label: &'static str,
    /// Base URL; "" for the user's own server, whose address is in the settings.
    pub url: &'static str,
    /// Model used until the user names another.
    pub model: &'static str,
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        key: "custom",
        label: "Your own server",
        url: "",
        model: "",
    },
    Provider {
        key: "openai-api",
        label: "OpenAI",
        url: "https://api.openai.com",
        model: "gpt-4.1-mini",
    },
    // Anthropic's OpenAI-compatible endpoint, so one request shape serves every provider
    Provider {
        key: "anthropic",
        label: "Anthropic",
        url: "https://api.anthropic.com",
        model: "claude-haiku-5-5",
    },
    Provider {
        key: "openrouter",
        label: "OpenRouter",
        url: "https://openrouter.ai/api",
        model: "openai/gpt-4.1-mini",
    },
];

pub fn provider(key: &str) -> &'static Provider {
    PROVIDERS.iter().find(|p| p.key == key).unwrap_or(&PROVIDERS[0])
}

/// Where cleanup requests go: resolved from the settings.
#[derive(Clone, PartialEq)]
pub struct Endpoint {
    pub url: String,
    pub model: String,
    /// API key, "" for a server that needs none.
    pub key: String,
    hosted: bool,
}

pub fn endpoint(s: &crate::config::Settings) -> Endpoint {
    let p = provider(&s.llm_backend);
    if p.url.is_empty() {
        return Endpoint {
            url: s.llm_url.clone(),
            model: s.llm_model.clone(),
            key: String::new(),
            hosted: false,
        };
    }
    let model = if s.llm_hosted_model.trim().is_empty() {
        p.model
    } else {
        s.llm_hosted_model.trim()
    };
    Endpoint {
        url: p.url.into(),
        model: model.into(),
        key: s.llm_key.trim().into(),
        hosted: true,
    }
}

/// Usable right now? A hosted provider only needs a key (a wrong one shows up as a failed cleanup, and the
/// words are then pasted as spoken); the user's own server has to answer.
pub fn healthy(ep: &Endpoint) -> bool {
    if ep.hosted {
        return !ep.key.is_empty();
    }
    // oMLX and LM Studio answer /health; Ollama only /v1/models
    ["/health", "/v1/models"].iter().any(|path| {
        ureq::get(&format!("{}{path}", ep.url))
            .config()
            .timeout_global(Some(Duration::from_millis(800)))
            .build()
            .call()
            .is_ok()
    })
}

pub fn models(url: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct M {
        id: String,
    }
    #[derive(Deserialize)]
    struct R {
        data: Vec<M>,
    }
    ureq::get(&format!("{url}/v1/models"))
        .config()
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .call()
        .ok()
        .and_then(|mut r| r.body_mut().read_json::<R>().ok())
        .map(|r| {
            r.data
                .into_iter()
                .map(|m| m.id)
                .filter(|id| !id.to_lowercase().contains("asr") && !id.contains("parakeet"))
                .collect()
        })
        .unwrap_or_default()
}

/// `script` is `asr::script_rule`: which Chinese script to write, or "".
pub fn cleanup(ep: &Endpoint, polish: bool, script: &str, vocab: &str, raw: &str) -> Result<String> {
    let strict = STRICT_PROMPT.replace("{script}", script);
    let system = if polish {
        format!("{strict}\n{POLISH_EXTRA}{vocab}")
    } else {
        format!("{strict}{vocab}")
    };
    chat(ep, &system, raw)
}

const KEEP_FIX_PROMPT: &str = "You maintain the auto-replace list of a dictation app. The user edited the speech recognizer's output. \
Decide whether that edit should be applied automatically to everything they dictate from now on.
ALWAYS: the recognizer misheard a name, a technical term or a sound-alike word, and the heard text is not something the user would normally want written (\"League\" -> \"Lee\", \"Any Gamer\" -> \"AniGamer\").
ONCE: the heard text is an ordinary word or phrase that is often correct as it is (\"to\" -> \"do\", \"if we were\" -> \"everywhere\"), or the user changed the meaning or reworded.
The same edit seen several times is evidence for ALWAYS, but never enough for an everyday word.
Answer with one word: ALWAYS or ONCE.";

/// Ask the model whether a learned swap is a real mishearing worth applying every time (true) or a one-off edit.
pub fn keep_fix(ep: &Endpoint, heard: &str, write: &str, seen: u32, before: &str, after: &str) -> Result<bool> {
    let user = format!(
        "heard: {heard}\nuser changed it to: {write}\ntimes seen: {seen}\ntext before the edit: {before}\ntext after the edit: {after}"
    );
    Ok(chat(ep, KEEP_FIX_PROMPT, &user)?.to_uppercase().contains("ALWAYS"))
}

fn chat(ep: &Endpoint, system: &str, user: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Msg {
        content: String,
    }
    #[derive(Deserialize)]
    struct Choice {
        message: Msg,
    }
    #[derive(Deserialize)]
    struct R {
        choices: Vec<Choice>,
    }
    let mut body = serde_json::json!({
        "model": ep.model,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        "stream": false,
    });
    if !ep.hosted {
        // local servers: deterministic, bounded, and no thinking block. Hosted APIs differ on which of these
        // they accept (some models refuse a temperature or `max_tokens`), so they get the bare request.
        body["temperature"] = 0.into();
        body["max_tokens"] = 1024.into();
        body["chat_template_kwargs"] = serde_json::json!({"enable_thinking": false});
    }
    let mut req = ureq::post(&format!("{}/v1/chat/completions", ep.url));
    if !ep.key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", ep.key));
    }
    let r: R = req
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .send_json(body)
        .context("llm request")?
        .body_mut()
        .read_json()
        .context("llm response")?;
    let out = r.choices.into_iter().next().context("no choices")?.message.content;
    // guard: strip a leaked thinking block if the template ignored enable_thinking
    let out = match out.rfind("</think>") {
        Some(i) => &out[i + 8..],
        None => &out[..],
    };
    Ok(out.trim().to_string())
}

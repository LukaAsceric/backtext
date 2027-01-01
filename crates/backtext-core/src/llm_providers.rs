//! Catalog of API providers that speak OpenAI Chat Completions.
//!
//! A new provider needs an entry here and the same entry in `src/lib/llmProviders.ts`
//! (`llm_providers.test.tsx` checks that both match).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatLlmProvider {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    /// Full model list URL, because not every provider serves `{base_url}/models`.
    pub models_url: &'static str,
    /// Documented models. The first one is the default.
    pub models: &'static [&'static str],
    pub env_var: &'static str,
}

impl CompatLlmProvider {
    pub fn default_model(&self) -> &'static str {
        self.models.first().copied().unwrap_or_default()
    }

    pub fn secret_key(&self) -> String {
        format!("{}_api_key", self.id)
    }

    /// Groq keys were only ever added for speech-to-text, so the automatic mode must not start
    /// sending meeting content to a Groq LLM without the user choosing it.
    pub fn used_by_hybrid_auto(&self) -> bool {
        self.id != "groq"
    }
}

pub const COMPAT_LLM_PROVIDERS: &[CompatLlmProvider] = &[
    CompatLlmProvider {
        id: "deepseek",
        label: "DeepSeek",
        base_url: "https://api.deepseek.com",
        models_url: "https://api.deepseek.com/models",
        models: &["deepseek-flash", "deepseek-v4-pro"],
        env_var: "DEEPSEEK_API_KEY",
    },
    CompatLlmProvider {
        id: "mistral",
        label: "Mistral AI",
        base_url: "https://api.mistral.ai/v1",
        models_url: "https://api.mistral.ai/v1/models",
        models: &["mistral-large-latest", "mistral-5-flash"],
        env_var: "MISTRAL_API_KEY",
    },
    CompatLlmProvider {
        id: "xai",
        label: "xAI Grok",
        base_url: "https://api.grok.com/v1",
        models_url: "https://api.grok.com/v1/language-models",
        models: &["grok-4.7", "grok-4.6"],
        env_var: "XAI_API_KEY",
    },
    CompatLlmProvider {
        id: "groq",
        label: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        models_url: "https://api.groq.com/openai/v1/models",
        models: &[
            "openai/gpt-oss-120b",
            "openai/gpt-oss-20b",
            "llama-3.3-70b-versatile",
        ],
        env_var: "GROQ_API_KEY",
    },
    CompatLlmProvider {
        id: "cohere",
        label: "Cohere",
        base_url: "https://api.cohere.ai/compatibility/v1",
        models_url: "https://api.cohere.com/v1/models?endpoint=chat&page_size=1000",
        models: &["command-a-plus-05-2026"],
        env_var: "COHERE_API_KEY",
    },
    CompatLlmProvider {
        id: "moonshot",
        label: "Moonshot Kimi",
        base_url: "https://api.moonshot.ai/v1",
        models_url: "https://api.moonshot.ai/v1/models",
        models: &["kimi-k3.2-flash", "kimi-k3.1-pro", "kimi-k3"],
        env_var: "MOONSHOT_API_KEY",
    },
    CompatLlmProvider {
        id: "qwen",
        label: "Alibaba Qwen",
        base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        models_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/models",
        models: &["qwen3.7-plus", "qwen3.8-flash"],
        env_var: "DASHSCOPE_API_KEY",
    },
    CompatLlmProvider {
        id: "zai",
        label: "Z.ai GLM",
        base_url: "https://api.z.ai/api/paas/v4",
        models_url: "https://api.z.ai/api/paas/v4/models",
        models: &["glm-5.4", "glm-5.3-flash", "glm-5.3"],
        env_var: "ZAI_API_KEY",
    },
    CompatLlmProvider {
        id: "minimax",
        label: "MiniMax",
        base_url: "https://api.minimax.io/v1",
        models_url: "https://api.minimax.io/v1/models",
        models: &["MiniMax-M3.1-Flash", "MiniMax-M3"],
        env_var: "MINIMAX_API_KEY",
    },
    CompatLlmProvider {
        id: "together",
        label: "Together AI",
        base_url: "https://api.together.ai/v1",
        models_url: "https://api.together.ai/v1/models",
        models: &[
            "deepseek-ai/DeepSeek-V4.1-Flash-1214",
            "zai-org/GLM-5.3-Flash",
            "moonshotai/Kimi-K3",
        ],
        env_var: "TOGETHER_API_KEY",
    },
    CompatLlmProvider {
        id: "fireworks",
        label: "Fireworks AI",
        base_url: "https://api.fireworks.ai/inference/v1",
        models_url: "https://api.fireworks.ai/v1/accounts/fireworks/models?filter=supports_serverless%3Dtrue&pageSize=200",
        models: &["accounts/fireworks/models/glm-5p3-flash"],
        env_var: "FIREWORKS_API_KEY",
    },
    CompatLlmProvider {
        id: "cerebras",
        label: "Cerebras",
        base_url: "https://api.cerebras.ai/v1",
        models_url: "https://api.cerebras.ai/v1/models",
        models: &["gpt-oss-120b", "qwen-3.8-27b"],
        env_var: "CEREBRAS_API_KEY",
    },
];

pub fn compat_llm_provider(id: &str) -> Option<&'static CompatLlmProvider> {
    COMPAT_LLM_PROVIDERS.iter().find(|p| p.id == id)
}

/// Successor of a model its provider has shut down (OpenAI: shutdown on 2027-01-14), so that
/// saved settings keep working.
pub fn replacement_for_retired_model(provider: &str, model: &str) -> Option<&'static str> {
    if !matches!(provider, "anthropic" | "openai" | "gemini" | "hybrid_auto") {
        return None;
    }
    match model.trim() {
        "claude-sonnet-4-20250514" | "claude-3-7-sonnet-latest" | "claude-3-7-sonnet-20250219" => {
            Some("claude-sonnet-5-6")
        }
        "claude-3-5-haiku-latest" | "claude-3-5-haiku-20241022" => Some("claude-haiku-5-5"),
        "gpt-4o-mini" | "gpt-4.1" | "gpt-4.1-mini" | "o4-mini" => Some("gpt-6-luna"),
        "gemini-2.0-flash" => Some("gemini-3.8-flash"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_are_complete_https_and_unique() {
        for (i, p) in COMPAT_LLM_PROVIDERS.iter().enumerate() {
            assert!(p.base_url.starts_with("https://") && !p.base_url.ends_with('/'));
            assert!(p.models_url.starts_with("https://"));
            assert!(!p.default_model().is_empty());
            assert!(!COMPAT_LLM_PROVIDERS[..i].iter().any(|o| o.id == p.id));
        }
        // Shares the key that is already stored for Groq speech-to-text.
        assert_eq!(
            compat_llm_provider("groq").unwrap().secret_key(),
            "groq_api_key"
        );
        assert!(!compat_llm_provider("groq").unwrap().used_by_hybrid_auto());
    }

    #[test]
    fn retired_models_are_replaced_only_for_the_original_provider() {
        assert_eq!(
            replacement_for_retired_model("anthropic", "claude-sonnet-4-20250514"),
            Some("claude-sonnet-5-6")
        );
        assert_eq!(
            replacement_for_retired_model("custom:ep_1", "claude-sonnet-4-20250514"),
            None
        );
        assert_eq!(
            replacement_for_retired_model("anthropic", "claude-opus-5-6"),
            None
        );
    }
}

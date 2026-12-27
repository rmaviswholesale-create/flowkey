use std::collections::HashMap;
use std::sync::Mutex;

use thiserror::Error;

pub const KEY_GROQ: &str = "groq_api_key";
pub const KEY_OPENAI: &str = "openai_api_key";
pub const KEY_DEEPGRAM: &str = "deepgram_api_key";
pub const KEY_CUSTOM_STT: &str = "custom_stt_api_key";
pub const KEY_LLM: &str = "llm_api_key";

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("secret store I/O error: {0}")]
    Io(String),
    #[error("secret store platform error: {0}")]
    Platform(String),
    #[error("secret store serialization error: {0}")]
    Serialization(String),
}

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, key: &str, value: &str) -> Result<(), SecretError>;
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

#[derive(Debug, Default)]
pub struct MemorySecretStore {
    inner: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| SecretError::Platform("memory secret store lock poisoned".to_string()))?;
        Ok(guard.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| SecretError::Platform("memory secret store lock poisoned".to_string()))?;
        guard.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| SecretError::Platform("memory secret store lock poisoned".to_string()))?;
        guard.remove(key);
        Ok(())
    }
}

#[derive(Debug)]
pub struct EnvFallbackSecretStore<S: SecretStore> {
    inner: S,
}

impl<S: SecretStore> EnvFallbackSecretStore<S> {
    pub fn new(inner: S) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }
}

fn env_vars_for_key(key: &str) -> &'static [&'static str] {
    match key {
        KEY_GROQ => &["FLOWKEY_GROQ_API_KEY", "GROQ_API_KEY"],
        KEY_OPENAI => &["FLOWKEY_OPENAI_API_KEY", "OPENAI_API_KEY"],
        KEY_DEEPGRAM => &["FLOWKEY_DEEPGRAM_API_KEY", "DEEPGRAM_API_KEY"],
        KEY_CUSTOM_STT => &["FLOWKEY_CUSTOM_STT_API_KEY"],
        KEY_LLM => &["FLOWKEY_LLM_API_KEY"],
        _ => &[],
    }
}

impl<S: SecretStore> SecretStore for EnvFallbackSecretStore<S> {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        if let Some(val) = self.inner.get(key)? {
            return Ok(Some(val));
        }
        for var in env_vars_for_key(key) {
            if let Ok(val) = std::env::var(var) {
                if !val.trim().is_empty() {
                    return Ok(Some(val));
                }
            }
        }
        Ok(None)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        self.inner.set(key, value)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.inner.delete(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn memory_secret_store_crud() {
        let store = MemorySecretStore::new();
        assert_eq!(store.get(KEY_GROQ).unwrap(), None);
        store.set(KEY_GROQ, "gsk_123").unwrap();
        assert_eq!(store.get(KEY_GROQ).unwrap(), Some("gsk_123".to_string()));
        store.set(KEY_GROQ, "gsk_456").unwrap();
        assert_eq!(store.get(KEY_GROQ).unwrap(), Some("gsk_456".to_string()));
        store.delete(KEY_GROQ).unwrap();
        assert_eq!(store.get(KEY_GROQ).unwrap(), None);
    }

    #[test]
    fn env_fallback_prefers_inner_then_env_vars() {
        let _guard = ENV_LOCK.lock().unwrap();
        let inner = MemorySecretStore::new();
        let store = EnvFallbackSecretStore::new(inner);

        let prev_flowkey = std::env::var("FLOWKEY_CUSTOM_STT_API_KEY").ok();
        let prev_llm = std::env::var("FLOWKEY_LLM_API_KEY").ok();

        std::env::set_var("FLOWKEY_CUSTOM_STT_API_KEY", "env-custom-key");
        assert_eq!(
            store.get(KEY_CUSTOM_STT).unwrap(),
            Some("env-custom-key".to_string())
        );

        // Inner overrides environment.
        store.set(KEY_CUSTOM_STT, "vault-custom-key").unwrap();
        assert_eq!(
            store.get(KEY_CUSTOM_STT).unwrap(),
            Some("vault-custom-key".to_string())
        );

        // Blank env var is ignored.
        std::env::set_var("FLOWKEY_LLM_API_KEY", "   ");
        assert_eq!(store.get(KEY_LLM).unwrap(), None);

        // Unknown key returns None.
        assert_eq!(store.get("unknown_key").unwrap(), None);

        match prev_flowkey {
            Some(v) => std::env::set_var("FLOWKEY_CUSTOM_STT_API_KEY", v),
            None => std::env::remove_var("FLOWKEY_CUSTOM_STT_API_KEY"),
        }
        match prev_llm {
            Some(v) => std::env::set_var("FLOWKEY_LLM_API_KEY", v),
            None => std::env::remove_var("FLOWKEY_LLM_API_KEY"),
        }
    }

    #[test]
    fn env_fallback_checks_provider_specific_and_standard_env_vars() {
        let _guard = ENV_LOCK.lock().unwrap();
        let store = EnvFallbackSecretStore::new(MemorySecretStore::new());

        let vars = [
            "FLOWKEY_GROQ_API_KEY",
            "GROQ_API_KEY",
            "FLOWKEY_OPENAI_API_KEY",
            "OPENAI_API_KEY",
            "FLOWKEY_DEEPGRAM_API_KEY",
            "DEEPGRAM_API_KEY",
        ];
        let saved: Vec<(String, Option<String>)> = vars
            .iter()
            .map(|&v| (v.to_string(), std::env::var(v).ok()))
            .collect();
        for v in vars {
            std::env::remove_var(v);
        }

        std::env::set_var("GROQ_API_KEY", "groq-std");
        assert_eq!(store.get(KEY_GROQ).unwrap(), Some("groq-std".to_string()));
        std::env::set_var("FLOWKEY_GROQ_API_KEY", "groq-pref");
        assert_eq!(store.get(KEY_GROQ).unwrap(), Some("groq-pref".to_string()));

        std::env::set_var("OPENAI_API_KEY", "openai-std");
        assert_eq!(
            store.get(KEY_OPENAI).unwrap(),
            Some("openai-std".to_string())
        );

        std::env::set_var("DEEPGRAM_API_KEY", "dg-std");
        assert_eq!(
            store.get(KEY_DEEPGRAM).unwrap(),
            Some("dg-std".to_string())
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn env_fallback_delegates_set_and_delete_to_inner() {
        let store = EnvFallbackSecretStore::new(MemorySecretStore::new());
        store.set(KEY_LLM, "secret-llm").unwrap();
        assert_eq!(store.inner().get(KEY_LLM).unwrap(), Some("secret-llm".to_string()));
        store.delete(KEY_LLM).unwrap();
        assert_eq!(store.inner().get(KEY_LLM).unwrap(), None);
    }

    #[test]
    fn memory_secret_store_supports_concurrent_access() {
        use std::sync::Arc;
        let store = Arc::new(MemorySecretStore::new());
        let mut handles = Vec::new();
        for i in 0..4 {
            let s = Arc::clone(&store);
            handles.push(std::thread::spawn(move || {
                let k = format!("k_{i}");
                s.set(&k, "val").unwrap();
                assert_eq!(s.get(&k).unwrap(), Some("val".to_string()));
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
    }
}

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use flowkey_core::config::AppConfig;
use flowkey_core::secrets::{SecretError, SecretStore};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

pub struct DpapiSecretStore {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, String>>,
}

impl DpapiSecretStore {
    pub fn default_path() -> PathBuf {
        AppConfig::default_config_dir().join("secrets.json")
    }

    pub fn open_default() -> Result<Self, SecretError> {
        Self::new(Self::default_path())
    }

    pub fn new(path: PathBuf) -> Result<Self, SecretError> {
        let entries = if path.exists() {
            let raw = fs::read_to_string(&path)
                .map_err(|e| SecretError::Io(format!("read secrets file: {e}")))?;
            if raw.trim().is_empty() {
                BTreeMap::new()
            } else {
                serde_json::from_str::<BTreeMap<String, String>>(&raw)
                    .map_err(|e| SecretError::Serialization(format!("parse secrets file: {e}")))?
            }
        } else {
            BTreeMap::new()
        };

        Ok(Self {
            path,
            entries: Mutex::new(entries),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn save_locked(&self, map: &BTreeMap<String, String>) -> Result<(), SecretError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| SecretError::Io(format!("create secrets dir: {e}")))?;
        }
        let json = serde_json::to_string_pretty(map)
            .map_err(|e| SecretError::Serialization(format!("serialize secrets: {e}")))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json.as_bytes())
            .map_err(|e| SecretError::Io(format!("write temp secrets: {e}")))?;
        fs::rename(&tmp, &self.path)
            .map_err(|e| SecretError::Io(format!("rename secrets file: {e}")))?;
        Ok(())
    }
}

fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, SecretError> {
    let mut in_bytes = plaintext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: in_bytes.len() as u32,
        pbData: in_bytes.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| SecretError::Platform(format!("CryptProtectData failed: {e}")))?;

        let protected = if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
        };
        if !out_blob.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        Ok(protected)
    }
}

fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, SecretError> {
    let mut in_bytes = ciphertext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: in_bytes.len() as u32,
        pbData: in_bytes.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| SecretError::Platform(format!("CryptUnprotectData failed: {e}")))?;

        let plain = if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
        };
        if !out_blob.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        Ok(plain)
    }
}

impl SecretStore for DpapiSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        let guard = self
            .entries
            .lock()
            .map_err(|_| SecretError::Platform("secrets mutex poisoned".to_string()))?;
        let Some(hex_blob) = guard.get(key) else {
            return Ok(None);
        };
        let encrypted = hex::decode(hex_blob)
            .map_err(|e| SecretError::Serialization(format!("invalid hex in secrets store: {e}")))?;
        let plain = dpapi_unprotect(&encrypted)?;
        let value = String::from_utf8(plain)
            .map_err(|e| SecretError::Serialization(format!("invalid UTF-8 in secret: {e}")))?;
        Ok(Some(value))
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        let protected = dpapi_protect(value.as_bytes())?;
        let encoded = hex::encode(protected);
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| SecretError::Platform("secrets mutex poisoned".to_string()))?;
        guard.insert(key.to_string(), encoded);
        self.save_locked(&guard)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| SecretError::Platform("secrets mutex poisoned".to_string()))?;
        if guard.remove(key).is_some() {
            self.save_locked(&guard)?;
        }
        Ok(())
    }
}

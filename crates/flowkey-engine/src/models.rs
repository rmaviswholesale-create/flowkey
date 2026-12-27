use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::EngineError;

/// Metadata for a curated whisper.cpp GGML model tuned for low-RAM / N5030 hardware.
#[derive(Debug, Clone)]
pub struct ModelEntry {
    pub filename: &'static str,
    pub display_name: &'static str,
    pub url: &'static str,
    pub approx_mb: u32,
    pub ram_mb_label: &'static str,
    pub n5030_speed_label: &'static str,
    pub recommended: bool,
}

/// Curated N5030-friendly GGML Q5_1 model catalog.
pub const N5030_MODELS: &[ModelEntry] = &[
    ModelEntry {
        filename: "ggml-tiny.en-q5_1.bin",
        display_name: "Tiny English (Q5_1)",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en-q5_1.bin",
        approx_mb: 32,
        ram_mb_label: "~100–150 MB",
        n5030_speed_label: "Fastest (~1–2 s)",
        recommended: false,
    },
    ModelEntry {
        filename: "ggml-base.en-q5_1.bin",
        display_name: "Base English (Q5_1)",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en-q5_1.bin",
        approx_mb: 60,
        ram_mb_label: "~160–240 MB",
        n5030_speed_label: "Fast (~2–4 s)",
        recommended: true,
    },
    ModelEntry {
        filename: "ggml-small.en-q5_1.bin",
        display_name: "Small English (Q5_1)",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en-q5_1.bin",
        approx_mb: 190,
        ram_mb_label: "~380–520 MB",
        n5030_speed_label: "Slower (~6–12 s)",
        recommended: false,
    },
    ModelEntry {
        filename: "ggml-base-q5_1.bin",
        display_name: "Base Multilingual (Q5_1)",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q5_1.bin",
        approx_mb: 60,
        ram_mb_label: "~160–240 MB",
        n5030_speed_label: "Fast (~2–4 s)",
        recommended: false,
    },
];

/// Lists installed `.bin` model files inside `models_dir`, sorted deterministically by filename.
///
/// Ignores incomplete `.part` files and returns an empty list if `models_dir` does not exist.
pub fn list_installed_models(models_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(models_dir) else {
        return Vec::new();
    };

    let mut models: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
        })
        .collect();

    models.sort();
    models
}

/// Downloads a model entry into `models_dir` by streaming into a `.part` temporary file,
/// computing its SHA-256 digest during streaming, and atomically renaming to the final path.
pub fn download_model(
    entry: &ModelEntry,
    models_dir: &Path,
    mut progress_cb: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, EngineError> {
    fs::create_dir_all(models_dir)?;

    let final_path = models_dir.join(entry.filename);
    let part_path = models_dir.join(format!("{}.part", entry.filename));

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(120))
        .build();

    let response = match agent.get(entry.url).call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            return Err(EngineError::Http(format!(
                "model download HTTP {code}: {body}"
            )));
        }
        Err(ureq::Error::Transport(t)) => {
            return Err(EngineError::Http(format!(
                "model download transport error: {t}"
            )));
        }
    };

    let total_bytes = response
        .header("Content-Length")
        .and_then(|val| val.trim().parse::<u64>().ok());

    let mut reader = response.into_reader();
    let mut part_file = File::create(&part_path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;

    let stream_result: Result<(), EngineError> = (|| {
        loop {
            let read_len = reader.read(&mut buffer)?;
            if read_len == 0 {
                break;
            }
            part_file.write_all(&buffer[..read_len])?;
            hasher.update(&buffer[..read_len]);
            downloaded += read_len as u64;
            progress_cb(downloaded, total_bytes);
        }
        part_file.flush()?;
        part_file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = stream_result {
        drop(part_file);
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    drop(part_file);
    let digest_hex = hex::encode(hasher.finalize());
    tracing::info!(
        model = entry.filename,
        bytes = downloaded,
        sha256 = %digest_hex,
        "downloaded whisper model"
    );

    fs::rename(&part_path, &final_path)?;
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    fn temp_test_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flowkey-models-test-{}-{}-{suffix}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn catalog_contains_expected_recommended_base_model() {
        assert_eq!(N5030_MODELS.len(), 4);
        let recommended: Vec<&ModelEntry> =
            N5030_MODELS.iter().filter(|m| m.recommended).collect();
        assert_eq!(recommended.len(), 1);
        assert_eq!(recommended[0].filename, "ggml-base.en-q5_1.bin");
        assert!(recommended[0].url.starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/"));
    }

    #[test]
    fn list_installed_models_filters_and_sorts_bin_files() {
        let dir = temp_test_dir("list");
        fs::write(dir.join("ggml-small.en-q5_1.bin"), b"s").unwrap();
        fs::write(dir.join("ggml-base.en-q5_1.bin"), b"b").unwrap();
        fs::write(dir.join("ggml-tiny.en-q5_1.bin.part"), b"partial").unwrap();
        fs::write(dir.join("README.txt"), b"ignore").unwrap();

        let found = list_installed_models(&dir);
        let names: Vec<String> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec!["ggml-base.en-q5_1.bin", "ggml-small.en-q5_1.bin"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_model_streams_to_part_and_atomically_renames() {
        let payload = b"GGML-FAKE-MODEL-BYTES-0123456789";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(header.as_bytes()).unwrap();
            stream.write_all(payload).unwrap();
            stream.flush().unwrap();
        });

        let url: &'static str =
            Box::leak(format!("http://{addr}/ggml-tiny.en-q5_1.bin").into_boxed_str());
        let entry = ModelEntry {
            filename: "ggml-tiny.en-q5_1.bin",
            display_name: "Test Tiny",
            url,
            approx_mb: 1,
            ram_mb_label: "~1 MB",
            n5030_speed_label: "Fast",
            recommended: false,
        };

        let dir = temp_test_dir("download");
        let mut updates = Vec::new();
        let path = download_model(&entry, &dir, |done, total| {
            updates.push((done, total));
        })
        .expect("mock download should succeed");

        handle.join().unwrap();

        assert_eq!(path, dir.join("ggml-tiny.en-q5_1.bin"));
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(!dir.join("ggml-tiny.en-q5_1.bin.part").exists());
        assert!(!updates.is_empty());
        assert_eq!(updates.last().unwrap(), &(payload.len() as u64, Some(payload.len() as u64)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_model_returns_http_error_and_leaves_no_partial_file_on_404() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf);
            let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found";
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let url: &'static str =
            Box::leak(format!("http://{addr}/missing.bin").into_boxed_str());
        let entry = ModelEntry {
            filename: "missing.bin",
            display_name: "Missing",
            url,
            approx_mb: 1,
            ram_mb_label: "~1 MB",
            n5030_speed_label: "Fast",
            recommended: false,
        };

        let dir = temp_test_dir("download-404");
        let err = download_model(&entry, &dir, |_, _| {}).unwrap_err();
        handle.join().unwrap();

        assert!(matches!(err, EngineError::Http(_)));
        assert!(!dir.join("missing.bin").exists());
        assert!(!dir.join("missing.bin.part").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}

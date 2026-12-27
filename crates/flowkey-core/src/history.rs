use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tracing::warn;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: u64,
    pub timestamp_unix_ms: u64,
    pub text: String,
    pub route_label: String,
    pub app_name: String,
    pub duration_ms: u64,
    pub latency_ms: u64,
    pub word_count: usize,
}

#[derive(Debug)]
pub struct HistoryStore {
    path: PathBuf,
    max_entries: usize,
    entries: Vec<HistoryEntry>,
    next_id: u64,
}

impl HistoryStore {
    pub fn open(path: impl Into<PathBuf>, max_entries: usize) -> Self {
        let path = path.into();
        let mut entries = Vec::new();
        let mut max_id = 0u64;

        if let Ok(raw) = std::fs::read_to_string(&path) {
            for (idx, line) in raw.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<HistoryEntry>(trimmed) {
                    Ok(entry) => {
                        max_id = max_id.max(entry.id);
                        entries.push(entry);
                    }
                    Err(err) => {
                        warn!("skipping malformed history line {}: {}", idx + 1, err);
                    }
                }
            }
        }

        if entries.len() > max_entries {
            let excess = entries.len() - max_entries;
            entries.drain(..excess);
        }

        Self {
            path,
            max_entries,
            entries,
            next_id: max_id + 1,
        }
    }

    pub fn append(&mut self, mut entry: HistoryEntry) -> io::Result<HistoryEntry> {
        if entry.id == 0 {
            entry.id = self.next_id;
            self.next_id += 1;
        } else {
            self.next_id = self.next_id.max(entry.id + 1);
        }

        if entry.word_count == 0 {
            entry.word_count = entry.text.split_whitespace().count();
        }

        if self.max_entries == 0 {
            self.entries.clear();
            self.persist_atomic()?;
            return Ok(entry);
        }

        self.entries.push(entry.clone());
        if self.entries.len() > self.max_entries {
            let excess = self.entries.len() - self.max_entries;
            self.entries.drain(..excess);
        }

        self.persist_atomic()?;
        Ok(entry)
    }

    pub fn recent(&self, limit: usize) -> Vec<HistoryEntry> {
        self.entries.iter().rev().take(limit).cloned().collect()
    }

    pub fn search(&self, query: &str) -> Vec<HistoryEntry> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.recent(self.entries.len());
        }
        self.entries
            .iter()
            .rev()
            .filter(|e| {
                e.text.to_ascii_lowercase().contains(&q)
                    || e.app_name.to_ascii_lowercase().contains(&q)
                    || e.route_label.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    pub fn delete(&mut self, id: u64) -> io::Result<bool> {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            self.entries.remove(pos);
            self.persist_atomic()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.entries.clear();
        self.persist_atomic()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn persist_atomic(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let mut buf = String::new();
        for entry in &self.entries {
            let line = serde_json::to_string(entry)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            buf.push_str(&line);
            buf.push('\n');
        }

        let mut tmp_os = self.path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);

        std::fs::write(&tmp_path, buf)?;
        std::fs::rename(&tmp_path, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(text: &str, app: &str) -> HistoryEntry {
        HistoryEntry {
            id: 0,
            timestamp_unix_ms: 1_700_000_000_000,
            text: text.to_string(),
            route_label: "Local".to_string(),
            app_name: app.to_string(),
            duration_ms: 1200,
            latency_ms: 350,
            word_count: 0,
        }
    }

    #[test]
    fn history_append_recent_search_delete_prune_and_reopen() {
        let dir = std::env::temp_dir().join(format!("flowkey_hist_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");

        let mut store = HistoryStore::open(&path, 3);
        assert!(store.is_empty());

        let e1 = store.append(sample_entry("hello world", "notepad.exe")).unwrap();
        let _e2 = store.append(sample_entry("cargo test please", "wt.exe")).unwrap();
        let _e3 = store.append(sample_entry("send email to alice", "outlook.exe")).unwrap();
        let e4 = store.append(sample_entry("rust clippy clean", "Code.exe")).unwrap();

        assert_eq!(e1.id, 1);
        assert_eq!(e1.word_count, 2);
        assert_eq!(e4.id, 4);

        // Pruned to max_entries = 3, oldest (e1) dropped.
        assert_eq!(store.len(), 3);
        let recent = store.recent(10);
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].id, 4);
        assert_eq!(recent[1].id, 3);
        assert_eq!(recent[2].id, 2);

        // Search
        let found = store.search("CLIPPY");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, 4);

        let by_app = store.search("outlook");
        assert_eq!(by_app.len(), 1);
        assert_eq!(by_app[0].id, 3);

        // Delete
        assert!(store.delete(3).unwrap());
        assert!(!store.delete(999).unwrap());
        assert_eq!(store.len(), 2);

        // Reopen preserves monotonic IDs and remaining entries
        let mut reopened = HistoryStore::open(&path, 3);
        assert_eq!(reopened.len(), 2);
        let e5 = reopened.append(sample_entry("fifth", "Code.exe")).unwrap();
        assert_eq!(e5.id, 5);

        reopened.clear().unwrap();
        assert!(reopened.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_ignores_corrupt_jsonl_lines() {
        let dir = std::env::temp_dir().join(format!("flowkey_hist_corrupt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.jsonl");

        let valid = serde_json::to_string(&HistoryEntry {
            id: 10,
            timestamp_unix_ms: 100,
            text: "valid line".to_string(),
            route_label: "Local".to_string(),
            app_name: "notepad.exe".to_string(),
            duration_ms: 500,
            latency_ms: 100,
            word_count: 2,
        })
        .unwrap();
        std::fs::write(&path, format!("{valid}\n{{not json}}\n\n")).unwrap();

        let mut store = HistoryStore::open(&path, 10);
        assert_eq!(store.len(), 1);
        let next = store.append(sample_entry("another", "notepad.exe")).unwrap();
        assert_eq!(next.id, 11);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_max_entries_zero_keeps_empty() {
        let dir = std::env::temp_dir().join(format!("flowkey_hist_zero_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");

        let mut store = HistoryStore::open(&path, 0);
        let appended = store.append(sample_entry("ignored", "notepad.exe")).unwrap();
        assert_eq!(appended.id, 1);
        assert!(store.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_preserves_explicit_id_and_word_count() {
        let dir = std::env::temp_dir().join(format!("flowkey_hist_explicit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");

        let mut store = HistoryStore::open(&path, 10);
        let entry = HistoryEntry {
            id: 42,
            timestamp_unix_ms: 100,
            text: "one two".to_string(),
            route_label: "Cloud (Groq)".to_string(),
            app_name: "Slack.exe".to_string(),
            duration_ms: 500,
            latency_ms: 120,
            word_count: 99,
        };
        let saved = store.append(entry).unwrap();
        assert_eq!(saved.id, 42);
        assert_eq!(saved.word_count, 99);

        let next = store.append(sample_entry("next", "Slack.exe")).unwrap();
        assert_eq!(next.id, 43);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_empty_search_returns_all_recent_newest_first() {
        let dir = std::env::temp_dir().join(format!("flowkey_hist_search_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");

        let mut store = HistoryStore::open(&path, 10);
        store.append(sample_entry("first", "a.exe")).unwrap();
        store.append(sample_entry("second", "b.exe")).unwrap();

        let all = store.search("   ");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].text, "second");
        assert_eq!(all[1].text, "first");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

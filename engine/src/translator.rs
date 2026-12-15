//! Unified cross-platform translation LRU cache, deduplicating batch planner, and
//! `clients5.google.com/translate_a/t` response parser (shared by Desktop `vault-server`
//! and Android `android-core` JNI).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

pub const DEFAULT_TRANSLATE_CACHE_MAX: usize = 6000;
pub const DEFAULT_BATCH_MAX_ITEMS: usize = 25;
pub const DEFAULT_BATCH_MAX_CHARS: usize = 2400;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslateCacheStats {
    pub entries: usize,
    pub max_entries: usize,
    pub hits: u64,
    pub misses: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchMissItem {
    pub indices: Vec<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchPlan {
    pub resolved: Vec<Option<String>>,
    pub chunks: Vec<Vec<BatchMissItem>>,
}

struct LruNode {
    lang: String,
    text: String,
    translated: String,
    prev: Option<usize>,
    next: Option<usize>,
    alive: bool,
}

/// O(1) bounded LRU cache keyed by `(target_lang, source_text)`.
///
/// Uses a slab-backed doubly-linked list + per-language hash map so lookups (`get`) perform
/// zero heap allocations for the key and eviction is strictly O(1) without `unsafe`.
pub struct TranslateCache {
    max_entries: usize,
    by_lang: HashMap<String, HashMap<String, usize>>,
    nodes: Vec<LruNode>,
    free: Vec<usize>,
    head: Option<usize>, // Most recently used
    tail: Option<usize>, // Least recently used
    len: usize,
    hits: u64,
    misses: u64,
}

impl Default for TranslateCache {
    fn default() -> Self {
        Self::new(DEFAULT_TRANSLATE_CACHE_MAX)
    }
}

impl TranslateCache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries,
            by_lang: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            len: 0,
            hits: 0,
            misses: 0,
        }
    }

    pub fn get(&mut self, target_lang: &str, text: &str) -> Option<String> {
        let idx = self
            .by_lang
            .get(target_lang)
            .and_then(|m| m.get(text))
            .copied();

        if let Some(node_idx) = idx {
            self.hits += 1;
            self.move_to_front(node_idx);
            Some(self.nodes[node_idx].translated.clone())
        } else {
            self.misses += 1;
            None
        }
    }

    pub fn put(&mut self, target_lang: &str, text: &str, translated: String) {
        if self.max_entries == 0 {
            return;
        }

        if let Some(node_idx) = self
            .by_lang
            .get(target_lang)
            .and_then(|m| m.get(text))
            .copied()
        {
            self.nodes[node_idx].translated = translated;
            self.move_to_front(node_idx);
            return;
        }

        if self.len >= self.max_entries {
            self.evict_lru();
        }

        let node = LruNode {
            lang: target_lang.to_string(),
            text: text.to_string(),
            translated,
            prev: None,
            next: None,
            alive: true,
        };

        let node_idx = if let Some(slot) = self.free.pop() {
            self.nodes[slot] = node;
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(node);
            slot
        };

        self.attach_front(node_idx);
        self.len += 1;

        self.by_lang
            .entry(target_lang.to_string())
            .or_default()
            .insert(text.to_string(), node_idx);
    }

    pub fn clear(&mut self) {
        self.by_lang.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
        self.len = 0;
        self.hits = 0;
        self.misses = 0;
    }

    pub fn stats(&self) -> TranslateCacheStats {
        TranslateCacheStats {
            entries: self.len,
            max_entries: self.max_entries,
            hits: self.hits,
            misses: self.misses,
        }
    }

    fn detach(&mut self, idx: usize) {
        let prev = self.nodes[idx].prev;
        let next = self.nodes[idx].next;

        match prev {
            Some(p) => self.nodes[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].prev = prev,
            None => self.tail = prev,
        }

        self.nodes[idx].prev = None;
        self.nodes[idx].next = None;
    }

    fn attach_front(&mut self, idx: usize) {
        self.nodes[idx].prev = None;
        self.nodes[idx].next = self.head;

        if let Some(old_head) = self.head {
            self.nodes[old_head].prev = Some(idx);
        } else {
            self.tail = Some(idx);
        }
        self.head = Some(idx);
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.detach(idx);
        self.attach_front(idx);
    }

    fn evict_lru(&mut self) {
        let Some(old_tail) = self.tail else {
            return;
        };
        self.detach(old_tail);
        self.nodes[old_tail].alive = false;
        let lang = std::mem::take(&mut self.nodes[old_tail].lang);
        let text = std::mem::take(&mut self.nodes[old_tail].text);
        self.nodes[old_tail].translated.clear();

        if let Some(lang_map) = self.by_lang.get_mut(&lang) {
            lang_map.remove(&text);
            if lang_map.is_empty() {
                self.by_lang.remove(&lang);
            }
        }
        self.free.push(old_tail);
        self.len = self.len.saturating_sub(1);
    }
}

/// Thread-safe translation engine wrapper around `TranslateCache` for shared use across
/// Tokio HTTP handlers (`vault-server`) and Android JNI threads (`android-core`).
pub struct TranslateEngine {
    cache: Mutex<TranslateCache>,
}

impl Default for TranslateEngine {
    fn default() -> Self {
        Self::new(DEFAULT_TRANSLATE_CACHE_MAX)
    }
}

impl TranslateEngine {
    pub fn new(max_entries: usize) -> Self {
        Self {
            cache: Mutex::new(TranslateCache::new(max_entries)),
        }
    }

    pub fn get(&self, target_lang: &str, text: &str) -> Option<String> {
        self.cache.lock().ok()?.get(target_lang, text)
    }

    pub fn put(&self, target_lang: &str, text: &str, translated: String) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.put(target_lang, text, translated);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.clear();
        }
    }

    pub fn stats(&self) -> TranslateCacheStats {
        self.cache
            .lock()
            .map(|g| g.stats())
            .unwrap_or(TranslateCacheStats {
                entries: 0,
                max_entries: 0,
                hits: 0,
                misses: 0,
            })
    }

    pub fn plan_batch(
        &self,
        texts: &[String],
        target_lang: &str,
        max_items: usize,
        max_chars: usize,
    ) -> BatchPlan {
        if let Ok(mut guard) = self.cache.lock() {
            plan_translation_batch(&mut guard, texts, target_lang, max_items, max_chars)
        } else {
            BatchPlan {
                resolved: vec![None; texts.len()],
                chunks: Vec::new(),
            }
        }
    }

    pub fn commit_results(&self, target_lang: &str, pairs: &[(String, String)]) -> usize {
        self.cache
            .lock()
            .map(|mut g| commit_translation_results(&mut g, target_lang, pairs))
            .unwrap_or(0)
    }
}

/// Resolves cached entries, deduplicates identical cache misses across `texts`,
/// and packs misses into POST-friendly chunks respecting `max_items` and `max_chars`.
pub fn plan_translation_batch(
    cache: &mut TranslateCache,
    texts: &[String],
    target_lang: &str,
    max_items: usize,
    max_chars: usize,
) -> BatchPlan {
    let mut resolved: Vec<Option<String>> = vec![None; texts.len()];
    let mut unique_misses: Vec<BatchMissItem> = Vec::new();
    let mut miss_index_by_text: HashMap<&str, usize> = HashMap::new();

    for (idx, text) in texts.iter().enumerate() {
        if let Some(hit) = cache.get(target_lang, text) {
            resolved[idx] = Some(hit);
        } else if let Some(&miss_pos) = miss_index_by_text.get(text.as_str()) {
            unique_misses[miss_pos].indices.push(idx);
        } else {
            let miss_pos = unique_misses.len();
            miss_index_by_text.insert(text.as_str(), miss_pos);
            unique_misses.push(BatchMissItem {
                indices: vec![idx],
                text: text.clone(),
            });
        }
    }

    if unique_misses.is_empty() {
        return BatchPlan {
            resolved,
            chunks: Vec::new(),
        };
    }

    let item_limit = max_items.max(1);
    let char_limit = max_chars.max(1);
    let mut chunks: Vec<Vec<BatchMissItem>> = Vec::new();
    let mut cur: Vec<BatchMissItem> = Vec::new();
    let mut cur_chars: usize = 0;

    for item in unique_misses {
        let item_chars = item.text.chars().count();
        if cur.len() >= item_limit || (!cur.is_empty() && cur_chars + item_chars > char_limit) {
            chunks.push(cur);
            cur = Vec::new();
            cur_chars = 0;
        }
        cur_chars += item_chars;
        cur.push(item);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }

    BatchPlan { resolved, chunks }
}

/// Parses a `clients5.google.com/translate_a/t` JSON response with exact parity to
/// Desktop & Android `parseClients5Response`:
/// - `expected_len == 1`: accepts `["Перевод", "en"]` or `[["Перевод", "en"]]`
/// - `expected_len > 1`: accepts `[["Перевод", "en"], ...]` or `["Перевод", ...]`
pub fn parse_clients5_response(raw_json: &str, expected_len: usize) -> Option<Vec<Option<String>>> {
    let val: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    let arr = val.as_array()?;

    if expected_len == 0 {
        return Some(Vec::new());
    }

    if expected_len == 1 {
        return match arr.first() {
            Some(serde_json::Value::String(s)) => Some(vec![Some(s.clone())]),
            Some(serde_json::Value::Array(inner)) => match inner.first() {
                Some(serde_json::Value::String(s)) => Some(vec![Some(s.clone())]),
                _ => None,
            },
            _ => None,
        };
    }

    let mut out: Vec<Option<String>> = vec![None; expected_len];
    for (j, slot) in out.iter_mut().enumerate() {
        if let Some(entry) = arr.get(j) {
            match entry {
                serde_json::Value::Array(inner) => {
                    if let Some(serde_json::Value::String(s)) = inner.first() {
                        *slot = Some(s.clone());
                    }
                }
                serde_json::Value::String(s) => {
                    *slot = Some(s.clone());
                }
                _ => {}
            }
        }
    }
    Some(out)
}

/// Commits non-empty `(source, translated)` pairs into `cache` and returns the number inserted/updated.
pub fn commit_translation_results(
    cache: &mut TranslateCache,
    target_lang: &str,
    pairs: &[(String, String)],
) -> usize {
    let mut committed = 0usize;
    for (src, translated) in pairs {
        if !translated.is_empty() {
            cache.put(target_lang, src, translated.clone());
            committed += 1;
        }
    }
    committed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_cache_eviction_order_and_recency_refresh() {
        let mut cache = TranslateCache::new(2);
        cache.put("ru", "one", "один".to_string());
        cache.put("ru", "two", "два".to_string());

        // Access "one" so "two" becomes the LRU entry
        assert_eq!(cache.get("ru", "one").as_deref(), Some("один"));

        // Inserting "three" must evict "two", keeping "one"
        cache.put("ru", "three", "три".to_string());
        assert_eq!(cache.get("ru", "two"), None);
        assert_eq!(cache.get("ru", "one").as_deref(), Some("один"));
        assert_eq!(cache.get("ru", "three").as_deref(), Some("три"));

        let stats = cache.stats();
        assert_eq!(stats.entries, 2);
        assert_eq!(stats.max_entries, 2);
        assert_eq!(stats.hits, 3);
        assert_eq!(stats.misses, 1);

        cache.clear();
        assert_eq!(cache.stats().entries, 0);
        assert_eq!(cache.get("ru", "one"), None);
    }

    #[test]
    fn batch_planner_deduplicates_misses_and_splits_by_count_and_chars() {
        let mut cache = TranslateCache::new(100);
        cache.put("ru", "Hello", "Привет".to_string());

        let texts = vec![
            "Hello".to_string(),
            "World".to_string(),
            "World".to_string(),
            "Rust".to_string(),
            "Engine".to_string(),
        ];

        // Deduplicates "World" (indices [1, 2]) and splits by max_items = 2
        let plan = plan_translation_batch(&mut cache, &texts, "ru", 2, 2400);
        assert_eq!(plan.resolved[0].as_deref(), Some("Привет"));
        assert!(plan.resolved[1].is_none());
        assert!(plan.resolved[2].is_none());
        assert_eq!(plan.chunks.len(), 2);
        assert_eq!(plan.chunks[0].len(), 2);
        assert_eq!(plan.chunks[0][0].text, "World");
        assert_eq!(plan.chunks[0][0].indices, vec![1, 2]);
        assert_eq!(plan.chunks[0][1].text, "Rust");
        assert_eq!(plan.chunks[1].len(), 1);
        assert_eq!(plan.chunks[1][0].text, "Engine");

        // Split by max_chars = 10
        let plan_chars = plan_translation_batch(
            &mut cache,
            &[
                "123456".to_string(),
                "abcdef".to_string(),
                "xyz".to_string(),
            ],
            "ru",
            25,
            10,
        );
        assert_eq!(plan_chars.chunks.len(), 2);
        assert_eq!(plan_chars.chunks[0].len(), 1);
        assert_eq!(plan_chars.chunks[1].len(), 2);
    }

    #[test]
    fn parse_clients5_response_handles_single_multi_and_malformed() {
        // expected_len == 1, flat format ["Перевод", "en"]
        assert_eq!(
            parse_clients5_response(r#"["Привет","en"]"#, 1),
            Some(vec![Some("Привет".to_string())])
        );
        // expected_len == 1, nested format [["Перевод", "en"]]
        assert_eq!(
            parse_clients5_response(r#"[["Привет","en"]]"#, 1),
            Some(vec![Some("Привет".to_string())])
        );
        // expected_len == 1, non-string entry -> None
        assert_eq!(parse_clients5_response(r#"[123]"#, 1), None);

        // expected_len > 1, mixed nested + flat + missing tail
        assert_eq!(
            parse_clients5_response(r#"[["Один","en"],"Два",null]"#, 4),
            Some(vec![
                Some("Один".to_string()),
                Some("Два".to_string()),
                None,
                None,
            ])
        );

        // Non-array or invalid JSON -> None
        assert_eq!(parse_clients5_response(r#"{"error":true}"#, 2), None);
        assert_eq!(parse_clients5_response("not json", 1), None);
    }

    #[test]
    fn commit_results_and_thread_safe_engine() {
        let engine = TranslateEngine::new(10);
        let committed = engine.commit_results(
            "ru",
            &[
                ("Cat".to_string(), "Кот".to_string()),
                ("Empty".to_string(), String::new()),
            ],
        );
        assert_eq!(committed, 1);
        assert_eq!(engine.get("ru", "Cat").as_deref(), Some("Кот"));
        assert_eq!(engine.get("ru", "Empty"), None);
    }
}

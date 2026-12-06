//! Token totals of a conversation, summed from the `usage` of the assistant records of its
//! transcript (read-only), and an estimate of what they cost with a price table the user edits
//! (`prices.json` in Odesk's folder). Claude Code writes a message once per content block, all with
//! the same `message.id` and usage: each id counts once. Like the search index, a file is read
//! once and only the lines appended since are read when it grows.

use crate::config::desk_dir;
use crate::sessions::session_path;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Serialize, Clone, Copy, Default, Debug, PartialEq)]
pub struct Tokens {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

/// Price of one million tokens of the models whose name contains `matches`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Price {
    matches: String,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Prices {
    currency: String,
    models: Vec<Price>,
}

impl Default for Prices {
    fn default() -> Self {
        let price = |matches: &str, input: f64, output: f64| Price {
            matches: matches.into(),
            input,
            output,
            cache_read: input / 10.0,
            cache_write: input * 1.25,
        };
        Prices {
            currency: "$".into(),
            models: vec![
                price("opus", 15.0, 75.0),
                price("sonnet", 3.0, 15.0),
                price("haiku", 1.0, 5.0),
            ],
        }
    }
}

fn prices_file() -> PathBuf {
    desk_dir().join("prices.json")
}

fn load_prices() -> Prices {
    fs::read_to_string(prices_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn get_prices() -> Prices {
    load_prices()
}

#[tauri::command]
pub fn set_prices(prices: Prices) -> Result<(), String> {
    let finite = |p: &Price| {
        [p.input, p.output, p.cache_read, p.cache_write]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.0)
    };
    if !prices.models.iter().all(finite) {
        return Err("a price must be a positive number".into());
    }
    fs::create_dir_all(desk_dir()).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(&prices).map_err(|e| e.to_string())?;
    fs::write(prices_file(), text).map_err(|e| e.to_string())
}

/// Tokens of each message, by message id, and the model that wrote it.
#[derive(Clone, Default)]
struct Totals {
    size: u64,
    offset: u64,
    messages: HashMap<String, (String, Tokens)>,
}

/// Transcripts read lately, with when each was last asked for: a long-running app opens many
/// conversations, so the least recently asked ones are let go of past `CACHE_MAX`.
type Cache = HashMap<PathBuf, (Instant, Totals)>;
const CACHE_MAX: usize = 64;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn evict(cache: &mut Cache, max: usize) {
    while cache.len() > max {
        let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(p, _)| p.clone())
        else {
            break;
        };
        cache.remove(&oldest);
    }
}

fn count(usage: &Value, key: &str) -> u64 {
    usage.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// Model and tokens of an assistant record, with the id of its message.
fn parse_usage(line: &str) -> Option<(String, String, Tokens)> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "assistant" {
        return None;
    }
    let message = v.get("message")?;
    let usage = message.get("usage")?;
    let id = message
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| v.get("uuid").and_then(Value::as_str))?;
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tokens = Tokens {
        input: count(usage, "input_tokens"),
        output: count(usage, "output_tokens"),
        cache_read: count(usage, "cache_read_input_tokens"),
        cache_write: count(usage, "cache_creation_input_tokens"),
    };
    Some((id.to_string(), model.to_string(), tokens))
}

fn read_from(path: &Path, totals: &mut Totals) {
    let Ok(mut f) = File::open(path) else { return };
    if f.seek(SeekFrom::Start(totals.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) if buf.last() != Some(&b'\n') => break,
            Ok(n) => totals.offset += n as u64,
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            continue;
        };
        if !line.contains("\"usage\"") {
            continue;
        }
        if let Some((id, model, tokens)) = parse_usage(line) {
            totals.messages.insert(id, (model, tokens));
        }
    }
}

fn totals_of(path: &Path) -> Totals {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    let mut totals = match cache.get_mut(path) {
        Some((at, t)) if t.size == size => {
            *at = Instant::now();
            return t.clone();
        }
        Some((_, t)) if t.size < size => t.clone(),
        _ => Totals::default(),
    };
    read_from(path, &mut totals);
    totals.size = size;
    cache.insert(path.to_path_buf(), (Instant::now(), totals.clone()));
    evict(cache, CACHE_MAX);
    totals
}

fn add(a: &mut Tokens, b: &Tokens) {
    a.input += b.input;
    a.output += b.output;
    a.cache_read += b.cache_read;
    a.cache_write += b.cache_write;
}

fn price_of<'a>(prices: &'a Prices, model: &str) -> Option<&'a Price> {
    let model = model.to_lowercase();
    prices
        .models
        .iter()
        .find(|p| !p.matches.is_empty() && model.contains(&p.matches.to_lowercase()))
}

fn cost(tokens: &Tokens, p: &Price) -> f64 {
    (tokens.input as f64 * p.input
        + tokens.output as f64 * p.output
        + tokens.cache_read as f64 * p.cache_read
        + tokens.cache_write as f64 * p.cache_write)
        / 1_000_000.0
}

#[derive(Serialize)]
pub struct Usage {
    tokens: Tokens,
    messages: usize,
    /// Estimated cost in `currency`, `None` when no model of the session has a price.
    cost: Option<f64>,
    currency: String,
    /// Models seen in the session that no price matches.
    unpriced: Vec<String>,
}

fn summarize(totals: &Totals, prices: &Prices) -> Usage {
    let mut sum = Tokens::default();
    let mut total = 0.0;
    let mut priced = false;
    let mut unpriced: Vec<String> = Vec::new();
    for (model, tokens) in totals.messages.values() {
        add(&mut sum, tokens);
        match price_of(prices, model) {
            Some(p) => {
                total += cost(tokens, p);
                priced = true;
            }
            None if !model.is_empty() && !unpriced.contains(model) => unpriced.push(model.clone()),
            None => {}
        }
    }
    unpriced.sort();
    Usage {
        tokens: sum,
        messages: totals.messages.len(),
        cost: priced.then_some(total),
        currency: prices.currency.clone(),
        unpriced,
    }
}

/// Token totals and estimated cost of the conversation `id`.
#[tauri::command]
pub async fn session_usage(id: String) -> Result<Usage, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<Usage, String> {
        let path = session_path(&id)?;
        Ok(summarize(&totals_of(&path), &load_prices()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_least_recently_asked_transcripts_go_first() {
        let now = Instant::now();
        let at = |s: u64| now + std::time::Duration::from_secs(s);
        let mut cache: Cache = [("a", 2), ("b", 1), ("c", 3)]
            .into_iter()
            .map(|(p, s)| (PathBuf::from(p), (at(s), Totals::default())))
            .collect();
        evict(&mut cache, 2);
        assert!(!cache.contains_key(Path::new("b")));
        assert_eq!(cache.len(), 2);
    }

    const LINE: &str = r#"{"type":"assistant","uuid":"u","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":2,"output_tokens":10,"cache_read_input_tokens":1000000,"cache_creation_input_tokens":4}}}"#;

    #[test]
    fn counts_a_repeated_message_once() {
        let mut totals = Totals::default();
        for _ in 0..2 {
            let (id, model, tokens) = parse_usage(LINE).unwrap();
            totals.messages.insert(id, (model, tokens));
        }
        let usage = summarize(&totals, &Prices::default());
        assert_eq!(usage.messages, 1);
        assert_eq!(usage.tokens.output, 10);
        // 1M cache-read tokens of an opus: 1.5, plus a few cents of the others.
        assert!((usage.cost.unwrap() - 1.5).abs() < 0.01);
    }

    #[test]
    fn ignores_user_records_and_unknown_models_have_no_cost() {
        assert!(parse_usage(r#"{"type":"user","message":{"usage":{}}}"#).is_none());
        let mut totals = Totals::default();
        totals
            .messages
            .insert("a".into(), ("gpt-x".into(), Tokens::default()));
        let usage = summarize(&totals, &Prices::default());
        assert_eq!(usage.cost, None);
        assert_eq!(usage.unpriced, ["gpt-x"]);
    }
}

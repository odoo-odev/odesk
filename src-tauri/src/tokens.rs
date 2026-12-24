//! Token totals of a conversation, summed from the `usage` of the assistant records of its
//! transcript (read-only), and an estimate of what they cost with a price table the user edits
//! (`prices.json` in Odesk's folder). Claude Code writes a message once per content block, all with
//! the same `message.id` and usage: each id counts once. The agents a conversation launched have
//! records of their own, added to it. Like the search index, a file is read once and only the lines
//! appended since are read when it grows.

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
    /// The part of `cache_write` kept for an hour rather than five minutes, which costs more.
    #[serde(skip)]
    cache_write_1h: u64,
}

impl Tokens {
    fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// Price of one million tokens of the models whose name contains `matches`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Price {
    matches: String,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Prices {
    currency: String,
    models: Vec<Price>,
}

/// A cache write kept for an hour costs 2x the input price, one kept five minutes 1.25x.
const HOUR_WRITE: f64 = 2.0 / 1.25;

fn price_table(rows: &[(&str, f64, f64, f64)]) -> Prices {
    let models = rows
        .iter()
        .map(|&(matches, input, output, cache_read)| Price {
            matches: matches.into(),
            input,
            output,
            cache_read,
            cache_write: input * 1.25,
        })
        .collect();
    Prices {
        currency: "$".into(),
        models,
    }
}

impl Default for Prices {
    /// Anthropic's list prices (platform.claude.com, pricing, December 2026). The first row a model
    /// matches is used: the precise names go before the general ones.
    fn default() -> Self {
        price_table(&[
            ("fable-5-2", 8.0, 40.0, 0.2),
            ("fable-5-1", 10.0, 50.0, 0.25),
            ("fable", 10.0, 50.0, 1.0),
            ("opus-5-6", 4.0, 20.0, 0.2),
            ("opus-5-5", 4.0, 20.0, 0.2),
            ("opus", 5.0, 25.0, 0.5),
            ("sonnet-5-6", 2.0, 10.0, 0.1),
            ("sonnet-5-5", 2.0, 10.0, 0.1),
            ("sonnet-5", 2.0, 10.0, 0.2),
            ("sonnet", 3.0, 15.0, 0.3),
            ("haiku-5-5", 0.1, 0.5, 0.01),
            ("haiku", 1.0, 5.0, 0.1),
        ])
    }
}

/// The prices Odesk came with until 0.60: saved unchanged, they were never the user's choice.
fn former_default() -> Prices {
    price_table(&[
        ("opus", 15.0, 75.0, 1.5),
        ("sonnet", 3.0, 15.0, 0.3),
        ("haiku", 1.0, 5.0, 0.1),
    ])
}

fn prices_file() -> PathBuf {
    desk_dir().join("prices.json")
}

fn load_prices() -> Prices {
    fs::read_to_string(prices_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(|saved| *saved != former_default())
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

/// What one message used, and the model that wrote it.
#[derive(Clone, Default)]
struct Spent {
    model: String,
    tokens: Tokens,
    /// What the list prices are multiplied by: fast mode, or a long prompt on Haiku 5.5.
    factor: f64,
}

/// What each message used, by message id.
#[derive(Clone, Default)]
struct Totals {
    size: u64,
    offset: u64,
    messages: HashMap<String, Spent>,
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

/// Fast mode doubles the prices, and Haiku 5.5 costs five times more past 100,000 tokens of prompt.
fn price_factor(model: &str, tokens: &Tokens, usage: &Value) -> f64 {
    let fast = usage.get("speed").and_then(Value::as_str) == Some("fast");
    let prompt = tokens.total() - tokens.output;
    let long = model.contains("haiku-5-5") && prompt > 100_000;
    (if fast { 2.0 } else { 1.0 }) * (if long { 5.0 } else { 1.0 })
}

/// What an assistant record used, with the id of its message.
fn parse_usage(line: &str) -> Option<(String, Spent)> {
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
    // Written by Claude Code itself (an error, an interruption): no AI was used.
    if model == "<synthetic>" {
        return None;
    }
    let tokens = Tokens {
        input: count(usage, "input_tokens"),
        output: count(usage, "output_tokens"),
        cache_read: count(usage, "cache_read_input_tokens"),
        cache_write: count(usage, "cache_creation_input_tokens"),
        cache_write_1h: usage
            .get("cache_creation")
            .map_or(0, |c| count(c, "ephemeral_1h_input_tokens")),
    };
    let spent = Spent {
        factor: price_factor(model, &tokens, usage),
        model: model.to_string(),
        tokens,
    };
    Some((id.to_string(), spent))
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
        if let Some((id, spent)) = parse_usage(line) {
            totals.messages.insert(id, spent);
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

/// Cost of each kind of tokens.
#[derive(Serialize, Clone, Copy, Default, Debug)]
pub struct Costs {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

impl Costs {
    fn of(spent: &Spent, p: &Price) -> Costs {
        let t = &spent.tokens;
        let price = |n: u64, per_million: f64| n as f64 * per_million * spent.factor / 1_000_000.0;
        let hour = t.cache_write_1h.min(t.cache_write);
        Costs {
            input: price(t.input, p.input),
            output: price(t.output, p.output),
            cache_read: price(t.cache_read, p.cache_read),
            cache_write: price(t.cache_write - hour, p.cache_write)
                + price(hour, p.cache_write * HOUR_WRITE),
        }
    }

    fn add(&mut self, b: &Costs) {
        self.input += b.input;
        self.output += b.output;
        self.cache_read += b.cache_read;
        self.cache_write += b.cache_write;
    }

    fn total(&self) -> f64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// A share of the conversation: one model, or the agents it launched.
#[derive(Serialize, Clone, Default, Debug)]
pub struct Share {
    name: String,
    tokens: u64,
    /// `None` when the model has no price.
    cost: Option<f64>,
}

impl Share {
    fn add(&mut self, tokens: &Tokens, costs: Option<&Costs>) {
        self.tokens += tokens.total();
        if let Some(c) = costs {
            self.cost = Some(self.cost.unwrap_or(0.0) + c.total());
        }
    }
}

#[derive(Serialize)]
pub struct Usage {
    tokens: Tokens,
    messages: usize,
    /// Estimated cost in `currency`, `None` when no model of the session has a price.
    cost: Option<f64>,
    costs: Costs,
    currency: String,
    /// Models seen in the session that no price matches.
    unpriced: Vec<String>,
    /// By model, the most used first.
    models: Vec<Share>,
    /// What the agents it launched used, counted in the totals; `None` without any.
    agents: Option<Share>,
}

/// `main` and the `agents` it launched. An agent that starts from a copy of the conversation has
/// the messages of the conversation in its record: they are not counted twice.
fn summarize(main: &Totals, agents: &[Totals], prices: &Prices) -> Usage {
    let mut launched: HashMap<&String, &Spent> = HashMap::new();
    for (id, spent) in agents.iter().flat_map(|a| &a.messages) {
        if !main.messages.contains_key(id) {
            launched.insert(id, spent);
        }
    }
    let mut tokens = Tokens::default();
    let mut costs = Costs::default();
    let mut models: HashMap<&str, Share> = HashMap::new();
    let mut by_agents = Share::default();
    let own = main.messages.values().map(|s| (s, false));
    for (spent, by_agent) in own.chain(launched.values().map(|s| (*s, true))) {
        let cost = price_of(prices, &spent.model).map(|p| Costs::of(spent, p));
        add(&mut tokens, &spent.tokens);
        if let Some(c) = &cost {
            costs.add(c);
        }
        let share = models.entry(&spent.model).or_default();
        share.add(&spent.tokens, cost.as_ref());
        if by_agent {
            by_agents.add(&spent.tokens, cost.as_ref());
        }
    }
    let mut models: Vec<Share> = models
        .into_iter()
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, share)| Share {
            name: name.into(),
            ..share
        })
        .collect();
    models.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
    let mut unpriced: Vec<String> = models
        .iter()
        .filter(|m| m.cost.is_none())
        .map(|m| m.name.clone())
        .collect();
    unpriced.sort();
    Usage {
        tokens,
        messages: main.messages.len() + launched.len(),
        cost: models
            .iter()
            .any(|m| m.cost.is_some())
            .then(|| costs.total()),
        costs,
        currency: prices.currency.clone(),
        unpriced,
        models,
        agents: (!launched.is_empty()).then_some(by_agents),
    }
}

/// Records of the agents launched by the conversation stored at `path`.
fn agent_records(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path.with_extension("").join("subagents"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect()
}

/// Token totals and estimated cost of the conversation `id`, its agents included.
#[tauri::command]
pub async fn session_usage(id: String) -> Result<Usage, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<Usage, String> {
        let path = session_path(&id)?;
        let agents: Vec<Totals> = agent_records(&path).iter().map(|p| totals_of(p)).collect();
        Ok(summarize(&totals_of(&path), &agents, &load_prices()))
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

    fn totals(lines: &[&str]) -> Totals {
        let mut totals = Totals::default();
        totals
            .messages
            .extend(lines.iter().filter_map(|l| parse_usage(l)));
        totals
    }

    fn cost_of(line: &str) -> f64 {
        summarize(&totals(&[line]), &[], &Prices::default())
            .cost
            .unwrap()
    }

    #[test]
    fn counts_a_repeated_message_once() {
        let usage = summarize(&totals(&[LINE, LINE]), &[], &Prices::default());
        assert_eq!(usage.messages, 1);
        assert_eq!(usage.tokens.output, 10);
        // 1M cache-read tokens of Opus 5.5: 0.20, plus a fraction of a cent of the others.
        assert!((usage.cost.unwrap() - 0.2).abs() < 0.001);
        assert!((usage.costs.cache_read - 0.2).abs() < 1e-9);
    }

    #[test]
    fn ignores_user_records_and_unknown_models_have_no_cost() {
        assert!(parse_usage(r#"{"type":"user","message":{"usage":{}}}"#).is_none());
        assert!(parse_usage(&LINE.replace("claude-opus-5-5", "<synthetic>")).is_none());
        let other = LINE.replace("claude-opus-5-5", "gpt-x");
        let usage = summarize(&totals(&[&other]), &[], &Prices::default());
        assert_eq!(usage.cost, None);
        assert_eq!(usage.unpriced, ["gpt-x"]);
    }

    #[test]
    fn a_precise_model_name_wins_over_a_general_one() {
        let prices = Prices::default();
        let input = |model: &str| price_of(&prices, model).unwrap().input;
        assert_eq!(input("claude-opus-5-6"), 4.0);
        assert_eq!(input("claude-opus-4-8"), 5.0);
        assert_eq!(input("claude-sonnet-4-6"), 3.0);
        assert_eq!(input("claude-haiku-4-5"), 1.0);
        assert_eq!(input("claude-fable-5-2"), 8.0);
    }

    #[test]
    fn an_hour_of_cache_fast_mode_and_long_haiku_prompts_cost_more() {
        let line = |model: &str, more: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"id":"m","model":"{model}","usage":{{"cache_creation_input_tokens":1000000{more}}}}}}}"#
            )
        };
        let hour = r#","cache_creation":{"ephemeral_1h_input_tokens":1000000}"#;
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
        near(cost_of(&line("claude-opus-5-6", "")), 5.0);
        near(cost_of(&line("claude-opus-5-6", hour)), 8.0);
        near(
            cost_of(&line("claude-opus-5-6", r#","speed":"fast""#)),
            10.0,
        );
        near(cost_of(&line("claude-haiku-5-5", "")), 0.625);
    }

    #[test]
    fn agents_are_added_without_the_messages_they_copied() {
        let agent = LINE.replace("m1", "m2").replace("opus-5-5", "haiku-4-5");
        let usage = summarize(
            &totals(&[LINE]),
            &[totals(&[LINE, &agent])],
            &Prices::default(),
        );
        assert_eq!(usage.messages, 2);
        assert_eq!(usage.tokens.output, 20);
        assert_eq!(usage.agents.unwrap().tokens, 1_000_016);
        assert_eq!(usage.models.len(), 2);
    }
}

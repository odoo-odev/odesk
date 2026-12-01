//! `git_info`: a brief git state of many paths at once, probed in parallel and cached.

use super::{brief, read_status, repo_root, GitBrief};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(15);
const WORKERS: usize = 8;

type Entry = (Instant, Option<GitBrief>);

static CACHE: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Default::default);

fn cache() -> std::sync::MutexGuard<'static, HashMap<String, Entry>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Forget the cached state of every path in `root`.
pub(super) fn invalidate(root: &str) {
    cache().retain(|_, (_, brief)| brief.as_ref().is_none_or(|b| b.root != root));
}

/// `f` over `items` on up to [`WORKERS`] threads, results in order.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    thread::scope(|s| {
        for _ in 0..WORKERS.min(items.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(f(item));
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every slot filled")
        })
        .collect()
}

fn root_of(path: &String) -> Option<String> {
    let dir = Path::new(path);
    dir.is_dir().then(|| repo_root(dir).ok()).flatten()
}

/// Probe `paths` (none cached): one `git status` per distinct repository root.
fn probe(paths: &[String]) -> HashMap<String, Option<GitBrief>> {
    let roots = par_map(paths, root_of);
    let distinct: Vec<String> = roots
        .iter()
        .flatten()
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let briefs = par_map(&distinct, |root| {
        read_status(Path::new(root)).ok().map(|p| brief(root, &p))
    });
    let by_root: HashMap<&String, Option<GitBrief>> = distinct.iter().zip(briefs).collect();
    paths
        .iter()
        .zip(roots)
        .map(|(path, root)| {
            let brief = root.and_then(|r| by_root.get(&r).cloned().flatten());
            (path.clone(), brief)
        })
        .collect()
}

pub(super) fn collect(paths: Vec<String>) -> HashMap<String, Option<GitBrief>> {
    let mut result = HashMap::new();
    let mut missing = Vec::new();
    {
        let cache = cache();
        for path in paths {
            match cache.get(&path) {
                Some((at, brief)) if at.elapsed() < TTL => {
                    result.insert(path, brief.clone());
                }
                _ if result.contains_key(&path) || missing.contains(&path) => {}
                _ => missing.push(path),
            }
        }
    }
    let probed = probe(&missing);
    let now = Instant::now();
    let mut cache = cache();
    for (path, brief) in probed {
        cache.insert(path.clone(), (now, brief.clone()));
        result.insert(path, brief);
    }
    cache.retain(|_, (at, _)| at.elapsed() < TTL);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_map_keeps_order() {
        let items: Vec<u32> = (0..50).collect();
        assert_eq!(
            par_map(&items, |n| n * 2),
            (0..50).map(|n| n * 2).collect::<Vec<_>>()
        );
        assert!(par_map(&Vec::<u32>::new(), |n| *n).is_empty());
    }

    #[test]
    fn non_directories_are_none() {
        let out = collect(vec!["/nonexistent/odev-desk".into(), "".into()]);
        assert_eq!(out.len(), 2);
        assert!(out.values().all(Option::is_none));
    }
}

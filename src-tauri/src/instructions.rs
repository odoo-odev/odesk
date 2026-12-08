//! The instructions a conversation's agent reads: the global `AGENTS.md`, the `AGENTS.md` of
//! its folders, and every `CLAUDE.md` Claude Code picks up on the way.
//!
//! Claude Code reads `CLAUDE.md` (and `.claude/CLAUDE.md`, `CLAUDE.local.md`) in the working
//! folder and in each folder above it, follows their `@path` imports, and reads those of
//! sub-folders only when it opens a file there. A file named by its `~/…` path is read only
//! when the instructions call for it. It does not read `AGENTS.md` by itself: a
//! folder's `AGENTS.md` reaches it through a `CLAUDE.md` importing it, which Odesk writes.
//!
//! On Linux the bwrap sandbox of odev ai mounts only the conversation's folders: a
//! `CLAUDE.md` in a folder above them is not there for the agent to read. On macOS seatbelt
//! hides nothing, so it is.

use crate::config::home;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 256 * 1024;
const MAX_IMPORT_DEPTH: usize = 5;
const NESTED_DEPTH: usize = 4;
const NESTED_MAX: usize = 40;
/// Folders looked into for sub-folder files: an Odoo checkout holds tens of thousands.
const NESTED_DIRS: usize = 3000;
const BRIDGE: &str = "@AGENTS.md";
const WHEN_NEEDED: &str = "when_needed";
/// What a named file must be to be listed: instructions, not any path a file happens to cite.
const TEXT_EXTENSIONS: &[&str] = &["md", "markdown", "txt"];
const ADD_DIR_FLAG: &str = "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD";
const PLUGIN_CLAUDE_HANDLER: &str = ".config/odev/plugins/odev_plugin_ai/common/handlers/claude.py";
const SKIPPED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "__pycache__",
    "venv",
    "dist",
    "build",
];

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct InstructionFile {
    path: String,
    /// `global`, `project`, `parent`, `local`, `added`, `nested`, `import` or `reference`.
    kind: String,
    /// Why Claude does not read it when the conversation starts: `outside_sandbox`,
    /// `add_dir_off`, `on_demand` or `when_needed`. `None` when it does.
    skipped: Option<String>,
    /// Import nesting: 0 for a file found by its place, 1 for one it imports, …
    depth: usize,
    content: String,
}

#[derive(Serialize, Debug)]
pub struct FolderInstructions {
    dir: String,
    added: bool,
    /// The file the folder's instructions are kept in, `None` while it has none.
    file: Option<String>,
    content: String,
    /// Whether Claude reads `file`: an `AGENTS.md` only through a `CLAUDE.md` importing it.
    read_by_claude: bool,
}

#[derive(Serialize, Debug)]
pub struct Instructions {
    /// Whether odev ai has Claude read the instructions of the added folders (odev-plugin-ai
    /// sets `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD`).
    added_read: bool,
    folders: Vec<FolderInstructions>,
    files: Vec<InstructionFile>,
}

fn canon(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn expand(raw: &str, home: &Path) -> PathBuf {
    match raw.strip_prefix("~") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(raw),
    }
}

fn read_capped(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(meta) if meta.len() <= MAX_BYTES => fs::read_to_string(path).unwrap_or_default(),
        _ => String::new(),
    }
}

fn strip_code_spans(line: &str) -> String {
    line.split('`').step_by(2).collect::<Vec<_>>().join(" ")
}

fn resolve_import(raw: &str, base: &Path, home: &Path) -> PathBuf {
    if raw.starts_with("~/") || raw.starts_with('/') {
        expand(raw, home)
    } else {
        base.join(raw)
    }
}

/// The files `text` imports with `@path`, outside code, that exist.
fn import_targets(text: &str, base: &Path, home: &Path) -> Vec<PathBuf> {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        for token in strip_code_spans(line).split_whitespace() {
            let Some(raw) = token.strip_prefix('@').filter(|r| !r.is_empty()) else {
                continue;
            };
            let path = resolve_import(raw, base, home);
            if path.is_file() {
                out.push(path);
            }
        }
    }
    out
}

/// Whether `claude` makes Claude read `agents`: a symlink to it, or a file importing it.
fn bridges(claude: &Path, agents: &Path, home: &Path) -> bool {
    if !claude.is_file() {
        return false;
    }
    let agents = canon(agents);
    if canon(claude) == agents {
        return true;
    }
    let base = claude.parent().unwrap_or(Path::new("/"));
    import_targets(&read_capped(claude), base, home)
        .iter()
        .any(|t| canon(t) == agents)
}

fn claude_files(dir: &Path) -> [PathBuf; 2] {
    [dir.join("CLAUDE.md"), dir.join(".claude").join("CLAUDE.md")]
}

/// The file a folder keeps its instructions in: its `AGENTS.md`, else its `CLAUDE.md`.
fn folder_file(dir: &Path) -> Option<PathBuf> {
    let agents = dir.join("AGENTS.md");
    if agents.is_file() {
        return Some(agents);
    }
    claude_files(dir).into_iter().find(|p| p.is_file())
}

fn folder(dir: &Path, added: bool, home: &Path) -> FolderInstructions {
    let file = folder_file(dir);
    let agents = dir.join("AGENTS.md");
    let read_by_claude = match &file {
        Some(f) if *f == agents => claude_files(dir).iter().any(|c| bridges(c, &agents, home)),
        Some(_) => true,
        None => false,
    };
    FolderInstructions {
        dir: dir.display().to_string(),
        added,
        content: file.as_deref().map(read_capped).unwrap_or_default(),
        file: file.map(|f| f.display().to_string()),
        read_by_claude,
    }
}

struct Scan<'a> {
    home: &'a Path,
    /// What the sandbox mounts, canonical; `None` where it hides nothing (macOS).
    mounted: Option<Vec<PathBuf>>,
    seen: HashSet<PathBuf>,
    out: Vec<InstructionFile>,
    dirs_left: usize,
}

impl Scan<'_> {
    fn visible(&self, path: &Path) -> bool {
        let path = canon(path);
        self.mounted
            .as_ref()
            .is_none_or(|roots| roots.iter().any(|r| path.starts_with(r)))
    }

    fn push(&mut self, path: &Path, kind: &str, skipped: Option<&str>, depth: usize) {
        if !path.is_file() || !self.seen.insert(canon(path)) {
            return;
        }
        self.out.push(InstructionFile {
            path: path.display().to_string(),
            kind: kind.into(),
            skipped: skipped.map(Into::into),
            depth,
            content: read_capped(path),
        });
        if skipped.is_none() {
            self.imports(path, depth + 1);
        }
        if skipped.is_none_or(|s| s == WHEN_NEEDED) {
            self.mentions(path, depth + 1);
        }
    }

    /// The files `file` tells the AI to read by their `~/…` path, not imported with `@`:
    /// Claude opens them itself, only when the instructions call for it.
    fn mentions(&mut self, file: &Path, depth: usize) {
        if depth > MAX_IMPORT_DEPTH {
            return;
        }
        for token in crate::agents_dir::extract_tilde_tokens(&read_capped(file)) {
            let target = expand(&token, self.home);
            let text = target
                .extension()
                .is_some_and(|e| TEXT_EXTENSIONS.iter().any(|t| e.eq_ignore_ascii_case(t)));
            if !text {
                continue;
            }
            let skipped = if self.visible(&target) {
                WHEN_NEEDED
            } else {
                "outside_sandbox"
            };
            self.push(&target, "reference", Some(skipped), depth);
        }
    }

    fn imports(&mut self, file: &Path, depth: usize) {
        if depth > MAX_IMPORT_DEPTH {
            return;
        }
        let base = file.parent().unwrap_or(Path::new("/"));
        for target in import_targets(&read_capped(file), base, self.home) {
            let skipped = (!self.visible(&target)).then_some("outside_sandbox");
            self.push(&target, "import", skipped, depth);
        }
    }

    /// `dir`'s own files, `.claude/CLAUDE.md` left out at home where it is the global one.
    fn folder_files(&mut self, dir: &Path, kind: &str, skipped: Option<&str>) {
        let [claude, dot_claude] = claude_files(dir);
        self.push(&claude, kind, skipped, 0);
        if dir != self.home {
            self.push(&dot_claude, kind, skipped, 0);
        }
        self.push(&dir.join("CLAUDE.local.md"), "local", skipped, 0);
    }

    fn ancestors(&mut self, cwd: &Path) {
        let mut chain: Vec<&Path> = cwd.ancestors().filter(|a| a.parent().is_some()).collect();
        chain.reverse();
        for dir in chain {
            let kind = if dir == cwd { "project" } else { "parent" };
            let skipped = (!self.visible(dir)).then_some("outside_sandbox");
            self.folder_files(dir, kind, skipped);
        }
    }

    fn nested(&mut self, dir: &Path, depth: usize) {
        if depth > NESTED_DEPTH || self.out.len() >= NESTED_MAX || self.dirs_left == 0 {
            return;
        }
        self.dirs_left -= 1;
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                !name.starts_with('.') && !SKIPPED_DIRS.contains(&name.as_str())
            })
            .map(|e| e.path())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            for file in claude_files(&sub) {
                self.push(&file, "nested", Some("on_demand"), 0);
            }
            self.nested(&sub, depth + 1);
        }
    }
}

fn added_dirs_read(home: &Path) -> bool {
    read_capped(&home.join(PLUGIN_CLAUDE_HANDLER)).contains(ADD_DIR_FLAG)
}

fn mounted_roots(cwd: &Path, dirs: &[PathBuf], home: &Path) -> Option<Vec<PathBuf>> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let shared = [home.join(".claude"), home.join(".agents")];
    Some(
        std::iter::once(cwd)
            .chain(dirs.iter().map(PathBuf::as_path))
            .chain(shared.iter().map(PathBuf::as_path))
            .map(canon)
            .collect(),
    )
}

fn overview_in(cwd: &Path, dirs: &[PathBuf], home: &Path, added_read: bool) -> Instructions {
    let mut scan = Scan {
        home,
        mounted: mounted_roots(cwd, dirs, home),
        seen: HashSet::new(),
        out: Vec::new(),
        dirs_left: NESTED_DIRS,
    };
    scan.push(&home.join(".claude").join("CLAUDE.md"), "global", None, 0);
    scan.ancestors(cwd);
    for dir in dirs {
        let skipped = (!added_read).then_some("add_dir_off");
        scan.folder_files(dir, "added", skipped);
    }
    scan.nested(cwd, 1);
    let folders = std::iter::once(folder(cwd, false, home))
        .chain(dirs.iter().map(|d| folder(d, true, home)))
        .collect();
    Instructions {
        added_read,
        folders,
        files: scan.out,
    }
}

/// What the agent of a conversation working in `cwd`, with `dirs` added, is told to follow.
/// Off the main thread: it walks the folders (up to thousands of entries).
#[tauri::command]
pub async fn instructions_overview(cwd: String, dirs: Vec<String>) -> Result<Instructions, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let home = home();
        let dirs: Vec<PathBuf> = dirs.iter().map(|d| expand(d, &home)).collect();
        overview_in(&expand(&cwd, &home), &dirs, &home, added_dirs_read(&home))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Make the folder's `CLAUDE.md` import its `AGENTS.md`, creating it when there is none.
fn ensure_bridge(dir: &Path, home: &Path) -> Result<(), String> {
    let agents = dir.join("AGENTS.md");
    let claude = claude_files(dir);
    if claude.iter().any(|c| bridges(c, &agents, home)) {
        return Ok(());
    }
    let res = match claude.iter().find(|c| c.is_file()) {
        Some(c) => {
            fs::read_to_string(c).and_then(|text| fs::write(c, format!("{BRIDGE}\n\n{text}")))
        }
        None => fs::write(&claude[0], format!("{BRIDGE}\n")),
    };
    res.map_err(|e| e.to_string())
}

fn save_in(dir: &Path, content: &str, home: &Path) -> Result<String, String> {
    let file = folder_file(dir).unwrap_or_else(|| dir.join("AGENTS.md"));
    // A symlink pointing out of the folder would have this write land elsewhere.
    if file.exists() && !canon(&file).starts_with(canon(dir)) {
        return Err(format!("{} points outside the folder", file.display()));
    }
    fs::write(&file, content).map_err(|e| e.to_string())?;
    if file == dir.join("AGENTS.md") {
        ensure_bridge(dir, home)?;
    }
    Ok(file.display().to_string())
}

/// Save the instructions of `dir`, one of the conversation's folders, in its `AGENTS.md`
/// (or the `CLAUDE.md` it already has instead), so that Claude reads them at its next start.
#[tauri::command]
pub async fn save_folder_instructions(
    cwd: String,
    dirs: Vec<String>,
    dir: String,
    content: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        save_folder_instructions_sync(cwd, dirs, dir, content)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn save_folder_instructions_sync(
    cwd: String,
    dirs: Vec<String>,
    dir: String,
    content: String,
) -> Result<String, String> {
    let home = home();
    let target = canon(&expand(&dir, &home));
    let ours = std::iter::once(&cwd)
        .chain(dirs.iter())
        .any(|d| canon(&expand(d, &home)) == target);
    if !ours || !target.is_dir() {
        return Err("not a folder of this conversation".into());
    }
    save_in(&target, &content, &home)
}

/// Write `path`, one of the files the conversation's agent reads. One kept in `~/.agents` is
/// saved through it, so that it keeps its history there as when edited in the Settings.
fn save_listed(
    cwd: &Path,
    dirs: &[PathBuf],
    home: &Path,
    path: &str,
    content: &str,
) -> Result<(), String> {
    let target = canon(Path::new(path));
    let listed = overview_in(cwd, dirs, home, true)
        .files
        .iter()
        .any(|f| canon(Path::new(&f.path)) == target);
    if !listed || !target.is_file() {
        return Err("not an instruction file of this conversation".into());
    }
    if let Ok(rel) = target.strip_prefix(canon(&home.join(".agents"))) {
        return crate::agents_dir::save_agents_file_in(home, &rel.to_string_lossy(), content);
    }
    fs::write(&target, content).map_err(|e| e.to_string())
}

/// Save `path`, one of the instruction files listed by `instructions_overview`.
#[tauri::command]
pub async fn save_instruction_file(
    cwd: String,
    dirs: Vec<String>,
    path: String,
    content: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let home = home();
        let dirs: Vec<PathBuf> = dirs.iter().map(|d| expand(d, &home)).collect();
        save_listed(&expand(&cwd, &home), &dirs, &home, &path, &content)?;
        crate::config::sync_agents_md_default();
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("odev-desk-instr-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home/.claude")).unwrap();
        fs::create_dir_all(root.join("home/odoo/repo/sub/deep")).unwrap();
        fs::create_dir_all(root.join("home/extra")).unwrap();
        canon(&root)
    }

    fn kinds(i: &Instructions) -> Vec<(String, String, Option<String>)> {
        i.files
            .iter()
            .map(|f| {
                let name = Path::new(&f.path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                (name, f.kind.clone(), f.skipped.clone())
            })
            .collect()
    }

    #[test]
    fn lists_what_claude_reads_in_order() {
        let root = tree("order");
        let home = root.join("home");
        let repo = home.join("odoo/repo");
        fs::write(home.join(".claude/CLAUDE.md"), "global\n").unwrap();
        fs::write(home.join("odoo/CLAUDE.md"), "parent\n").unwrap();
        fs::write(repo.join("CLAUDE.md"), "@AGENTS.md and `@ignored.md`\n").unwrap();
        fs::write(repo.join("AGENTS.md"), "rules\n").unwrap();
        fs::write(repo.join("ignored.md"), "x\n").unwrap();
        fs::write(repo.join("sub/deep/CLAUDE.md"), "deep\n").unwrap();
        fs::write(home.join("extra/CLAUDE.md"), "extra\n").unwrap();
        let got = overview_in(&repo, &[home.join("extra")], &home, false);
        let outside = cfg!(target_os = "linux").then(|| "outside_sandbox".to_string());
        assert_eq!(
            kinds(&got),
            vec![
                ("CLAUDE.md".into(), "global".into(), None),
                ("CLAUDE.md".into(), "parent".into(), outside),
                ("CLAUDE.md".into(), "project".into(), None),
                ("AGENTS.md".into(), "import".into(), None),
                (
                    "CLAUDE.md".into(),
                    "added".into(),
                    Some("add_dir_off".into())
                ),
                (
                    "CLAUDE.md".into(),
                    "nested".into(),
                    Some("on_demand".into())
                ),
            ]
        );
        assert!(got.folders[0].read_by_claude);
        assert_eq!(got.folders[0].content, "rules\n");
        assert!(got.folders[1].added && got.folders[1].read_by_claude);
        assert_eq!(got.files[0].content, "global\n");
    }

    #[test]
    fn lists_the_files_the_instructions_name_as_read_when_needed() {
        let root = tree("refs");
        let home = root.join("home");
        let repo = home.join("odoo/repo");
        fs::write(
            home.join(".claude/CLAUDE.md"),
            "On Odoo, `Read ~/.claude/ODOO.md` first.\n",
        )
        .unwrap();
        fs::write(
            home.join(".claude/ODOO.md"),
            "Tests: ~/.claude/ODOO-TESTS.md. Not ~/.bashrc nor ~/.claude/missing.md\n",
        )
        .unwrap();
        fs::write(home.join(".claude/ODOO-TESTS.md"), "tests\n").unwrap();
        fs::write(home.join(".bashrc"), "x\n").unwrap();
        let got = overview_in(&repo, &[], &home, true);
        let when = Some("when_needed".to_string());
        assert_eq!(
            kinds(&got),
            vec![
                ("CLAUDE.md".into(), "global".into(), None),
                ("ODOO.md".into(), "reference".into(), when.clone()),
                ("ODOO-TESTS.md".into(), "reference".into(), when),
            ]
        );
        assert_eq!(got.files[2].depth, 2);
        let tests = home.join(".claude/ODOO-TESTS.md");
        save_listed(&repo, &[], &home, &tests.to_string_lossy(), "v2\n").unwrap();
        assert_eq!(fs::read_to_string(tests).unwrap(), "v2\n");
    }

    #[test]
    fn saving_writes_agents_md_and_bridges_it_once() {
        let root = tree("save");
        let home = root.join("home");
        let repo = home.join("odoo/repo");
        assert!(!folder(&repo, false, &home).read_by_claude);
        save_in(&repo, "Answer in French\n", &home).unwrap();
        assert_eq!(
            fs::read_to_string(repo.join("AGENTS.md")).unwrap(),
            "Answer in French\n"
        );
        assert_eq!(
            fs::read_to_string(repo.join("CLAUDE.md")).unwrap(),
            "@AGENTS.md\n"
        );
        save_in(&repo, "Answer in English\n", &home).unwrap();
        assert_eq!(
            fs::read_to_string(repo.join("CLAUDE.md")).unwrap(),
            "@AGENTS.md\n"
        );
        assert!(folder(&repo, false, &home).read_by_claude);
    }

    #[test]
    fn an_unlinked_agents_md_gets_imported_by_the_existing_claude_md() {
        let root = tree("bridge");
        let home = root.join("home");
        let repo = home.join("odoo/repo");
        fs::write(repo.join("AGENTS.md"), "rules\n").unwrap();
        fs::write(repo.join("CLAUDE.md"), "# Mine\n").unwrap();
        assert!(!folder(&repo, false, &home).read_by_claude);
        save_in(&repo, "rules v2\n", &home).unwrap();
        assert_eq!(
            fs::read_to_string(repo.join("CLAUDE.md")).unwrap(),
            "@AGENTS.md\n\n# Mine\n"
        );
    }

    #[test]
    fn an_existing_claude_md_alone_is_edited_in_place() {
        let root = tree("inplace");
        let home = root.join("home");
        let repo = home.join("odoo/repo");
        fs::write(repo.join("CLAUDE.md"), "old\n").unwrap();
        save_in(&repo, "new\n", &home).unwrap();
        assert_eq!(fs::read_to_string(repo.join("CLAUDE.md")).unwrap(), "new\n");
        assert!(!repo.join("AGENTS.md").exists());
    }

    #[test]
    fn saves_only_a_file_the_agent_reads() {
        let root = tree("listed");
        let home = root.join("home");
        let repo = home.join("odoo/repo");
        fs::write(repo.join("CLAUDE.md"), "old\n").unwrap();
        fs::write(home.join("extra/notes.md"), "notes\n").unwrap();
        let claude = repo.join("CLAUDE.md").display().to_string();
        save_listed(&repo, &[], &home, &claude, "new\n").unwrap();
        assert_eq!(fs::read_to_string(repo.join("CLAUDE.md")).unwrap(), "new\n");
        let notes = home.join("extra/notes.md").display().to_string();
        assert!(save_listed(&repo, &[], &home, &notes, "x").is_err());
        assert_eq!(
            fs::read_to_string(home.join("extra/notes.md")).unwrap(),
            "notes\n"
        );
    }

    #[test]
    fn refuses_folders_outside_the_conversation() {
        let err = save_folder_instructions_sync(
            "/nonexistent-a".into(),
            vec![],
            "/tmp".into(),
            "x".into(),
        );
        assert!(err.is_err());
    }
}

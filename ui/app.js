// Odesk front-end: plain JS on top of Tauri's global API and xterm.js.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const dialog = window.__TAURI__.dialog;

const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];
const PAGE = 30;
/** Conversations rendered per open group at first; scrolling to its end adds GROUP_PAGE more. */
const GROUP_PAGE = 20;
const groupShown = new Map();

const state = {
  sessions: [], // loaded so far
  total: 0,
  query: "",
  loading: false,
  settings: {}, // per-conversation settings, keyed by session id
  profiles: [], // root-directory profiles from ~/.config/odev-desk/profiles.json
  openTabGroups: new Set(), // groups unfolded by hand while the bar folds the others by itself
  currentProfile: null, // resolved profile for the active conversation
  terms: new Map(), // key -> { term, fit, el, alive }
  current: null, // { key, session|null, task|null, draft settings }
  pendingNew: [], // new conversations waiting for their session file to appear
  tabSessions: new Map(), // id -> session of each open tab, kept when the list no longer shows it
  recent: [], // the latest conversations, unfiltered: where a new one is looked for
  closedTabs: [], // recently closed session tabs, reopened in LIFO order (Ctrl+Shift+T)
  tasks: [], // shell commands run from the app (fixes, updates): { key, title, command }
  prefs: {}, // UI preferences, kept in localStorage
  check: null, // last check_system result
  renaming: null, // id of the session whose title is being edited in the list
};

// ------------------------------------------------------------------ helpers
let toastTimer;
/** A short message; `detail` (an error's full text) adds a button copying it. */
function toast(msg, err = false, detail = "", action = null, ms = err ? 8000 : 2600) {
  const t = $("#toast");
  t.replaceChildren(el("span", "", msg));
  if (detail && detail !== msg) {
    const copy = el("button", "toast-copy", T("toast.copy_detail"));
    copy.onclick = () => copyText(detail, T("toast.copied"));
    t.append(copy);
  }
  if (action) t.append(action);
  t.classList.toggle("err", err);
  t.hidden = false;
  const hide = () => (toastTimer = setTimeout(() => (t.hidden = true), ms));
  clearTimeout(toastTimer);
  hide();
  // Kept while the pointer is over it, to read it or reach its button.
  t.onmouseenter = () => clearTimeout(toastTimer);
  t.onmouseleave = hide;
}
/** First line of an error, short enough to read at a glance: the whole of it is copied on demand. */
function errorSummary(e) {
  const line = String(e)
    .split("\n")
    .map((l) => l.trim())
    .find(Boolean);
  if (!line) return T("toast.error");
  return line.length > 200 ? `${line.slice(0, 199)}…` : line;
}
const toastError = (e) => toast(errorSummary(e), true, String(e));
async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toastError(e);
    throw e;
  }
}
const safeKey = (k) => k.replace(/[^A-Za-z0-9_-]/g, "_");
const BUCKETS = ["today", "yesterday", "week", "month", "older"];
function bucket(sec) {
  const days = (Date.now() / 1000 - sec) / 86400;
  if (days < 1) return BUCKETS[0];
  if (days < 2) return BUCKETS[1];
  if (days < 7) return BUCKETS[2];
  if (days < 30) return BUCKETS[3];
  return BUCKETS[4];
}
function rel(sec) {
  const m = (Date.now() / 1000 - sec) / 60;
  if (m < 1) return T("time.now");
  if (m < 60) return T("time.min", { n: Math.round(m) });
  if (m < 1440) return T("time.hour", { n: Math.round(m / 60) });
  return T("time.day", { n: Math.round(m / 1440) });
}
const shortPath = (p) => (p || "").replace(/^\/(home|Users)\/[^/]+/, "~");
const baseName = (p) => (p || "").replace(/\/+$/, "").split("/").pop() || "~";
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
};
/** Projects root configured in Settings → Conversations, or `<Documents>/Odesk`. */
function effectiveProjectsDir() {
  return (state.prefs.projectsDir || state.defaultProjectsDir || "").replace(/\/+$/, "");
}
/** The Projects folder as shown to the user. */
const projectsDirLabel = () => shortPath(effectiveProjectsDir() || "~/Documents/Odesk");
/** True when `cwd` is an auto-created standalone folder (no workspace chosen) or legacy playground. */
function isStandaloneCwd(cwd) {
  if (!cwd) return true;
  if (state.playground && cwd === state.playground) return true;
  const root = effectiveProjectsDir();
  if (root && cwd.startsWith(`${root}/_conversations/`)) return true;
  return /\/_conversations\/[^/]+$/.test(cwd);
}
/** The folders worked in, most recent first, then the spaces' own; no dated one of a one-off
 * conversation. Read by loadFolders, which leaves out those that can't be used. */
function knownFolders() {
  const seen = [...state.sessions].sort((a, b) => b.mtime - a.mtime).map((s) => s.cwd);
  return (state.folders || [...new Set(seen)]).filter((f) => f && !isStandaloneCwd(f) && !isHiddenFolder(f));
}
/** A folder the user no longer wants offered; a search in New conversation still finds it. */
const isHiddenFolder = (f) => (state.prefs.hiddenFolders || []).includes(f);
function setHiddenFolder(f, hidden) {
  const others = (state.prefs.hiddenFolders || []).filter((x) => x !== f);
  state.prefs.hiddenFolders = hidden ? [...others, f] : others;
  savePrefs();
}
/** Stop offering folder `f`, then `redraw` what offered it. Nothing is deleted, and it can be undone. */
function hideFolder(f, redraw = () => {}) {
  setHiddenFolder(f, true);
  const undo = el("button", "toast-copy", T("file.undo"));
  undo.onclick = () => {
    showFolderAgain(f);
    redraw();
  };
  toast(T("folder.hidden", { name: baseName(f) }), false, "", undo, 8000);
  redraw();
}
function showFolderAgain(f) {
  setHiddenFolder(f, false);
  toast(T("folder.shown", { name: baseName(f) }));
}
const isPinnedFolder = (f) => (state.prefs.pinnedFolders || []).includes(f);
/** The folders offered: all the pinned ones first, then the most recent, `limit` in all. */
function recentFolders(limit = 12) {
  const known = knownFolders();
  const pins = known.filter(isPinnedFolder);
  return [...pins, ...known.filter((f) => !isPinnedFolder(f)).slice(0, Math.max(0, limit - pins.length))];
}
/** Read the usable folders again, then `redraw` what offers them when they changed. */
async function loadFolders(redraw) {
  const found = await invoke("usable_folders", {
    more: [...(state.prefs.pinnedFolders || []), ...profileFolders()],
  }).catch(() => null);
  if (!found || found.join("\0") === state.folders?.join("\0")) return;
  state.folders = found;
  redraw();
}
/** The search box above a choice of folders: the known ones at once, then those on this computer.
 * `redraw` draws the choice again from `folders()` while `q` is not empty. */
function folderFinder(input, box, redraw) {
  const find = { q: "", found: null, timer: 0 };
  const look = async (q) => {
    const near = [effectiveProjectsDir()].filter(Boolean);
    const found = await invoke("find_folders", { query: q, near }).catch(() => null);
    if (q !== find.q) return;
    find.found = found || [];
    redraw();
  };
  input.oninput = () => {
    find.q = input.value.trim();
    find.found = null;
    clearTimeout(find.timer);
    if (find.q) find.timer = setTimeout(look, 200, find.q);
    redraw();
  };
  input.onkeydown = (e) => {
    if (!find.q || e.ctrlKey || e.metaKey || !["Enter", "Escape"].includes(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Enter") return box.querySelector(".choice:not(.other)")?.click();
    find.clear();
    redraw();
  };
  find.clear = () => {
    clearTimeout(find.timer);
    input.value = find.q = "";
  };
  find.folders = () => {
    const words = find.q
      .toLowerCase()
      .split(/[\s/~]+/)
      .filter(Boolean);
    const known = knownFolders().filter((f) => {
      const name = baseName(f).toLowerCase();
      const path = shortPath(f).toLowerCase();
      return words.some((w) => name.includes(w)) && words.every((w) => path.includes(w));
    });
    return [...new Set([...known, ...(find.found || [])])].slice(0, 12);
  };
  /** Under the results: still looking, or nothing there. */
  find.note = (count) => {
    if (!find.q || (find.found && count)) return [];
    return [el("p", "hint folder-find-note", T(find.found ? "wiz.find_none" : "wiz.finding"))];
  };
  return find;
}
/** The name of a folder offered; found by a search, also where it is: many share a name. */
function folderLabel(f, find) {
  const where = find?.q ? shortPath(f).slice(0, -baseName(f).length - 1) : "";
  const name = el("b", "", baseName(f));
  if (isPinnedFolder(f)) name.prepend(svgIcon("pin"));
  return [name, ...(where ? [el("small", "", where)] : [])];
}
/** Line icons (24×24, stroked in the text colour), for buttons and lists. */
const ICONS = {
  sidebar: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>',
  pencil: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  power: '<path d="M12 3v9"/><path d="M6.4 6.4a8 8 0 1 0 11.2 0"/>',
  pin: '<path d="M12 17v5"/><path d="M9 3h6l-1 6 3 3v2H7v-2l3-3z"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  keyboard:
    '<rect x="2" y="6" width="20" height="12" rx="2"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10"/>',
  contrast: '<circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 1 0 18z" fill="currentColor"/>',
  sliders: '<path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6"/>',
  settings: '<path d="M20 7h-9M14 17H5"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/>',
  film: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 4v16M17 4v16M3 9h4M3 15h4M17 9h4M17 15h4"/>',
  sparkles: '<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/><path d="M19 15v4M17 17h4"/>',
  file: '<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6M8 13h8M8 17h6"/>',
  check: '<circle cx="12" cy="12" r="9"/><path d="M8 12l3 3 5-6"/>',
  tasks: '<path d="M4 6.5l1.5 1.5L8.5 5M4 13l1.5 1.5L8.5 11.5M4 19.5L5.5 21l3-3M12 6.5h8M12 13h8M12 19.5h8"/>',
  activity: '<path d="M22 12h-4l-3 9L9 3l-3 9H2"/>',
  terminal: '<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M6 9l4 3-4 3M12 15h5"/>',
  play: '<circle cx="12" cy="12" r="9"/><path d="M10 8.5v7l5.5-3.5z" fill="currentColor"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4.2-4.2"/>',
  grid: '<rect x="4" y="4" width="7" height="7" rx="1.5"/><rect x="13" y="4" width="7" height="7" rx="1.5"/><rect x="4" y="13" width="7" height="7" rx="1.5"/><rect x="13" y="13" width="7" height="7" rx="1.5"/>',
  menu: '<path d="M4 6h16M4 12h16M4 18h16"/>',
  chevron: '<path d="M7 10l5 5 5-5"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  "win-min": '<path d="M5 12h14"/>',
  "win-max": '<rect x="5" y="5" width="14" height="14" rx="1.5"/>',
  "win-restore": '<rect x="4" y="9" width="11" height="11" rx="1.5"/><path d="M9 5h9a1.5 1.5 0 0 1 1.5 1.5V15"/>',
  bell: '<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15z"/><path d="M10 20a2 2 0 0 0 4 0"/>',
  refresh: '<path d="M20 11a8 8 0 1 0-2.3 5.7"/><path d="M20 4v7h-7"/>',
  branch:
    '<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10c0 4-6 3-11.5 7.5"/>',
  // menus
  "chevron-right": '<path d="M10 7l5 5-5 5"/>',
  tick: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  "folder-plus":
    '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M12 10.5v5M9.5 13h5"/>',
  "folder-move":
    '<path d="M3 11V7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-1"/><path d="M3 13.5h9M9.5 11l2.5 2.5L9.5 16"/>',
  code: '<path d="M9 7l-5 5 5 5M15 7l5 5-5 5"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2"/>',
  copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h8"/>',
  paste: '<path d="M9 4h6v3H9z"/><path d="M15 5h2a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h2"/>',
  select: '<path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2"/>',
  eraser: '<path d="M8 20l-4-4 10-10 6 6-8 8z"/><path d="M8 20h12M9 11l6 6"/>',
  window: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18M7 6.5h.01M10 6.5h.01"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>',
  chat: '<path d="M21 12a8 8 0 0 1-8 8H4l2-3a8 8 0 1 1 15-5z"/>',
  zap: '<path d="M13 3L5 14h6l-1 7 8-11h-6z"/>',
  trash: '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/>',
  image:
    '<rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="8.5" cy="10" r="1.5"/><path d="M21 16l-5-5-5 5-2-2-6 5"/>',
  external: '<path d="M14 4h6v6M10 14L20 4M18 13v6a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h6"/>',
  undo: '<path d="M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>',
  download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
  upload: '<path d="M12 20V9M7 14l5-5 5 5M5 4h14"/>',
  "file-plus":
    '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5M12 11v6M9 14h6"/>',
  database:
    '<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v14c0 1.7 3.6 3 8 3s8-1.3 8-3V5"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>',
  hash: '<path d="M5 9h15M4 15h15M10 4L8 20M16 4l-2 16"/>',
  mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>',
  paperclip: '<path d="M20 11l-8.5 8.5a5 5 0 0 1-7-7L13 4a3.5 3.5 0 0 1 5 5l-8.5 8.5a2 2 0 0 1-3-3L14 7"/>',
  eye: '<path d="M2.5 12S6 5 12 5s9.5 7 9.5 7-3.5 7-9.5 7-9.5-7-9.5-7z"/><circle cx="12" cy="12" r="2.5"/>',
  bot: '<rect x="4" y="8" width="16" height="12" rx="3"/><path d="M12 4v4M9 13.5h.01M15 13.5h.01M9.5 17h5"/>',
  user: '<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>',
  "arrow-up": '<path d="M12 20V5M6 11l6-6 6 6"/>',
  more: '<circle cx="12" cy="5.5" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="12" cy="18.5" r="1.3"/>',
  // agents
  claude: '<path d="M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9"/>',
  copilot:
    '<circle cx="8" cy="13" r="3.2"/><circle cx="16" cy="13" r="3.2"/><path d="M11.2 13h1.6M4.8 13C4 9 6.5 5 12 5s8 4 7.2 8"/>',
  agy: '<path d="M12 20V5M6 11l6-6 6 6"/>',
  opencode: '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M8 10l3 2.5L8 15M13 15h4"/>',
};
function svgIcon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("i");
  svg.innerHTML = ICONS[name] || "";
  return svg;
}
/** An element holding the icon `name`, e.g. icon("pin", "gpin"). */
const icon = (name, cls = "ic") => {
  const e = el("span", cls);
  e.append(svgIcon(name));
  return e;
};
/** Fill the [data-icon] elements of the static markup. */
const applyIcons = () => $$("[data-icon]").forEach((e) => e.replaceChildren(svgIcon(e.dataset.icon)));
/** Where the folder picker opens: the "Default folder" preference as an absolute path ("~" is the
 * home folder), else the projects folder. */
async function pickStart() {
  const p = (state.prefs.pickDir || "").trim();
  if (!p) return effectiveProjectsDir() || undefined;
  if (p !== "~" && !p.startsWith("~/")) return p || undefined;
  const home = await window.__TAURI__.path.homeDir().catch(() => null);
  return home ? home.replace(/\/+$/, "") + p.slice(1) : undefined;
}
async function pickDir() {
  const dir = await dialog.open({ directory: true, multiple: false, defaultPath: await pickStart() });
  return typeof dir === "string" ? dir : null;
}
async function pickDirs() {
  const dirs = await dialog.open({ directory: true, multiple: true, defaultPath: await pickStart() });
  return Array.isArray(dirs) ? dirs.filter((d) => typeof d === "string") : typeof dirs === "string" ? [dirs] : [];
}
async function addDirs(dirs, paths, cwd = "") {
  let added = false;
  for (const p of paths) if (await addDir(dirs, p, cwd)) added = true;
  return added;
}

// ------------------------------------------------------------------ preferences
const PREFS_KEY = "odev-desk.prefs";
// ------------------------------------------------------------------ project windows
// The main window lists every conversation; a project window (☰ → New window) only the ones
// working in its folder (index.html?project=<path>). Preferences are shared between windows.
const PROJECT = (new URLSearchParams(location.search).get("project") || "").replace(/(.)\/+$/, "$1");
const PROFILE_WIN = (new URLSearchParams(location.search).get("profile") || "").trim();
const WIN = (() => {
  try {
    return window.__TAURI__.window.getCurrentWindow().label;
  } catch {
    return "main";
  }
})();
/** Whether a conversation working in `cwd` belongs in this window. */
const inProject = (cwd) => !PROJECT || cwd === PROJECT || (cwd || "").startsWith(`${PROJECT}/`);
const openProjectWindow = (path) => call("open_project_window", { path }).catch(() => {});
const openProfileWindow = (id, name) => call("open_profile_window", { id, name }).catch(() => {});
async function pickProjectWindow() {
  const dir = await pickDir();
  if (dir) openProjectWindow(dir);
}
/** How a conversation is started. [segments] are dropped when a {value} in them is empty. */
const DEFAULT_LAUNCHER =
  "odev ai -f [--cli {cli}] [--resume {id}] [-d {dirs}] [--clipboard {clip}] [--net-filter {net}] [{settings}] [--model {model}] [{yolo}] [{db}] [-V {version}] [{prompt}]";
const OLD_DEFAULT_LAUNCHERS = [
  "odev ai -f [--cli {cli}] [--resume {id}] [-d {dirs}] [--clipboard {clip}] [--net-filter {net}] [--model {model}] [{yolo}] [{db}] [-V {version}] [{prompt}]",
  "odev ai -f [--cli {cli}] [--resume {id}] [-d {dirs}] [--clipboard {clip}] [--net-filter {net}] [--model {model}] [{yolo}] [{db}] [{keep}] [-V {version}] [{prompt}]",
  "odev ai -f [--cli {cli}] [--resume {id}] [-d {dirs}] [--clipboard {clip}] [--model {model}] [{yolo}] [{db}] [{keep}] [-V {version}] [{prompt}]",
  "odev ai -f [--cli {cli}] [--resume {id}] [-d {dirs}] [--model {model}] [{yolo}] [{db}] [{keep}] [-V {version}] [{prompt}]",
  "odev ai [--cli {cli}] [--resume {id}] [-d {dirs}] [--model {model}] [{yolo}] [{db}] [{keep}] [-V {version}] [{prompt}]",
  "odev ai [--cli {cli}] [--resume {id}] [-d {dirs}] [--model {model}] [{yolo}] [{db}] [-V {version}] [{prompt}]",
  "odev ai [--cli {cli}] [--resume {id}] [-d {dirs}] [--model {model}] [{db}] [-V {version}] [{prompt}]",
  "odev ai [--resume {id}] [-d {dirs}] [--model {model}] [{db}] [-V {version}] [{prompt}]",
];
const PREF_DEFAULTS = {
  group: "folder",
  sort: "recent",
  path: "repo",
  sideWidth: 290,
  theme: "system",
  lang: "en",
  feeder: false, // "Demo database" (odoo-feeder) in New conversation
  demo: false, // "Demo video" in New conversation
  voice: false, // dictation: the microphone of the messages, and its settings
  docs: false, // the setup assistant also clones odoo/documentation
  density: "condensed",
  startOn: "last",
  lastOpen: null,
  openIds: [], // the conversations running at quit, reopened with lastOpen at the next start
  pinnedFolders: [],
  hiddenFolders: [], // no longer offered to start a conversation in; back once one is started there
  brand: null,
  launcher: null,
  editorCmd: "code {dir}",
  folderCmd: "", // empty: the system's file manager
  scanCmd: "", // empty: odev ai-scan --format json {dirs}
  secretGuard: true, // asks before a message or a paste that looks like it holds a password or a key goes to the AI
  scanMode: "default", // "default" (fast on Odoo repos), "uncommitted" (git: local/ignored only), "off"
  browser: "", // empty: the system's default browser
  browserDev: "", // for links to services on this computer (localhost); empty: same as browser
  pickDir: "", // where the folder picker opens; empty: the projects folder
  projectsDir: "", // empty: <Documents>/Odesk (for new workspaces & standalone conversations)
  driveRemote: "", // empty: auto-pick odoo remote or first Drive remote in rclone.conf
  agents: { claude: true, copilot: true, agy: true, opencode: true },
  launchers: [],
  notify: "claude", // "claude" (its own signals), "guess" (also a pause after output), "off"
  fontSize: "13",
  listPrs: true, // the list's git badges ask GitHub (gh) for the user's pull requests
  showQuota: true, // the Claude quota (5-hour session, week) under the list
  uiZoom: "100", // Settings → Interface → Interface size, in percent: the whole window, terminal included
  pinned: [],
  collapsed: {},
  foldedTabGroups: [], // tab groups folded behind their chip: a profile's id, or folder:<path>
  tabGroup: "profile", // the tab bar's groups: by space, by folder, or none
  activeOnly: false, // show only the conversations open in a tab in the sidebar list
  activeProfile: "", // selected space id in the sidebar switcher ("" = all)
  label: "title",
  openAs: "tabs", // running conversations: "list" (Active group) or "tabs" (above the terminal)
  githubOrgs: [], // organisations a token was saved for here (names only, the tokens are odev's)
  tabOverflow: "shrink", // many tabs: "shrink" them down to a minimum width, or "scroll" at a fixed width
  tabStyle: "line", // active tab: "line" (outlined, as before) or "chrome" (joined to the content, rounded)
  tabPath: true, // the folder name under each tab's title
  sidePeekHover: true, // list hidden: pointing at the handle on the left edge slides it in, without a click
  sidePeekDelay: "400", // ms the pointer stays on that handle before the list slides in
  spaceAccordion: true, // one space open at a time in the list: opening one folds the others
  chatView: false, // experimental: Claude conversations as a chat (chat.rs) instead of a terminal
  voiceDelay: "4", // dictation: seconds of silence before the message is sent, "0" never
  voiceDraft: true, // dictation: what is being said, shown before the phrase is over
  voiceModel: "fast", // dictation: "fast", or "precise" for a computer with a graphics chip
  voiceLang: "auto", // dictation: "auto", "fr" or "en"
  chatMode: "", // permission mode last chosen in a Claude chat, set again when the next one starts
  chatRecentCmds: {}, // agent -> its "/" commands last used in a chat, latest first
  defaultModels: {}, // agent -> the name of the model its last new chat started with, none asked
  agentChoices: {}, // agent -> the models, thinking levels and modes it last announced in a chat
  notSecrets: [], // findings of the secret scan the user said are not secrets: "rule|file|line"
  startWith: {}, // agent -> the mode last chosen in New conversation
  headIcons: true, // GNOME-style header: + and ▾ on the left, overview and ☰ menu on the right
  winButtons: true, // minimize and maximize next to the ✕, when the header is the title bar (GNOME shows only ✕)
  sbHidden: [], // status bar items turned off from its right-click menu
  projectDirs: {}, // project folder -> other folders every conversation in it can open
  projectAgent: {}, // project folder -> the AI its new conversations start with
  projectYolo: {}, // project folder -> starts its conversations with -y (when yolo is authorized)
  // Settings → Terminal
  termTheme: "app",
  termFont: "",
  chatFont: "", // Settings → Chat: "" the interface's, "serif" or "mono"
  chatSize: "14.5",
  chatLine: "1.6",
  chatWidth: "760", // the column's width in px, "full" for the whole window
  chatThinking: "folded", // the model's thinking: "folded", "active" (open while it works), "open" or "off"
  copyOnSelect: false, // selecting text in a conversation or a terminal copies it
  termLineHeight: "1.15",
  termCursor: "bar",
  termBlink: true,
  termPadding: "8",
  termColors: null, // a Ghostty theme's colours, picked in an earlier version (termTheme "ghostty:<name>")
  termBg: "",
  termFg: "",
  termCursorColor: "",
  termOpacity: "100",
  allowYolo: false,
  mdFull: false,
  mcpDodged: false, // "Read and change" stepped aside once, to explain itself
};
/** The look before 0.66: kept by whoever already used Odesk and never chose. */
const FORMER_LOOK = { density: "comfortable", openAs: "list", winButtons: false };
const PROJECT_CFG_KEYS = ["projectDirs", "launchers", "projectAgent", "projectYolo", "allowYolo"];
function projectConfigPayload() {
  return {
    projectDirs: state.prefs.projectDirs || {},
    launchers: state.prefs.launchers || [],
    projectAgent: state.prefs.projectAgent || {},
    projectYolo: state.prefs.projectYolo || {},
    allowYolo: !!state.prefs.allowYolo,
  };
}
function applyProjectConfig(cfg) {
  if (!cfg || typeof cfg !== "object") return;
  for (const k of PROJECT_CFG_KEYS) if (k in cfg) state.prefs[k] = cfg[k];
}
async function loadProjectConfig() {
  const cfg = await call("get_projects_config").catch(() => null);
  applyProjectConfig(cfg);
}
async function saveProjectConfig() {
  try {
    const saved = await invoke("save_projects_config", { config: projectConfigPayload() });
    applyProjectConfig(saved);
  } catch (e) {
    toastError(e);
  }
}
function uiPrefsSnapshot() {
  const copy = { ...state.prefs };
  for (const k of PROJECT_CFG_KEYS) delete copy[k];
  return copy;
}
function loadPrefs() {
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS_KEY) || "{}");
    let stripped = false;
    for (const k of PROJECT_CFG_KEYS) {
      if (k in raw) {
        delete raw[k];
        stripped = true;
      }
    }
    if (stripped) localStorage.setItem(PREFS_KEY, JSON.stringify(raw));
    const p = { ...PREF_DEFAULTS, ...(Object.keys(raw).length ? FORMER_LOOK : {}), ...raw };
    // A launcher equal to a built-in default is not a customisation: follow the current default.
    if (p.launcher === DEFAULT_LAUNCHER || OLD_DEFAULT_LAUNCHERS.includes(p.launcher)) p.launcher = null;
    // The former role became explicit choices: Sales → demo databases, Marketing → documentation.
    if (p.role) {
      if (p.role === "sales") p.feeder = true;
      if (p.role === "marketing") p.docs = true;
      delete p.role;
    }
    // Not tested enough yet: off for everyone once, then as chosen in Settings → Experimental.
    if (!p.experimental) Object.assign(p, { experimental: 1, demo: false, feeder: false, voice: false });
    // The home folder was only the former default: empty now opens the projects folder.
    if (p.pickDir === "~") p.pickDir = "";
    // The list slid in from an invisible strip over the terminal: a handle beside it took its place.
    delete p.sidePeek;
    delete p.sidePeekEdge;
    // Git stayed open from one conversation to the next: each has its own side panel now.
    if (p.gitDock && p.lastOpen) p.panels = { [p.lastOpen]: "git", ...p.panels };
    delete p.gitDock;
    // Notifications were a switch: on is now Claude's own signals only.
    if (typeof p.notify === "boolean") p.notify = p.notify ? "claude" : "off";
    // Spaces are always the list's sections: grouping by them became grouping by folder inside.
    if (p.group === "profile") p.group = "folder";
    return p;
  } catch {
    return { ...PREF_DEFAULTS };
  }
}
function savePrefs() {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(uiPrefsSnapshot()));
  } catch {
    /* not persisted */
  }
}
/** How each section (a space, or the whole list without spaces) groups its conversations. */
const groupBy = () => state.prefs.group;
/** Paging follows the server's order (most recent first): any other view needs every session. */
const needsAll = () =>
  state.prefs.sort !== "recent" ||
  groupBy() === "folder" ||
  state.prefs.pinned.length > 0 ||
  (state.prefs.pinnedFolders || []).length > 0 ||
  state.profiles.length > 0;
const pageSize = () => (needsAll() ? 100000 : PAGE);

// ------------------------------------------------------------------ theme
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
// ANSI colours tuned for each background (Ghostty-like: soft, readable, nothing neon).
const ANSI = {
  dark: {
    black: "#2a2b31",
    red: "#ef6b73",
    green: "#8bd49c",
    yellow: "#e6c384",
    blue: "#6cb6ff",
    magenta: "#d49ac4",
    cyan: "#5fd7d0",
    white: "#c8c9ce",
    brightBlack: "#6e6f77",
    brightRed: "#ff8a8f",
    brightGreen: "#a6e3b0",
    brightYellow: "#f5dea0",
    brightBlue: "#91c9ff",
    brightMagenta: "#e6b5d8",
    brightCyan: "#8de9e2",
    brightWhite: "#ffffff",
  },
  light: {
    black: "#212529",
    red: "#c92a2a",
    green: "#2b8a3e",
    yellow: "#9c6500",
    blue: "#1864ab",
    magenta: "#862e9c",
    cyan: "#0b7285",
    white: "#868e96",
    brightBlack: "#6c757d",
    brightRed: "#e03131",
    brightGreen: "#2f9e44",
    brightYellow: "#b77b00",
    brightBlue: "#1c7ed6",
    brightMagenta: "#ae3ec9",
    brightCyan: "#1098ad",
    brightWhite: "#495057",
  },
};
/** [r, g, b] of any CSS colour (a 1×1 canvas does the parsing). */
const colorCtx = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
function rgbOf(css) {
  colorCtx.clearRect(0, 0, 1, 1);
  colorCtx.fillStyle = "#000";
  colorCtx.fillStyle = css;
  colorCtx.fillRect(0, 0, 1, 1);
  return [...colorCtx.getImageData(0, 0, 1, 1).data.slice(0, 3)];
}
const hex = (rgb) => `#${rgb.map((x) => Math.round(x).toString(16).padStart(2, "0")).join("")}`;
const mix = (a, b, w) => hex(rgbOf(a).map((x, i) => x * w + rgbOf(b)[i] * (1 - w)));
/** Fixed terminal colour schemes (Settings → Terminal); their authors are in the README. */
const palette = (bg, fg, cursor, sel, c) => {
  const names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
  const out = { background: bg, foreground: fg, cursor, cursorAccent: bg, selectionBackground: sel };
  names.forEach((n, i) => {
    out[n] = c[i];
    out[`bright${n[0].toUpperCase()}${n.slice(1)}`] = c[i + 8];
  });
  return out;
};
const TERM_THEMES = {
  "catppuccin-mocha": palette("#1e1e2e", "#cdd6f4", "#f5e0dc", "#585b70", [
    "#45475a",
    "#f38ba8",
    "#a6e3a1",
    "#f9e2af",
    "#89b4fa",
    "#f5c2e7",
    "#94e2d5",
    "#bac2de",
    "#585b70",
    "#f38ba8",
    "#a6e3a1",
    "#f9e2af",
    "#89b4fa",
    "#f5c2e7",
    "#94e2d5",
    "#a6adc8",
  ]),
  "catppuccin-latte": palette("#eff1f5", "#4c4f69", "#dc8a78", "#acb0be", [
    "#5c5f77",
    "#d20f39",
    "#40a02b",
    "#df8e1d",
    "#1e66f5",
    "#ea76cb",
    "#179299",
    "#acb0be",
    "#6c6f85",
    "#d20f39",
    "#40a02b",
    "#df8e1d",
    "#1e66f5",
    "#ea76cb",
    "#179299",
    "#bcc0cc",
  ]),
  nord: palette("#2e3440", "#d8dee9", "#d8dee9", "#4c566a", [
    "#3b4252",
    "#bf616a",
    "#a3be8c",
    "#ebcb8b",
    "#81a1c1",
    "#b48ead",
    "#88c0d0",
    "#e5e9f0",
    "#4c566a",
    "#bf616a",
    "#a3be8c",
    "#ebcb8b",
    "#81a1c1",
    "#b48ead",
    "#8fbcbb",
    "#eceff4",
  ]),
  "solarized-dark": palette("#002b36", "#839496", "#93a1a1", "#073642", [
    "#073642",
    "#dc322f",
    "#859900",
    "#b58900",
    "#268bd2",
    "#d33682",
    "#2aa198",
    "#eee8d5",
    "#002b36",
    "#cb4b16",
    "#586e75",
    "#657b83",
    "#839496",
    "#6c71c4",
    "#93a1a1",
    "#fdf6e3",
  ]),
  "solarized-light": palette("#fdf6e3", "#657b83", "#586e75", "#eee8d5", [
    "#073642",
    "#dc322f",
    "#859900",
    "#b58900",
    "#268bd2",
    "#d33682",
    "#2aa198",
    "#eee8d5",
    "#002b36",
    "#cb4b16",
    "#586e75",
    "#657b83",
    "#839496",
    "#6c71c4",
    "#93a1a1",
    "#fdf6e3",
  ]),
  "gruvbox-dark": palette("#282828", "#ebdbb2", "#ebdbb2", "#504945", [
    "#282828",
    "#cc241d",
    "#98971a",
    "#d79921",
    "#458588",
    "#b16286",
    "#689d6a",
    "#a89984",
    "#928374",
    "#fb4934",
    "#b8bb26",
    "#fabd2f",
    "#83a598",
    "#d3869b",
    "#8ec07c",
    "#ebdbb2",
  ]),
  "gruvbox-light": palette("#fbf1c7", "#3c3836", "#3c3836", "#d5c4a1", [
    "#fdf4c1",
    "#cc241d",
    "#98971a",
    "#d79921",
    "#458588",
    "#b16286",
    "#689d6a",
    "#7c6f64",
    "#928374",
    "#9d0006",
    "#79740e",
    "#b57614",
    "#076678",
    "#8f3f71",
    "#427b58",
    "#3c3836",
  ]),
  "rose-pine": palette("#191724", "#e0def4", "#e0def4", "#403d52", [
    "#26233a",
    "#eb6f92",
    "#31748f",
    "#f6c177",
    "#9ccfd8",
    "#c4a7e7",
    "#ebbcba",
    "#e0def4",
    "#6e6a86",
    "#eb6f92",
    "#31748f",
    "#f6c177",
    "#9ccfd8",
    "#c4a7e7",
    "#ebbcba",
    "#e0def4",
  ]),
  "one-dark": palette("#282c34", "#abb2bf", "#abb2bf", "#3e4452", [
    "#282c34",
    "#e06c75",
    "#98c379",
    "#e5c07b",
    "#61afef",
    "#c678dd",
    "#56b6c2",
    "#abb2bf",
    "#5c6370",
    "#be5046",
    "#98c379",
    "#d19a66",
    "#61afef",
    "#c678dd",
    "#56b6c2",
    "#ffffff",
  ]),
  "tokyo-night": palette("#1a1b26", "#c0caf5", "#c0caf5", "#33467c", [
    "#15161e",
    "#f7768e",
    "#9ece6a",
    "#e0af68",
    "#7aa2f7",
    "#bb9af7",
    "#7dcfff",
    "#a9b1d6",
    "#414868",
    "#f7768e",
    "#9ece6a",
    "#e0af68",
    "#7aa2f7",
    "#bb9af7",
    "#7dcfff",
    "#c0caf5",
  ]),
  dracula: palette("#282a36", "#f8f8f2", "#f8f8f2", "#44475a", [
    "#21222c",
    "#ff5555",
    "#50fa7b",
    "#f1fa8c",
    "#bd93f9",
    "#ff79c6",
    "#8be9fd",
    "#f8f8f2",
    "#6272a4",
    "#ff6e6e",
    "#69ff94",
    "#ffffa5",
    "#d6acff",
    "#ff92df",
    "#a4ffff",
    "#ffffff",
  ]),
  "github-light": palette("#ffffff", "#1f2328", "#0969da", "#b6e3ff", [
    "#24292f",
    "#cf222e",
    "#116329",
    "#4d2d00",
    "#0969da",
    "#8250df",
    "#1b7c83",
    "#6e7781",
    "#57606a",
    "#a40e26",
    "#1a7f37",
    "#633c01",
    "#218bff",
    "#a475f9",
    "#3192aa",
    "#8c959f",
  ]),
};
/** xterm theme from the colours of a Ghostty theme (palette.N, background, cursor-color…), as an earlier version kept them. */
function ghosttyPalette(c) {
  const base = ANSI[isDark() ? "dark" : "light"];
  const order = Object.keys(base);
  const bg = c.background || "#1e1e2e";
  return palette(
    bg,
    c.foreground || "#e0e0e0",
    c["cursor-color"] || c.foreground || "#e0e0e0",
    c["selection-background"] || mix(c.foreground || "#e0e0e0", bg, 0.25),
    order.map((k, i) => c[`palette.${i}`] || base[k]),
  );
}
/** The scheme picked in Settings → Terminal, then the user's own colours and opacity on top. */
function termTheme() {
  const p = state.prefs;
  const th = { ...baseTermTheme() };
  if (p.termBg) th.background = p.termBg;
  if (p.termFg) th.foreground = p.termFg;
  if (p.termCursorColor) th.cursor = p.termCursorColor;
  th.cursorAccent = th.background;
  return th;
}
/** The background with the opacity of Settings → Terminal (the window shows through it). */
function termSurface(th) {
  const a = Math.min(100, Math.max(0, Number(state.prefs.termOpacity) || 100)) / 100;
  if (a >= 1) return th.background;
  const [r, g, b] = rgbOf(th.background);
  return `rgba(${r}, ${g}, ${b}, ${a})`;
}
function baseTermTheme() {
  const p = state.prefs;
  if (p.termTheme?.startsWith("ghostty:") && p.termColors) return ghosttyPalette(p.termColors);
  const fixed = TERM_THEMES[p.termTheme];
  if (fixed) return fixed;
  const v = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
  const bg = v("--term-bg");
  return {
    ...ANSI[isDark() ? "dark" : "light"],
    background: bg,
    foreground: v("--term-fg"),
    cursor: v("--term-fg"), // as in Ghostty; Settings → Terminal → Your colours can change it
    cursorAccent: bg,
    selectionBackground: mix(v("--accent"), bg, 0.35),
  };
}
/** xterm options from Settings → Terminal. */
function termOptions() {
  const p = state.prefs;
  const mono = getComputedStyle(document.documentElement).getPropertyValue("--f-mono");
  const font = (p.termFont || "").trim().replace(/["']/g, "");
  return {
    fontFamily: font ? `"${font}", ${mono}` : mono,
    fontSize: Number(p.fontSize) || 13,
    lineHeight: Number(p.termLineHeight) || 1.15,
    cursorStyle: p.termCursor || "bar",
    cursorBlink: p.termBlink !== false,
    // See-through: only the box behind the terminal paints the translucent surface. Painted by
    // xterm too (scroll area, then the GPU canvas over the cells), it stacks up over the grid
    // and leaves a lighter strip at the right and bottom margins, outside the cells.
    theme: { ...termTheme(), background: translucent() ? "rgba(0, 0, 0, 0)" : termSurface(termTheme()) },
    // Contrast is computed against the cell background, unknown when it is see-through.
    minimumContrastRatio: translucent() ? 1 : 3,
  };
}
const translucent = () => Number(state.prefs.termOpacity || 100) < 100;
/** GPU rendering (crisp text, joined box-drawing characters), on or off for `term`.
 * Off when the terminal is see-through: in WebKitGTK the GPU canvas replaces what is under it
 * instead of blending over it, so its clear cells punched holes in the translucent surface and
 * 90 % opacity looked nearly transparent. The DOM renderer blends like the rest of the page. */
/** WebKit keeps about 16 WebGL contexts and silently drops the oldest beyond: only the terminals
 * shown last keep one, the others draw with the DOM renderer until shown again. */
const GL_MAX = 6;
const glTerms = []; // terminals holding a WebGL context, the most recently shown last
const forgetGl = (term) => glTerms.includes(term) && glTerms.splice(glTerms.indexOf(term), 1);
function setGpu(term, on) {
  if (!on) {
    try {
      term._gl?.dispose();
    } catch {
      /* its terminal is already gone */
    }
    term._gl = null;
    forgetGl(term);
    return;
  }
  forgetGl(term);
  glTerms.push(term);
  while (glTerms.length > GL_MAX) setGpu(glTerms[0], false);
  // Attached again when shown, after a context loss too (it used to stay on the DOM renderer).
  if (term._gl) return;
  try {
    const gl = new WebglAddon.WebglAddon();
    gl.onContextLoss(() => {
      gl.dispose();
      if (term._gl === gl) term._gl = null;
    });
    term.loadAddon(gl);
    term._gl = gl;
  } catch {
    /* no WebGL: the DOM renderer stays */
  }
}
function applyTerminalPrefs() {
  const opts = termOptions();
  const root = document.documentElement.style;
  root.setProperty("--term-pad", `${Number(state.prefs.termPadding) || 8}px`);
  root.setProperty("--term-surface", termSurface(termTheme()));
  root.setProperty("--term-text", opts.theme.foreground);
  // Below 100 % the page itself is see-through around the terminal (the window is transparent).
  document.documentElement.classList.toggle("translucent", translucent());
  const apply = () => {
    const all = [...state.terms.values()];
    if (setup.term) all.push({ term: setup.term.term, fit: setup.term.fit, el: {} });
    all.forEach((x) => {
      if (x.term.element) setGpu(x.term, !translucent());
      for (const [k, v] of Object.entries(opts)) if (x.term.options[k] !== v) x.term.options[k] = v;
      if (!x.el.hidden) x.fit.fit();
    });
  };
  // A font is measured once loaded: wait for it, or the cells would be sized on the fallback.
  const font = (state.prefs.termFont || "").trim();
  if (font) document.fonts.load(`${opts.fontSize}px "${font}"`).then(apply, apply);
  else apply();
}
/** Settings → Chat: how the answers read. */
const CHAT_FONTS = { serif: 'Georgia, "Noto Serif", "DejaVu Serif", serif', mono: "var(--f-mono)" };
function applyChatPrefs() {
  const p = state.prefs;
  const root = document.documentElement.style;
  root.setProperty("--cv-font", CHAT_FONTS[p.chatFont] || "var(--f-ui)");
  root.setProperty("--cv-size", `${Number(p.chatSize) || 14.5}px`);
  root.setProperty("--cv-line", String(Number(p.chatLine) || 1.6));
  root.setProperty("--cv-width", p.chatWidth === "full" ? "100%" : `${Number(p.chatWidth) || 760}px`);
}
function applyTheme() {
  applyChatPrefs();
  const t = state.prefs.theme;
  if (t === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
  applyTerminalPrefs();
  $$("#prefTheme button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === t));
  $$("#prefLang button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === state.prefs.lang));
  document.body.classList.toggle("condensed", state.prefs.density === "condensed");
  $$("#prefDensity button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === state.prefs.density));
  $$("#prefStart button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === state.prefs.startOn));
  $$("#prefLabel button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === state.prefs.label));
  $$("#prefOpenAs button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === state.prefs.openAs));
  document.body.classList.toggle("open-tabs", state.prefs.openAs === "tabs");
  $$("#termCursor button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === state.prefs.termCursor));
  syncTermThemeSelect();
  const th = termTheme();
  $$("[data-tcolor]").forEach((i) => {
    const key = i.dataset.tcolor;
    i.value = hex(rgbOf(state.prefs[key] || { termBg: th.background, termFg: th.foreground }[key] || th.cursor));
    i.closest(".swatch").classList.toggle("set", !!state.prefs[key]);
  });
  $("#termOpacity").value = state.prefs.termOpacity || "100";
  const delay = state.prefs.sidePeekDelay ?? PREF_DEFAULTS.sidePeekDelay;
  $("#sidePeekDelay").value = delay;
  $("#sidePeekDelay").disabled = !state.prefs.sidePeekHover;
  $("#sidePeekDelayVal").textContent = `${(delay / 1000).toFixed(2)} s`;
  $("#termOpacityVal").textContent = `${state.prefs.termOpacity || 100} %`;
  $("#termBlink").checked = state.prefs.termBlink !== false;
  $$("#prefAgents [data-agent]").forEach((c) => {
    const missing = !!state.installedAgents && !state.installedAgents.includes(c.dataset.agent);
    c.checked = !missing && (state.prefs.agents || {})[c.dataset.agent] !== false;
    c.disabled = missing;
    c.parentElement.title = missing ? T("ui.agent_missing") : "";
    c.parentElement.classList.toggle("missing", missing);
  });
  applyBrand();
  $("#prefFeeder").checked = !!state.prefs.feeder;
  $("#prefDemo").checked = !!state.prefs.demo;
  $("#demoVoiceField").hidden = !state.prefs.demo;
  document.body.classList.toggle("voice-on", !!state.prefs.voice);
  $$(".voice-set").forEach((e) => (e.hidden = !state.prefs.voice));
  $("#prefDocs").checked = $("#setupDocs").checked = !!state.prefs.docs;
  mdTheme();
}
darkQuery.addEventListener("change", () => state.prefs.theme === "system" && applyTheme());

// ------------------------------------------------------------------ sidebar data
async function loadPage(reset) {
  // A reload asked while one runs (a search typed during a refresh) is done right after it,
  // with the latest query, instead of being dropped until the next refresh.
  if (state.loading) {
    if (reset) state.reloadWanted = true;
    return;
  }
  if (!reset && state.total && state.sessions.length >= state.total) return;
  state.loading = true;
  try {
    const offset = reset ? 0 : state.sessions.length;
    const page = state.query
      ? await searchPage()
      : PROJECT
        ? await projectPage()
        : await call("list_sessions", { offset, limit: pageSize(), query: null });
    state.sessions = reset ? page.items : state.sessions.concat(page.items);
    state.total = page.total;
    state.loaded = true;
    state.listFailed = 0;
    renderList();
  } catch (e) {
    noteListFailure();
    throw e;
  } finally {
    state.loading = false;
    replayWantedReload();
  }
}
function replayWantedReload() {
  if (!state.reloadWanted) return;
  state.reloadWanted = false;
  loadPage(true).catch(() => {});
}

/** `s` as the search compares it, like the backend (search.rs): no case, no accents. */
const foldText = (s) =>
  (s || "")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/œ/g, "oe")
    .replace(/æ/g, "ae")
    .replace(/[‘’]/g, "'");
const searchWords = (s) => foldText(s).split(/\s+/).filter(Boolean);

/** Search: titles and folders (all sessions are cached server-side, so this is cheap) plus the
 * content of the conversations; those found by their content carry the snippet that matched.
 * Every word is wanted, in any order. */
async function searchPage() {
  const words = searchWords(state.query);
  const [all, hits] = await Promise.all([
    invoke("list_sessions", { offset: 0, limit: 100000, query: null, under: PROJECT || null }),
    invoke("search_sessions", { query: state.query, limit: 1000 }).catch(() => []),
  ]);
  const byId = new Map(hits.map((h) => [h.id, h]));
  const named = (x) => {
    const name = foldText(`${x.title}\n${x.cwd || ""}`);
    return words.every((w) => name.includes(w));
  };
  const items = all.items
    .filter((x) => byId.has(x.id) || named(x))
    .map((x) => ({ ...x, snippet: byId.get(x.id)?.snippet }));
  return { items, total: items.length };
}

/** A project window's conversations: all of them, as the folder they work in is not paged. */
async function projectPage() {
  return invoke("list_sessions", { offset: 0, limit: 100000, query: null, under: PROJECT });
}

/** A failed read of the conversations: the next refresh retries, and from the second one in a
 * row the list says so instead of looking empty. */
function noteListFailure() {
  state.listFailed = (state.listFailed || 0) + 1;
  if (state.listFailed === 2) renderList();
}

/** Reload what is already shown, to pick up new or renamed sessions. */
async function refresh() {
  if (state.loading || document.hidden || state.renaming) return;
  state.loading = true;
  try {
    const page = state.query
      ? await searchPage()
      : PROJECT
        ? await projectPage()
        : await invoke("list_sessions", { offset: 0, limit: Math.max(pageSize(), state.sessions.length), query: null });
    // Nothing changed since the last look (the common case): keep the list as it is.
    const sig = page.total + "|" + page.items.map((x) => `${x.id}:${x.mtime}:${x.title}`).join(",");
    const pending = state.pendingNew.length;
    const prevSig = state.listSig;
    state.listSig = sig;
    state.sessions = page.items;
    state.total = page.total;
    for (const s of page.items) if (state.terms.has(s.id)) state.tabSessions.set(s.id, s);
    const curBefore = state.current?.key;
    adoptNewSessions();
    const moved = adoptClearedSessions();
    // A conversation adopted (or given up on) changes the tabs and titles: redraw.
    const same = sig === prevSig && pending === state.pendingNew.length && !moved;
    syncCurrentTitle();
    const recovered = state.listFailed > 0;
    state.loaded = true;
    state.listFailed = 0;
    if (!same || recovered) {
      if (state.current && state.current.key !== curBefore) revealInList(state.current);
      else renderList();
    }
    requestGitInfo(true);
    refreshLiveCwd();
  } catch {
    noteListFailure();
  } finally {
    state.loading = false;
    replayWantedReload();
  }
}

// ------------------------------------------------------------------ sidebar rendering
const AGENTS = ["claude", "copilot", "agy", "opencode"];
const AGENT_LABEL = { claude: "Claude Code", copilot: "Copilot", agy: "Antigravity", opencode: "OpenCode" };
/** odev ai --cli name for an agent id (OpenCode is registered as opencode-cli in odev). */
const cliFlag = (agent) => (agent === "opencode" ? "opencode-cli" : agent);
/** The AIs to offer: installed (unknown until checked: all) and ticked in Settings → Conversations. */
const usableAgents = () =>
  AGENTS.filter(
    (a) => (state.prefs.agents || {})[a] !== false && (!state.installedAgents || state.installedAgents.includes(a)),
  );
/** The AI a project's new conversations start with: the most specific folder's, if any. */
function agentFor(cwd, except) {
  const match = Object.entries(state.prefs.projectAgent || {})
    .filter(([f, a]) => a && f !== except && cwd && (cwd === f || cwd.startsWith(`${f}/`)))
    .sort((a, b) => b[0].length - a[0].length)[0];
  return match?.[1] || profileForCwd(cwd)?.agent || "";
}
/** Yolo by default for a folder: its own (or a parent's) choice, else its space's. Only when the
 * command line authorized yolo (odesk --yolo on): the app itself never can. */
function yoloFor(cwd, except) {
  if (!state.yoloOk || !cwd) return false;
  const match = Object.entries(state.prefs.projectYolo || {})
    .filter(([f]) => f !== except && (cwd === f || cwd.startsWith(`${f}/`)))
    .sort((a, b) => b[0].length - a[0].length)[0];
  return match ? !!match[1] : !!profileForCwd(cwd)?.yolo;
}
/**
 * Read again whether the command line authorized yolo: `odesk --yolo on|off` while the app runs
 * then shows in the next New conversation or Settings, without a restart. Never written here.
 */
async function refreshYoloOk() {
  const was = state.yoloOk;
  state.yoloOk = !!(await invoke("yolo_authorized").catch(() => was));
  return state.yoloOk !== was;
}
/** The same for the browser button for Odoo tasks (`odesk --bookmarklet on|off`). */
async function refreshBookmarkletOk() {
  const was = state.bookmarkletOk;
  state.bookmarkletOk = !!(await invoke("bookmarklet_authorized").catch(() => was));
  return state.bookmarkletOk !== was;
}
const isClaude = (s) => !s?.agent || s.agent === "claude";
const byTitle = (a, b) => a.title.localeCompare(b.title, "fr", { sensitivity: "base" });

/** Groups to display: [{ key, label, tip, cls, items }], following the preferences. */
function groups() {
  const { sort, pinned } = state.prefs;
  const cmp = sort === "title" ? byTitle : sort === "old" ? (a, b) => a.mtime - b.mtime : (a, b) => b.mtime - a.mtime;
  const shown = state.prefs.agents || {};
  const activeProfile = activeProfileObj();
  const activeOnly = !!state.prefs.activeOnly;
  const items = state.sessions
    .filter(
      (s) =>
        shown[s.agent || "claude"] !== false &&
        sessionMatchesProfile(s, activeProfile) &&
        (!activeOnly || state.terms.has(s.id)),
    )
    .sort(cmp);
  const out = [];
  if (state.tasks.length)
    out.push({ key: "tasks", label: T("group.tasks"), cls: "tasks", items: state.tasks, task: true });
  // Running conversations first, then the pinned ones: each conversation shows once.
  // With tabs, running conversations are in the tab bar: the list keeps them in their place.
  // "Only active" is a list of running conversations already: the same one, with tabs or without.
  const isLive = (s) => state.prefs.openAs !== "tabs" && !activeOnly && !!state.terms.get(s.id)?.alive;
  const live = items.filter(isLive);
  activeSection(out, live);
  const pins = items.filter((s) => pinned.includes(s.id) && !isLive(s));
  // Pinned conversations and folders are copied to Pinned, at the top: they stay in their place too.
  const rest = items.filter((s) => !isLive(s));
  // One header over everything that is not running: folded, only the Active ones stay.
  const others = items.length - live.length;
  if (live.length && others)
    out.push({ key: "main", label: T("group.main"), cls: "main", main: true, items: { length: others } });
  pinnedSection(out, pins, rest);
  // Spaces set (Settings → Spaces): they are the sections, each grouped by Group by inside. A
  // conversation is in the space of its folder.
  if (state.profiles.length) profileSections(out, rest, activeProfile);
  else subGroups(out, rest, "");
  return out;
}
/** Active, at the top: the running conversations, grouped as the rest of the list so that each is
 * seen in its folder. Folders take their space's colour, without a header for the space. */
function activeSection(out, live) {
  if (!live.length) return;
  const count = { length: live.length };
  out.push({ key: "active", label: T("group.active"), cls: "active", icon: "play", parent: true, items: count });
  const from = out.length;
  subGroups(out, live, "active:");
  for (const g of out.slice(from)) {
    g.under = "active";
    // Folded apart from the same folder further down the list.
    if (g.folder !== undefined) Object.assign(g, { key: `active:${g.key}`, color: profileForCwd(g.folder)?.accent });
  }
}
/** Pinned, at the top: the pinned conversations, then each pinned folder that has some. */
function pinnedSection(out, pins, rest) {
  const pinnedFolders = (state.prefs.pinnedFolders || []).filter((f) => rest.some((s) => s.cwd === f));
  if (!pins.length && !pinnedFolders.length) return;
  out.push({ key: "pinned", label: T("group.pinned"), cls: "pinned", icon: "pin", items: pins });
  for (const f of pinnedFolders)
    out.push({
      key: `pinned:folder:${f}`,
      folder: f,
      under: "pinned",
      label: baseName(f),
      tip: shortPath(f),
      cls: "folder",
      items: rest.filter((s) => s.cwd === f),
    });
}
/**
 * With spaces, the list's sections: one per space in the order of Settings → Spaces, then the
 * conversations of no space, each in its space's colour; empty ones are left out. A space picked
 * in the switcher shows its conversations alone, without a header repeating it.
 */
function profileSections(out, rest, active) {
  const tint = (from, color) => color && out.slice(from).forEach((entry) => (entry.color = color));
  if (active) {
    const from = out.length;
    subGroups(out, rest, "");
    tint(from, active.accent);
    return;
  }
  const byId = new Map();
  for (const s of rest) {
    const id = sessionProfileId(s);
    if (!byId.has(id)) byId.set(id, []);
    byId.get(id).push(s);
  }
  for (const profile of [...state.profiles, null]) {
    const id = profile?.id || "";
    const mine = byId.get(id);
    if (!mine?.length) continue;
    const from = out.length;
    out.push({
      key: `profile:${id}`,
      space: true,
      profile,
      label: profile ? profile.name : T("profiles.none"),
      cls: "space",
      items: { length: mine.length },
    });
    subGroups(out, mine, `profile:${id}:`);
    tint(from, profile?.accent);
  }
}
/** Right-click on a space's section: show it alone, open it in a window, or edit the spaces. */
function openProfileSectionMenu(profile, x, y) {
  showMenu(
    [
      profile && [T("profiles.only", { name: profile.name }), "", () => setActiveProfile(profile.id), "eye"],
      profile && [T("profiles.open_window"), "", () => openProfileWindow(profile.id, profile.name), "window"],
      "-",
      [T("profiles.edit"), "", () => openTab("profiles"), "sliders"],
    ],
    null,
    x,
    y,
  );
}
/** Settings' Group by (folder, date, agent, none), inside one group; `prefix` keeps the folded
 * state of each group's date / agent headers apart (folders keep theirs: one folder, one place). */
function subGroups(out, rest, prefix) {
  const { sort } = state.prefs;
  const group = groupBy();
  if (group === "none") {
    out.push({ key: `${prefix}all`, label: null, items: rest });
    return;
  }
  const map = new Map();
  for (const s of rest) {
    const k =
      group === "folder"
        ? isStandaloneCwd(s.cwd)
          ? ""
          : s.cwd || ""
        : group === "agent"
          ? s.agent || "claude"
          : bucket(s.mtime);
    if (!map.has(k)) map.set(k, []);
    map.get(k).push(s);
  }
  const keys = [...map.keys()];
  if (group === "agent") keys.sort((a, b) => AGENTS.indexOf(a) - AGENTS.indexOf(b));
  if (group === "date") {
    keys.sort((a, b) => BUCKETS.indexOf(a) - BUCKETS.indexOf(b));
    if (sort === "old") keys.reverse();
  } else if (sort === "title") {
    keys.sort((a, b) => baseName(a).localeCompare(baseName(b), "fr", { sensitivity: "base" }));
  } // folders otherwise keep the order of their first session
  // Same folder name twice (odev's worktrees 19.0/odoo, 20.0/odoo): show its parent too.
  const names = keys.map((k) => baseName(k));
  const twoLevels = (k) => k.split("/").filter(Boolean).slice(-2).join("/");
  const folderLabel = (k, i) => (names.indexOf(names[i]) !== names.lastIndexOf(names[i]) ? twoLevels(k) : names[i]);
  for (const [i, k] of keys.entries()) {
    out.push(
      group === "folder"
        ? {
            key: `folder:${k}`,
            folder: k,
            label: k ? folderLabel(k, i) : T("group.no_folder"),
            tip: shortPath(k),
            cls: "folder",
            items: map.get(k),
          }
        : group === "agent"
          ? { key: `${prefix}agent:${k}`, label: AGENT_LABEL[k] || k, cls: "agent", items: map.get(k) }
          : { key: `${prefix}date:${k}`, label: T(`bucket.${k}`), items: map.get(k) },
    );
  }
}

/** Folder group header: git badge, "new conversation here" and pin buttons. */
function appendFolderButtons(h, folder) {
  h.append(gitBadge(folder));
  // New conversation in this folder: the wizard opens with it chosen.
  const add = el("button", "gpin gnew");
  add.append(svgIcon("plus"));
  add.title = T("folder.new_here");
  add.setAttribute("aria-label", add.title);
  add.onclick = (e) => {
    e.stopPropagation();
    openWizard(folder);
  };
  h.append(add);
  for (const [icon, title, fn] of [
    ["terminal", T("folder.terminal"), () => openTerminalIn(folder)],
    ["folder", T("reveal.folder"), () => openFolder(folder)],
  ]) {
    const b = el("button", "gpin");
    b.append(svgIcon(icon));
    b.title = title;
    b.setAttribute("aria-label", title);
    b.onclick = (e) => {
      e.stopPropagation();
      fn();
    };
    h.append(b);
  }
  const pinnedF = (state.prefs.pinnedFolders || []).includes(folder);
  if (pinnedF) h.classList.add("pinned-folder");
  const pin = el("button", `gpin${pinnedF ? " on" : ""}`);
  pin.append(svgIcon("pin"));
  pin.title = pinnedF ? T("folder.unpin") : T("folder.pin");
  pin.setAttribute("aria-label", pin.title);
  pin.onclick = (e) => {
    e.stopPropagation();
    togglePinFolder(folder);
  };
  h.append(pin);
}

/** Back to the first page of group `g` (and of the groups inside it, for a space or the main one). */
function forgetShown(g) {
  if (g.main) return groupShown.clear();
  groupShown.delete(g.key);
  if (g.parent) for (const k of [...groupShown.keys()]) if (k.startsWith(`${g.key}:`)) groupShown.delete(k);
  if (!g.space) return;
  // Its folders, dates or agents: the groups that follow it, up to the next space.
  const all = groups();
  for (const x of all.slice(all.findIndex((x) => x.key === g.key) + 1)) {
    if (x.space) break;
    groupShown.delete(x.key);
  }
}

/** Header row of a group: chevron, label, count, actions, collapse toggle. */
function groupHeader(g, closed) {
  const h = el("li", `group ${g.cls || ""}${closed ? " closed" : ""}`);
  if (g.color) {
    h.style.setProperty("--grp", g.color);
    h.classList.add("tinted");
  }
  h.tabIndex = 0;
  h.setAttribute("aria-expanded", !closed);
  h.append(el("span", "chev", "▾"));
  if (g.icon) h.append(icon(g.icon, "gi"));
  h.append(el("span", "gl", g.label));
  h.append(el("span", "gc", String(g.items.length)));
  if (g.tip) h.title = g.tip;
  if (g.folder) appendFolderButtons(h, g.folder);
  const toggle = () => {
    // Folded, a group starts again from its first page when reopened.
    if (!closed) forgetShown(g);
    state.prefs.collapsed[g.key] = !closed;
    if (closed) delete state.prefs.collapsed[g.key];
    if (closed && g.space) foldOtherSpaces(g.key);
    savePrefs();
    renderList();
  };
  h.onclick = toggle;
  h.onkeydown = (e) => (e.key === "Enter" || e.key === " ") && (e.preventDefault(), toggle());
  if (g.folder)
    h.oncontextmenu = (e) => {
      e.preventDefault();
      openFolderMenu(g.folder, e.clientX, e.clientY);
    };
  if (g.key.startsWith("profile:"))
    h.oncontextmenu = (e) => {
      e.preventDefault();
      openProfileSectionMenu(g.profile, e.clientX, e.clientY);
    };
  return h;
}

/** The conversations (or tasks) of an open group, paged lazily. */
function appendGroupRows(ul, g, showPath) {
  // Lazy rendering: a folder can hold hundreds of conversations. The open one always shows.
  let limit = Math.max(groupShown.get(g.key) || GROUP_PAGE, GROUP_PAGE);
  if (!g.task) {
    const at = g.items.findIndex((x) => x.id === state.current?.key);
    if (at >= limit) limit = at + 1;
  }
  const shown = g.task ? g.items : g.items.slice(0, limit);
  for (const s of shown) ul.append(g.task ? renderTask(s) : renderConv(s, showPath));
  if (shown.length < g.items.length) ul.append(moreRow(g.key, limit, g.items.length - shown.length));
}

function listFooter() {
  const l = el("li", "loader");
  const activeProfile = activeProfileObj();
  if (state.listFailed >= 2) {
    l.textContent = T("list.failed");
    l.classList.add("failed");
    l.onclick = () => loadPage(true).catch(() => {});
  } else if (!state.loaded) {
    l.textContent = T("list.loading");
  } else if (state.prefs.activeOnly) {
    const count = state.sessions.filter((s) => sessionMatchesProfile(s, activeProfile) && state.terms.has(s.id)).length;
    l.textContent = count ? tn("list.count", count) : T("list.active_empty");
  } else if (activeProfile) {
    const count = state.sessions.filter((s) => sessionMatchesProfile(s, activeProfile)).length;
    l.textContent = count ? tn("list.count", count) : T("list.profile_empty", { name: activeProfile.name });
  } else {
    l.textContent =
      state.sessions.length < state.total
        ? T("list.more", { n: state.sessions.length, total: state.total })
        : tn("list.count", state.total);
  }
  return l;
}

function renderList() {
  rememberOpenSet();
  const ul = $("#convs");
  const scroll = ul.scrollTop;
  moreObserver.disconnect();
  ul.innerHTML = "";
  // Under a folder's header a row does not repeat it; pinned one by one, conversations have none.
  const showPath = (g) => state.prefs.path !== "hide" && (groupBy() !== "folder" || g.key === "pinned");
  let mainClosed = false;
  let spaceClosed = false;
  for (const g of groups()) {
    if (mainClosed || (g.under && state.prefs.collapsed[g.under])) continue;
    if (g.space) spaceClosed = false;
    else if (spaceClosed && !g.under) continue;
    const closed = !!state.prefs.collapsed[g.key];
    if (g.main) mainClosed = closed;
    if (g.space) spaceClosed = closed;
    if (g.label !== null) ul.append(groupHeader(g, closed));
    if (closed || g.main || g.space || g.parent) continue;
    appendGroupRows(ul, g, showPath(g));
  }
  // Scrolling loads more only at the very end of the list: a "N more" with other groups after
  // it loaded itself as it went by, so the next group could not be reached before the whole of
  // this one was shown (hundreds of rows, kept until the app restarts). Those are clicked.
  const last = ul.lastElementChild;
  if (last?.classList.contains("more")) requestAnimationFrame(() => last.isConnected && moreObserver.observe(last));
  // With spaces, each header gives its own count and the last one belongs at the very bottom: the
  // list's total, once all is there, would sit under it.
  const spaces = ul.querySelector(".group.space");
  if (!spaces || state.listFailed >= 2 || !state.loaded || state.sessions.length < state.total) ul.append(listFooter());
  stickSpaces(ul);
  ul.scrollTop = scroll;
  renderTabs();
  updateStatusbar();
  requestGitInfo();
}

/**
 * Space headers stay in sight, folded ones too: those above the space being read hold at the top
 * of the list, those after it at the bottom, so only that space scrolls between them. Hidden (list
 * closed), nothing has a height yet: the list's resize does it again once shown.
 */
function stickSpaces(ul) {
  const heads = [...ul.querySelectorAll(".group.space")];
  // No margin above the first header or under the last: held 6 px apart from where they sit at
  // the ends of the list, they moved by that much as the list started to scroll.
  ul.classList.toggle("spaced", heads.length > 0);
  const heights = heads.map((h) => h.offsetHeight);
  let below = heights.reduce((a, b) => a + b, 0);
  if (!below) return;
  // Held at the list's padding edge, the headers left a strip where the rows showed through:
  // they hold at its very edge instead.
  const { paddingTop, paddingBottom } = getComputedStyle(ul);
  const [padTop, padBottom] = [parseFloat(paddingTop) || 0, parseFloat(paddingBottom) || 0];
  let above = 0;
  let pad = [0, 0];
  heads.forEach((h, i) => {
    below -= heights[i];
    h.style.top = `${above - padTop}px`;
    h.style.bottom = `${below - padBottom}px`;
    above += heights[i];
    // A conversation brought into view lands clear of the headers around its space.
    if (!h.classList.contains("closed") && !pad[0]) pad = [above, below];
  });
  ul.style.scrollPaddingTop = `${pad[0]}px`;
  ul.style.scrollPaddingBottom = `${pad[1]}px`;
}
new ResizeObserver(() => stickSpaces($("#convs"))).observe($("#convs"));
/** "N more" at the end of a group: loads the next ones when scrolled into view, or on click. */
const moreObserver = new IntersectionObserver(
  (entries) => entries.forEach((e) => e.isIntersecting && e.target.click()),
  { root: document.querySelector("#convs"), rootMargin: "120px" },
);
function moreRow(key, limit, rest) {
  const li = el("li", "loader more", T("list.group_more", { n: Math.min(rest, GROUP_PAGE * 2), total: rest }));
  li.tabIndex = 0;
  let done = false;
  li.onclick = () => {
    if (done) return;
    done = true;
    moreObserver.unobserve(li);
    groupShown.set(key, limit + GROUP_PAGE * 2);
    renderList();
  };
  li.onkeydown = (e) => e.key === "Enter" && li.click();
  return li;
}

/** The dot of an open conversation: green at work, orange when it waits for you or is done and not read,
 * grey when it is only open. */
function liveLook(key) {
  const group = convGroup(key, state.terms.get(key) || {});
  return { work: "", ask: "waiting", done: "waiting" }[group] ?? "idle";
}
function fillLiveDot(dot) {
  const key = dot.dataset.live;
  const t = state.terms.get(key) || {};
  const words = { work: "conv.working", ask: "conv.waiting", done: "run.convs_done" };
  const look = `live-dot ${liveLook(key)}`.trim();
  const title = [T(words[convGroup(key, t)] || "conv.open"), helpersText(t)].filter(Boolean).join(" · ");
  if (dot.className !== look) dot.className = look;
  if (dot.title !== title) dot.title = title;
}
/** A row's title: the AI's icon (breathing while it works), then the title or the folder. */
function convTitle(s, live) {
  const t = el("span", "t");
  const agent = s.agent || "claude";
  const ag = icon(agent in ICONS ? agent : "claude", `ag a-${agent}`);
  ag.title = AGENT_LABEL[agent] || agent;
  ag.setAttribute("aria-label", ag.title);
  if (live) {
    const dot = el("span");
    dot.dataset.live = s.id;
    fillLiveDot(dot);
    ag.append(dot);
  }
  const byFolder = state.prefs.label === "folder" && s.cwd;
  t.append(ag, byFolder ? baseName(s.cwd) : s.title);
  if (s.custom_title) t.append(el("span", "custom", "✎"));
  return t;
}
/** A row's second line: its folder, or its title when the row is named by its folder. */
function convPath(s, showPath) {
  const p = el("span", "p");
  if (!showPath) return p;
  // Named by its folder: the title goes underneath instead.
  if (state.prefs.label === "folder" && s.cwd) {
    p.textContent = s.title;
    return p;
  }
  // The LRM keeps "~/a/b" in order inside the right-to-left box that cuts paths from the start.
  if (isStandaloneCwd(s.cwd)) return p;
  p.textContent = state.prefs.path === "full" ? `‎${shortPath(s.cwd)}‎` : baseName(s.cwd);
  p.classList.toggle("full", state.prefs.path === "full");
  return p;
}
// ------------------------------------------------------------------ where a conversation was left
/** What the backend found for each conversation: { mtime, value }, read again once it changed. */
const recaps = new Map();
/** The recaps closed by hand in the bar, by conversation and time. */
const recapsClosed = new Set();
const recapId = (s, r) => `${s.id} ${r.at}`;
const knownRecap = (s) => (recaps.get(s.id)?.mtime === s.mtime ? recaps.get(s.id) : null);
async function recapOf(s) {
  const known = knownRecap(s);
  if (known) return known.value;
  const value = await invoke("session_recap", { agent: s.agent || "claude", id: s.id }).catch(() => null);
  recaps.set(s.id, { mtime: s.mtime, value });
  return value;
}
/** "Where you left off · 2 h ago", or "Last answer" when the AI wrote no recap. */
function recapLabel(s, r) {
  const at = Date.parse(r.at) / 1000 || s.mtime;
  return `${T(r.kind === "recap" ? "recap.left_off" : "recap.last_answer")}${at ? ` · ${rel(at)}` : ""}`;
}
/** Adds to the tooltip of a row or a tab where its conversation was left, read when the pointer
 * comes: a greyed tab says it without being started. */
function addRecapTip(node, s) {
  const tip = node.title;
  const show = () => {
    const r = knownRecap(s)?.value;
    if (r) node.title = `${tip}\n\n${recapLabel(s, r)}\n${r.text}`;
  };
  show();
  node.addEventListener("pointerenter", () => recapOf(s).then(show));
}
/** Above the open conversation, the AI's recap, until something new is said. The last answer is
 * not repeated there: it is on screen. */
async function syncRecapBar() {
  const key = state.current?.key;
  const s = key && !wiz.active ? sessionOf(key) : null;
  const r = s && (await recapOf(s));
  if (state.current?.key !== key) return;
  const box = $("#recapBar");
  box.hidden = !s || wiz.active || r?.kind !== "recap" || recapsClosed.has(recapId(s, r));
  if (box.hidden) return box.replaceChildren();
  const text = el("p");
  text.append(el("b", "", recapLabel(s, r)), ` — ${r.text}`);
  const x = el("button", "", "✕");
  x.type = "button";
  x.title = T("recap.close");
  x.setAttribute("aria-label", T("recap.close"));
  x.onclick = () => {
    recapsClosed.add(recapId(s, r));
    void syncRecapBar();
  };
  box.replaceChildren(text, x);
}
function renderConv(s, showPath) {
  const li = el("li", "conv");
  li.role = "option";
  li.tabIndex = 0;
  li.dataset.id = s.id;
  li.setAttribute("aria-selected", state.current?.key === s.id);
  const live = state.terms.get(s.id)?.alive;

  if (state.renaming === s.id) {
    const input = el("input", "edit");
    input.value = s.custom_title || s.title;
    input.placeholder = s.ai_title
      ? T("conv.rename_placeholder_ai", { title: s.ai_title })
      : T("conv.rename_placeholder");
    input.setAttribute("aria-label", T("conv.new_title"));
    input.onkeydown = (e) => {
      if (e.key === "Enter") commitRename(s, input.value);
      if (e.key === "Escape") {
        state.renaming = null;
        renderList();
      }
      e.stopPropagation();
    };
    input.onblur = () => state.renaming === s.id && commitRename(s, input.value);
    input.onclick = (e) => e.stopPropagation();
    li.append(input);
    requestAnimationFrame(() => {
      input.focus();
      input.select();
    });
  } else li.append(convTitle(s, live));
  const m = el("span", "m");
  const when = el("span", "when", s.mtime ? rel(s.mtime) : "");
  const p = convPath(s, showPath);
  if (s.snippet && state.query) li.append(el("span", "snip", s.snippet));
  m.append(when, p);
  // Grouped by folder, the folder's state is on the group header; a row then shows only the
  // branch the conversation worked on (and its pull request), not where the folder is now.
  if (gitCwd(s) && (groupBy() !== "folder" || s.git_branch)) m.append(gitBadge(gitCwd(s), s.id, s.git_branch));
  li.append(m);

  if (live) {
    const quit = icon("power", "quit");
    quit.role = "button";
    quit.tabIndex = 0;
    quit.title = T("head.stop_tip");
    quit.setAttribute("aria-label", T("conv.stop"));
    quit.onclick = (e) => {
      e.stopPropagation();
      closeTabKey(s.id);
    };
    li.append(quit);
    li.classList.add("has-quit");
  }
  const more = el("button", "more", "⋯");
  more.title = T("conv.actions");
  more.setAttribute("aria-label", T("conv.actions"));
  more.setAttribute("aria-haspopup", "menu");
  more.onclick = (e) => {
    e.stopPropagation();
    openConvMenu(s, more);
  };
  li.append(more);
  li.oncontextmenu = (e) => {
    e.preventDefault();
    openConvMenu(s, null, e.clientX, e.clientY);
  };

  li.title = `${s.title}${s.custom_title && s.ai_title ? `\n${T("conv.claude_title", { title: s.ai_title })}` : ""}\n${s.cwd || ""}`;
  addRecapTip(li, s);
  // No double-click to rename here: its first click would already open the conversation.
  li.onclick = () => openSession(s);
  li.onkeydown = (e) => {
    if (e.key === "Enter") openSession(s);
    if (e.key === "F2") startRename(s.id);
  };
  return li;
}

// ------------------------------------------------------------------ tabs (Settings → Interface → Open conversations)
// One tab per terminal, in opening order, as in Ghostty: title, waiting dot, × to quit;
// middle-click quits too. Ctrl+Tab / Ctrl+Shift+Tab already cycle through them.
/** The conversation of tab `key`: from the list, else as last seen (a search or a project
 * window may filter it out of the list, and the tab must keep its title and folder). */
const sessionOf = (id) => state.sessions.find((x) => x.id === id) || state.tabSessions.get(id);
/** The folder a tab's conversation or task works in, shown under its title. */
function tabCwd(key) {
  return (
    sessionOf(key)?.cwd ||
    state.pendingNew.find((x) => x.key === key)?.cwd ||
    state.pendingNew.find((x) => x.key === key)?.agentCwd ||
    state.tasks.find((x) => x.key === key)?.cwd ||
    ""
  );
}
function tabTitle(key) {
  const s = sessionOf(key);
  if (s) return state.prefs.label === "folder" && s.cwd ? baseName(s.cwd) : s.title;
  const task = state.tasks.find((x) => x.key === key);
  if (task) return task.title;
  const p = state.pendingNew.find((x) => x.key === key);
  const cwd = p?.cwd || p?.agentCwd;
  return cwd ? `${T("head.new")} · ${baseName(cwd)}` : T("head.new");
}
/**
 * The icon of terminal `key`: its conversation's agent; for a new one, still without a session
 * file, the AI picked in New conversation (Claude when left to odev's favorite_cli); a terminal
 * for a task.
 */
function termIcon(key) {
  if (state.tasks.some((x) => x.key === key)) return { name: "terminal", cls: "tab-ic" };
  const s = sessionOf(key);
  const draft = state.pendingNew.find((x) => x.key === key)?.draft;
  const agent = s ? s.agent || "claude" : draft?.cli || "claude";
  return { name: agent in ICONS ? agent : "terminal", cls: `tab-ic a-${agent}` };
}
function openTabKey(key) {
  const s = sessionOf(key);
  if (s) return openSession(s);
  const task = state.tasks.find((x) => x.key === key);
  const p = state.pendingNew.find((x) => x.key === key);
  state.current = task
    ? { key, session: null, task, draft: { dirs: [], model: "", cwd: task.cwd || "" } }
    : { key, session: null, task: null, draft: p?.draft || { dirs: [], model: "", cwd: "" } };
  showCurrent();
}
/** Whether tab `key` may be stopped: asks when its agent, or those it sent, is working or its task still runs. */
async function mayStop(key) {
  const t = state.terms.get(key);
  const task = state.tasks.some((x) => x.key === key);
  if (!t?.alive || t.run?.done || !(t.working || t.helpers || task)) return true;
  const helpersOnly = t.helpers && !t.working && !task;
  const text = helpersOnly ? tn("conv.busy_helpers", t.helpers) : T(task ? "conv.busy_task" : "conv.busy_text");
  return askUser(text, {
    title: T("conv.busy_title"),
    ok: T("conv.busy_ok"),
    cancel: T("conv.busy_cancel"),
  });
}
async function closeTabKey(key) {
  if (!(await mayStop(key))) return;
  secrets.pending.get(key)?.done(false);
  if (state.tasks.some((x) => x.key === key)) closeTask(key);
  else stopConv(key);
}
/** The profile of tab `key`: its conversation's, else the one of the folder it works in. */
function tabProfile(key) {
  const s = sessionOf(key);
  return profileById(s?.profile) || profileForCwd(s ? s.cwd || s.last_cwd : tabCwd(key));
}
/**
 * The open tabs as the bar shows them, as Chrome's tab groups (Settings → Tab groups):
 * - by profile: one group per profile, in the order of Settings → Profiles, then the tabs of
 *   no profile;
 * - by folder: one group per folder, in the order its first tab was opened, in its profile's
 *   colour;
 * each group in opening order. The folder decides, so a tab never moves to another group by hand.
 * A group is { id, name, accent, keys }; `id` is "" for the tabs outside any group.
 */
function tabGroups() {
  const mode = state.prefs.tabGroup;
  const byId = new Map();
  for (const key of state.terms.keys()) {
    let g = { id: "", name: "", accent: "" };
    if (mode === "folder") {
      const cwd = tabCwd(key);
      if (cwd)
        g = { id: `folder:${cwd}`, name: baseName(cwd), accent: profileForCwd(cwd)?.accent || "", tip: shortPath(cwd) };
    } else if (mode !== "none") {
      const p = tabProfile(key);
      if (p) g = { id: p.id, name: p.name, accent: p.accent || "" };
    }
    if (!byId.has(g.id)) byId.set(g.id, { ...g, keys: [] });
    byId.get(g.id).keys.push(key);
  }
  const ids = [...byId.keys()];
  const order = mode === "folder" ? ids.filter(Boolean) : state.profiles.map((p) => p.id).filter((id) => byId.has(id));
  return [...order, ""].filter((id) => byId.has(id)).map((id) => byId.get(id));
}
/** The keys of the open tabs in the bar's order: what Ctrl+Tab and closing a tab follow. */
const tabOrder = () => tabGroups().flatMap((g) => g.keys);
const isWaiting = (key) => {
  const t = state.terms.get(key);
  return !!t?.alive && !!t.waiting;
};

/** The chip heading a group's tabs: a click folds them, as a Chrome tab group. */
function tabChip(group, folded) {
  const chip = el("button", "tab-chip");
  chip.type = "button";
  if (group.accent) chip.style.setProperty("--grp", group.accent);
  chip.append(el("span", "tab-chip-n", group.name));
  chip.setAttribute("aria-expanded", String(!folded));
  chip.title = T(folded ? "tabs.unfold" : "tabs.fold", { name: group.name });
  if (group.tip) chip.title += `\n${group.tip}`;
  // How many tabs it holds, folded or not, so the chip keeps its size when it folds; folded, a
  // dot when one of the hidden tabs waits for you.
  const n = group.keys.length;
  const count = el("span", "tab-chip-c", String(n));
  count.setAttribute("aria-label", T("tabs.count", { n }));
  chip.append(count);
  chip.title += `\n${T("tabs.count", { n })}`;
  const hidden = folded ? group.keys.filter((k) => k !== state.current?.key) : [];
  if (folded) {
    if (hidden.some(isWaiting)) {
      chip.classList.add("waiting");
      chip.title += `\n${T("conv.waiting")}`;
      chip.append(el("span", "tab-chip-w"));
    }
  }
  chip.onclick = () => toggleTabGroup(group.id, folded);
  return chip;
}
/** With this many groups, the bar folds all but the one in use, so every chip stays in view. */
const AUTO_FOLD_FROM = 5;
function groupFolded(group, many) {
  if ((state.prefs.foldedTabGroups || []).includes(group.id)) return true;
  return many && !state.openTabGroups.has(group.id) && !group.keys.includes(state.current?.key);
}
function toggleTabGroup(id, wasFolded) {
  const folded = (state.prefs.foldedTabGroups || []).filter((x) => x !== id);
  if (wasFolded) state.openTabGroups.add(id);
  else {
    state.openTabGroups.delete(id);
    folded.push(id);
  }
  state.prefs.foldedTabGroups = folded;
  savePrefs();
  renderTabs();
}

// The scroll bar is hidden: the wheel moves the tabs sideways when they overflow,
// and fades on the edges tell there are more tabs out of view.
/** The edges fade only where a tab really goes past them: the scroll width also counts what only
 * sticks out of the tabs (the active one's line), which faded the last chip with room to spare. */
function updateStripFades(bar) {
  const box = bar.getBoundingClientRect();
  const first = bar.firstElementChild?.getBoundingClientRect();
  const last = bar.lastElementChild?.getBoundingClientRect();
  bar.classList.toggle("fade-l", !!first && bar.scrollLeft > 1 && first.left < box.left - 2);
  bar.classList.toggle("fade-r", !!last && last.right > box.right + 2);
}
function wireTabStrip(bar) {
  bar.addEventListener(
    "wheel",
    (e) => {
      if (bar.scrollWidth <= bar.clientWidth || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      bar.scrollLeft += e.deltaY;
      e.preventDefault();
    },
    { passive: false },
  );
  bar.addEventListener("scroll", () => updateStripFades(bar), { passive: true });
  new ResizeObserver(() => updateStripFades(bar)).observe(bar);
}
wireTabStrip($("#tabbar"));
document.fonts?.ready.then(() => updateStripFades($("#tabbar")));
wireTabStrip($("#bpTabs"));

function renderTabs() {
  const bar = $("#tabbar");
  const inTabs = state.prefs.openAs === "tabs";
  document.body.classList.toggle("open-tabs", inTabs);
  // In the header, in place of the title, as in Ghostty's title bar.
  const showNewTab = wiz.open || !state.current;
  const on = inTabs && (state.terms.size > 0 || showNewTab);
  bar.hidden = !on;
  document.body.classList.toggle("tabs-mode", on);
  syncConvBar();
  if (!on) return renderProfileBadge();
  const groups = tabGroups();
  // All the tabs in one group: a chip would only repeat what the switcher or the tab says. One
  // profile beside tabs of no profile still needs its chip, to tell them apart.
  const chips = groups.length > 1;
  const many = groups.filter((g) => g.id).length >= AUTO_FOLD_FROM;
  const nodes = [];
  for (const g of groups) {
    // By folder, a folder with one tab needs no chip: the tab already names it.
    if (!chips || !g.id || (state.prefs.tabGroup === "folder" && g.keys.length < 2)) {
      nodes.push(...g.keys.map((key) => tabEl(key)));
      continue;
    }
    const isFolded = groupFolded(g, many);
    // Folded, its tab on screen stays: what is shown always has its tab.
    const shown = isFolded ? g.keys.filter((k) => !wiz.active && k === state.current?.key) : g.keys;
    const wrap = el("div", `tab-group${shown.length ? " has-tabs" : ""}`);
    if (g.accent) wrap.style.setProperty("--grp", g.accent);
    wrap.style.setProperty("--n", shown.length);
    wrap.append(tabChip(g, isFolded), ...shown.map((key) => tabEl(key, g)));
    nodes.push(wrap);
  }
  if (showNewTab) nodes.push(newTabEl());
  bar.replaceChildren(...nodes);
  // The line under the bar takes the active tab's colour, so its outline runs into it unbroken.
  const active = $(".tab[aria-selected='true']", bar);
  bar.parentElement.style.setProperty("--head-line", active?.style.getPropertyValue("--grp") || "var(--accent)");
  requestAnimationFrame(() => updateStripFades(bar));
  $(".tab[aria-selected='true']", bar)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  renderProfileBadge();
}

/** The "New conversation" tab shown when creating a session or when no session is open. */
function newTabEl() {
  const tab = el("div", "tab tab-new");
  tab.role = "tab";
  tab.tabIndex = 0;
  tab.setAttribute("aria-selected", String(wiz.active || !state.current));
  tab.append(icon("plus", "tab-ic"));
  const newTitle = wiz.open && wiz.mode !== "conv" ? T(`wiz.mode_${wiz.mode}`) : T("head.new");
  const title = el("span", "tab-t", newTitle);
  tab.title = newTitle;
  const cwd = wiz.draft?.cwd || "";
  const newAccent = (cwd ? profileForCwd(cwd)?.accent : "") || activeProfileObj()?.accent || "";
  if (newAccent) tab.style.setProperty("--grp", newAccent);
  // No folder chosen yet: said too, or this tab alone would be a line shorter.
  if (state.prefs.tabPath) {
    const label = el("span", "tab-lbl");
    label.append(title, el("span", "tab-p", cwd ? baseName(cwd) : T("wiz.no_workspace")));
    if (cwd) tab.title += `\n${shortPath(cwd)}`;
    tab.classList.add("two-lines");
    tab.append(label);
  } else tab.append(title);
  if (state.terms.size > 0) {
    const x = el("button", "tab-x", "✕");
    x.title = T("wiz.close");
    x.setAttribute("aria-label", T("wiz.close"));
    x.onclick = (e) => {
      e.stopPropagation();
      closeWizard();
    };
    tab.append(x);
    tab.onauxclick = (e) => e.button === 1 && closeWizard();
  }
  tab.onclick = () => focusWizard();
  tab.onkeydown = (e) => e.key === "Enter" && focusWizard();
  return tab;
}

/** Tab `key`'s title, with its folder underneath (Settings → Interface → Folder under the tabs). */
function appendTabLabel(tab, key, s) {
  const title = el("span", "tab-t", tabTitle(key));
  // Named by its folder already: no need to repeat it underneath. A task run in no folder of its
  // own runs in the home folder: said too, or its tab alone would be a line shorter.
  const task = !s && state.tasks.some((x) => x.key === key);
  const cwd = state.prefs.label === "folder" ? "" : tabCwd(key) || (task ? "~" : "");
  if (!state.prefs.tabPath || !cwd) return tab.append(title);
  const label = el("span", "tab-lbl");
  const folder = el("span", "tab-p", baseName(cwd));
  label.append(title, folder);
  tab.title += `\n${shortPath(cwd)}`;
  tab.classList.add("two-lines");
  tab.append(label);
}
/** One tab; in a group, underlined in its colour as Chrome does. */
function tabEl(key, group) {
  const t = state.terms.get(key);
  const tab = el("div", "tab");
  if (group) {
    tab.classList.add("in-group");
    if (group.accent) tab.style.setProperty("--grp", group.accent);
  }
  tab.role = "tab";
  tab.tabIndex = 0;
  tab.setAttribute("aria-selected", !wiz.active && state.current?.key === key);
  const loading = !!(t.starting || chats.get(key)?.boot);
  const deferred = !!t.deferred && !loading;
  const ended = !t.alive && !deferred && !loading;
  tab.classList.toggle("deferred", deferred);
  tab.classList.toggle("starting", loading);
  tab.classList.toggle("ended", ended);
  if (t.waiting) tab.classList.add("waiting");
  tab.dataset.key = key;
  tab.classList.toggle("working", !!t.working);
  const s = sessionOf(key);
  const ic = termIcon(key);
  tab.append(loading ? el("span", "tab-spin") : icon(ic.name, ic.cls));
  tab.title = tabTitle(key);
  appendTabLabel(tab, key, s);
  const x = el("button", "tab-x", "✕");
  x.title = T("head.stop_tip");
  x.setAttribute("aria-label", T("conv.stop"));
  x.onclick = (e) => {
    e.stopPropagation();
    closeTabKey(key);
  };
  // Waiting for you, in the background: a bell until it is opened. Ended: a check.
  if (t.alive && t.waiting && state.current?.key !== key) {
    const bell = icon("bell", "tab-bell");
    bell.title = T("conv.waiting");
    // Tabs are redrawn often: it rings once, when it starts waiting.
    if (!t.rang) {
      bell.classList.add("ring");
      t.rang = true;
    }
    tab.append(bell);
  } else if (ended) {
    const done = el("span", "tab-done", "✓");
    done.title = T("conv.ended");
    tab.append(done);
  }
  const found = secrets.reports.get(key)?.findings.length;
  if (found) {
    const badge = el("span", "tab-secrets", "⚠");
    badge.title = T("sec.badge", { n: found });
    tab.append(badge);
  }
  tab.append(x);
  tab.onclick = () => openTabKey(key);
  tab.onauxclick = (e) => e.button === 1 && closeTabKey(key);
  tab.onkeydown = (e) => e.key === "Enter" && openTabKey(key);
  if (s) addRecapTip(tab, s);
  if (s && isClaude(s)) tab.ondblclick = () => (openTabKey(key), startHeaderRename());
  if (s) {
    tab.oncontextmenu = (e) => {
      e.preventDefault();
      openConvMenu(s, null, e.clientX, e.clientY);
    };
  }
  return tab;
}

function renderTask(task) {
  const li = el("li", "conv");
  li.role = "option";
  li.tabIndex = 0;
  li.setAttribute("aria-selected", state.current?.key === task.key);
  const live = state.terms.get(task.key)?.alive;
  li.append(el("span", "t", task.title));
  const m = el("span", "m");
  m.append(el("span", live ? "live" : "", live ? T("conv.running") : T("conv.ended")), el("span", "p", task.command));
  li.append(m);
  const x = el("button", "close-task", "✕");
  x.title = T("task.close");
  x.setAttribute("aria-label", T("task.close_aria"));
  x.onclick = (e) => {
    e.stopPropagation();
    closeTabKey(task.key);
  };
  li.append(x);
  li.onclick = () => {
    state.current = { key: task.key, session: null, task, draft: { dirs: [], model: "", cwd: task.cwd || "" } };
    showCurrent();
  };
  return li;
}

function togglePin(id) {
  const p = state.prefs.pinned;
  const was = needsAll();
  state.prefs.pinned = p.includes(id) ? p.filter((x) => x !== id) : [...p, id];
  savePrefs();
  if (needsAll() !== was) loadPage(true);
  else renderList();
}

// ------------------------------------------------------------------ git in the list
// Branch and pending changes of each working folder, fetched for what the list shows (the
// backend caches each folder 15 s), then patched into the badges without re-rendering.
const gitCache = new Map(); // cwd -> GitBrief | null
const gitReadAt = new Map(); // cwd -> Date.now() of its last git_info
/** A badge of another folder than the open one is read again after this long, not at each refresh. */
const GIT_BADGE_TTL = 60000;
let gitPending = false;
/** Folder whose git state a conversation shows: where Claude works now, not where it started. */
/** Where each conversation is now, read from its file: the list's copy may be older. */
const liveCwd = new Map();
/**
 * Read again where the open conversation is now (see gitCwd); true when it moved since the
 * last look, after which the Push button and the panel follow it.
 */
async function refreshLiveCwd() {
  const id = state.current?.session?.id;
  if (!id) return false;
  const before = gitCwd(state.current.session);
  const last = await invoke("session_cwd", { id }).catch(() => null);
  if (!last || id !== state.current?.session?.id) return false;
  liveCwd.set(id, last);
  if (gitCwd(state.current.session) === before) return false;
  updateGitButton();
  if (dockOpen() && gitp.conv) gitRefresh();
  return true;
}
/**
 * Where the conversation's git work is: its folder, or where it moved inside it (one of Claude
 * Code's worktrees, under `.claude/worktrees`). A `cd` into one of its added folders, another
 * repository, does not make that one the conversation's: commit and push would act there.
 */
function gitCwd(s) {
  const cwd = s?.cwd || "";
  const last = (s && liveCwd.get(s.id)) || s?.last_cwd || "";
  return last && (!cwd || last === cwd || last.startsWith(`${cwd}/`)) ? last : cwd;
}

/** A git badge: the folder's state, or with `branch` the conversation's (see fillConvBadge). */
function gitBadge(cwd, sessionId, branch) {
  const b = el("span", "git");
  b.dataset.cwd = cwd;
  if (branch) b.dataset.branch = branch;
  b.setAttribute("role", "button");
  b.onclick = (e) => {
    e.stopPropagation();
    openGitPanel(cwd, sessionId);
  };
  fillGitBadge(b, gitCache.get(cwd));
  return b;
}
function fillGitBadge(b, g) {
  if (b.dataset.branch) return fillConvBadge(b, g, b.dataset.branch);
  b.replaceChildren();
  b.hidden = !g;
  if (!g) return;
  const name = g.branch || g.head || "?";
  b.append(el("span", "br", `⎇ ${name}`));
  appendPrPill(b, g.branch);
  if (g.changes) b.append(el("span", "ch", `●${g.changes}`));
  if (g.ahead) b.append(el("span", "ah", `↑${g.ahead}`));
  if (g.behind) b.append(el("span", "bh", `↓${g.behind}`));
  if (g.main_repo) b.append(el("span", "wt", T("git.wt")));
  b.title = [
    `${T("git.branch")}: ${name}${g.upstream ? ` → ${g.upstream}` : ""}`,
    g.changes ? T("git.changes_n", { n: g.changes }) : T("git.clean"),
    g.ahead ? T("git.ahead_n", { n: g.ahead }) : "",
    g.behind ? T("git.behind_n", { n: g.behind }) : "",
    g.main_repo ? T("git.worktree_of", { repo: shortPath(g.main_repo) }) : "",
    T("git.click"),
  ]
    .filter(Boolean)
    .join("\n");
}
/**
 * A conversation's badge: the branch it worked on, with its pull request. The changed files and
 * commits to push are the folder's: shown only while the folder is still on that branch, else
 * the badge is greyed and says where the folder is now.
 */
function fillConvBadge(b, g, branch) {
  b.replaceChildren();
  const here = !!g && g.branch === branch;
  const away = !!g && !here;
  const pr = prOf(b.dataset.cwd, branch);
  // Grouped by folder, the header already says all that a row on the folder's branch would.
  const inFolder = groupBy() === "folder";
  b.hidden = inFolder && here && !pr;
  if (b.hidden) return;
  b.classList.toggle("away", away);
  b.append(el("span", "br", `⎇ ${branch}`));
  appendPrPill(b, branch);
  const counts = here && !inFolder;
  if (counts && g.changes) b.append(el("span", "ch", `●${g.changes}`));
  if (counts && g.ahead) b.append(el("span", "ah", `↑${g.ahead}`));
  if (counts && g.behind) b.append(el("span", "bh", `↓${g.behind}`));
  b.title = [
    T("git.conv_branch", { branch }),
    away ? T("git.now_on", { branch: g.branch || g.head || "?" }) : "",
    here && g.changes ? T("git.changes_n", { n: g.changes }) : "",
    here && g.ahead ? T("git.ahead_n", { n: g.ahead }) : "",
    pr ? prTip(pr) : "",
    T("git.click"),
  ]
    .filter(Boolean)
    .join("\n");
}

// Pull requests of the list's badges: one read per folder (gh on GitHub, tea on Forgejo), again
// after PR_TTL, or PR_LIVE_TTL while a runner is at work. The folder's map is by branch; null
// when the server did not answer.
const prCache = new Map(); // cwd -> { [branch]: BranchPr } | null
const prReadAt = new Map();
const PR_TTL = 5 * 60000;
const PR_LIVE_TTL = 30000;
let prPending = false;
const PR_STATE = { OPEN: "open", MERGED: "merged", CLOSED: "closed" };
function prOf(cwd, branch) {
  return (branch && prCache.get(cwd)?.[branch]) || null;
}
function prStateKey(pr) {
  return pr.state === "OPEN" && pr.isDraft ? "draft" : PR_STATE[pr.state] || "closed";
}
const CI_MARK = { success: "✓", warning: "✓", failure: "✗", error: "✗", pending: "●" };
const ciKey = (state) => (state in CI_MARK ? state : "pending");
function prTip(pr) {
  const head = T("pr.list_tip", { n: pr.number, state: T(`pr.state_${prStateKey(pr)}`), title: pr.title });
  if (!pr.ci) return head;
  const checks = (pr.checks || []).map((c) => `  ${CI_MARK[ciKey(c.state)]} ${c.name}`);
  return [head, T(`pr.ci_${ciKey(pr.ci)}`), ...checks].join("\n");
}
/** A folder whose pull requests have runners at work: read again sooner. */
function prRunning(cwd) {
  return Object.values(prCache.get(cwd) || {}).some((pr) => pr.ci === "pending");
}
/** The pull request of `branch` as a pill after the branch name: its number, coloured by state. */
function appendPrPill(b, branch) {
  const pr = prOf(b.dataset.cwd, branch);
  if (!pr) return;
  const pill = el("span", `prp ${prStateKey(pr)}`, `#${pr.number}`);
  if (pr.ci) pill.append(el("span", `ci ${ciKey(pr.ci)}`, CI_MARK[ciKey(pr.ci)]));
  pill.title = `${prTip(pr)}\n${T("pr.list_open")}`;
  pill.onclick = (e) => {
    e.stopPropagation();
    openUrl(pr.url);
  };
  b.append(pill);
}
async function requestBranchPrs(force) {
  if (prPending || document.hidden || !state.prefs.listPrs) return;
  // A read that failed (null: offline, the server slow to answer) is tried again as soon as a running check.
  const ttl = (c) => (prCache.get(c) === null || prRunning(c) ? PR_LIVE_TTL : PR_TTL);
  const stale = (c) => !prCache.has(c) || (force && Date.now() - (prReadAt.get(c) || 0) > ttl(c));
  const cwds = [...new Set($$(".git[data-cwd]").map((b) => b.dataset.cwd))].filter(stale);
  if (!cwds.length) return;
  prPending = true;
  try {
    const res = await invoke("git_branch_prs", { paths: cwds });
    for (const c of cwds) {
      prCache.set(c, res[c] ?? null);
      prReadAt.set(c, Date.now());
    }
    $$(".git[data-cwd]").forEach((b) => fillGitBadge(b, gitCache.get(b.dataset.cwd)));
  } catch {
    /* gh unavailable: no pull requests */
  } finally {
    prPending = false;
  }
}

// Running checks turn green or red without anybody clicking: the badges follow them.
setInterval(() => requestBranchPrs(true), PR_LIVE_TTL);

/** Git badges: the folders not read yet; with `force` (a refresh, an action) also the open folder,
 * and the others once their badge is older than GIT_BADGE_TTL, as each read runs git per folder. */
async function requestGitInfo(force) {
  requestBranchPrs(force);
  if (gitPending || document.hidden) return;
  const open = curCwd();
  const stale = (c) => c === open || Date.now() - (gitReadAt.get(c) || 0) > GIT_BADGE_TTL;
  // The open folder too, shown in no badge when it is a task's: its quick push follows its commits.
  const cwds = [...new Set([...$$(".git[data-cwd]").map((b) => b.dataset.cwd), open])].filter(
    (c) => c && (!gitCache.has(c) || (force && stale(c))),
  );
  if (!cwds.length) return;
  gitPending = true;
  try {
    const res = await invoke("git_info", { paths: cwds });
    for (const c of cwds) {
      gitCache.set(c, res[c] ?? null);
      gitReadAt.set(c, Date.now());
    }
    $$(".git[data-cwd]").forEach((b) => fillGitBadge(b, gitCache.get(b.dataset.cwd)));
    updateGitButton();
  } catch {
    /* git unavailable: no badges */
  } finally {
    gitPending = false;
  }
}

// ------------------------------------------------------------------ conversation menu ("⋯" or right-click)
/** Show the floating menu with `entries` ([label, shortcut, action], falsy entries skipped). */
/**
 * The context menu. An entry is `[label, shortcut, action, icon, danger]`, where `action` is a
 * function or the entries of a submenu; `"-"` is a separator; a falsy entry is left out.
 */
function showMenu(entries, anchorEl, x, y) {
  closeMenus();
  const menu = $("#convMenu");
  fillMenu(menu, entries);
  menu.hidden = false;
  const r = anchorEl ? anchorEl.getBoundingClientRect() : { left: x, right: x, bottom: y, top: y };
  const w = menu.offsetWidth;
  const h = menu.offsetHeight;
  menu.style.left = `${Math.max(8, Math.min(r.right - w, window.innerWidth - w - 8))}px`;
  menu.style.top = `${r.bottom + h + 8 > window.innerHeight ? r.top - h - 4 : r.bottom + 4}px`;
  // Opened with the mouse (a right click), no entry is picked beforehand: the menu itself has
  // the focus, for the arrows. WebKit would show the first entry as selected after any typing.
  if (anchorEl) $("button", menu)?.focus();
  else focusKeepingSelection(menu);
}
/** WebKit clears the page's selection when the focus moves: the text right-clicked for the
 * menu looked unselected while its menu was open. The selection is put back after the move. */
function focusKeepingSelection(target) {
  const sel = window.getSelection();
  const ranges = sel && !sel.isCollapsed ? Array.from({ length: sel.rangeCount }, (_, i) => sel.getRangeAt(i)) : [];
  target.focus();
  if (!ranges.length || !sel.isCollapsed) return;
  sel.removeAllRanges();
  ranges.forEach((r) => sel.addRange(r));
}
/** Entries without the falsy ones, nor a separator at either end or after another. */
function tidyEntries(entries) {
  const out = [];
  for (const e of entries.filter(Boolean)) if (e !== "-" || (out.length && out.at(-1) !== "-")) out.push(e);
  if (out.at(-1) === "-") out.pop();
  return out;
}
function fillMenu(menu, entries) {
  menu.replaceChildren(...tidyEntries(entries).map((e) => (e === "-" ? el("hr") : menuButton(menu, e))));
}
/** A menu entry's icon, or an empty slot of its size so that labels line up. */
function menuIcon(name, cls = "") {
  const svg = svgIcon(name);
  svg.classList.add("mi", ...cls.split(" ").filter(Boolean));
  return svg;
}
function menuButton(menu, [label, hint, action, iconName, danger]) {
  const b = el("button", danger ? "danger" : "");
  b.role = "menuitem";
  b.append(menuIcon(iconName), el("span", "ml", label));
  if (hint) b.append(el("kbd", "", keyLabel(menuHint(hint))));
  const sub = Array.isArray(action) ? action : null;
  if (sub) {
    b.setAttribute("aria-haspopup", "menu");
    b.setAttribute("aria-expanded", "false");
    b.append(menuIcon("chevron-right", "caret"));
  }
  // Hovering an entry of the menu opens its submenu, or closes the one another entry opened.
  b.onmouseenter = () => (sub ? openSubMenu(b, sub) : menu.id === "convMenu" && closeSubMenu());
  b.onclick = (e) => {
    e.stopPropagation();
    if (sub) return openSubMenu(b, sub, true);
    closeCtxMenus();
    action();
  };
  return b;
}
let subParent = null;
function openSubMenu(parent, entries, focus = false) {
  const sub = $("#subMenu");
  if (subParent !== parent) {
    closeSubMenu();
    fillMenu(sub, entries);
    subParent = parent;
    parent.setAttribute("aria-expanded", "true");
    sub.hidden = false;
    // Beside its entry, on the left when there is no room on the right.
    const r = parent.getBoundingClientRect();
    const w = sub.offsetWidth;
    const h = sub.offsetHeight;
    const left = r.right + 2 + w > window.innerWidth - 8 ? r.left - w - 2 : r.right + 2;
    sub.style.left = `${Math.max(8, left)}px`;
    sub.style.top = `${Math.max(8, Math.min(r.top - 5, window.innerHeight - h - 8))}px`;
  }
  if (focus) $("button", sub)?.focus();
}
function closeSubMenu() {
  $("#subMenu").hidden = true;
  subParent?.setAttribute("aria-expanded", "false");
  subParent = null;
}
function closeCtxMenus() {
  closeSubMenu();
  $("#convMenu").hidden = true;
}
/** Arrows move through a menu; right opens a submenu, left or Escape goes back from it. */
function menuKeys(e) {
  const menu = e.currentTarget;
  const items = $$("button", menu);
  const i = items.indexOf(document.activeElement);
  const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  if (step) {
    e.preventDefault();
    // None yet (opened with the mouse): down picks the first, up the last.
    const next = i < 0 ? (step > 0 ? 0 : items.length - 1) : (i + step + items.length) % items.length;
    items[next]?.focus();
  } else if (e.key === "ArrowRight" && items[i]?.hasAttribute("aria-haspopup")) {
    e.preventDefault();
    items[i].click();
  } else if (menu.id === "subMenu" && (e.key === "ArrowLeft" || e.key === "Escape")) {
    e.preventDefault();
    e.stopPropagation();
    const parent = subParent;
    closeSubMenu();
    parent?.focus();
  } else if (e.key === "Escape") closeCtxMenus();
}
$("#convMenu").onkeydown = $("#subMenu").onkeydown = menuKeys;
/** "Move to ▸": the other groups, then a new one. None with profiles: a section is a profile. */
/** Right-click on a folder → Put in the space: the other spaces, and a new one with the folder. */
function spaceEntry(folder) {
  const here = profileForCwd(folder)?.id;
  const others = state.profiles.filter((p) => p.id !== here);
  const create = [T("spaces.new_with_folder"), "", () => newSpaceWithFolder(folder), "folder-plus"];
  if (!others.length) return create;
  const moves = others.map((p) => [p.name, "", () => moveFolderToSpace(folder, p.id), "folder-move"]);
  return [T("spaces.move_folder"), "", [...moves, "-", create], "folder-move"];
}
/** One entry for a single folder, a submenu of them for several. */
function perFolder(folders, oneLabel, manyLabel, run, iconName, hint = "") {
  if (!folders.length) return null;
  if (folders.length === 1) return [oneLabel(folders[0]), hint, () => run(folders[0]), iconName];
  const items = folders.map((d, i) => [baseName(d), i === 0 ? hint : "", () => run(d), iconName]);
  return [manyLabel, "", items, iconName];
}
/** A new window: for the open folder or another one. */
function newWindowEntry(cwd) {
  if (!cwd || PROJECT === cwd) return [T("win.open_pick"), "", pickProjectWindow, "window"];
  const here = [baseName(cwd), "", () => openProjectWindow(cwd), "folder"];
  return [T("menu.windows"), "", [here, [T("win.other"), "", pickProjectWindow, "folder-plus"]], "window"];
}
/** An entry on the conversation's folder; a submenu of two when the AI works in another one (a worktree). */
/** "New conversation with…": the same folder, another AI; nothing with a single AI. */
function newWithEntry(s) {
  const others = usableAgents().filter((a) => a !== (s.agent || "claude"));
  if (!others.length) return null;
  const picks = others.map((a) => [AGENT_LABEL[a], "", () => quickCreate(s, a), a]);
  return [T("conv.new_with"), "", picks, "sparkles"];
}
function placesEntry(label, s, dir, run, ic) {
  if (!s.cwd) return null;
  if (!dir || dir === s.cwd) return [label, "", () => run(s.cwd), ic];
  const places = [
    [T("menu.place_own", { name: baseName(s.cwd) }), "", () => run(s.cwd), ic],
    [T("menu.place_ai", { name: baseName(dir) }), "", () => run(dir), ic],
  ];
  return [label, "", places, ic];
}
function openConvMenu(s, anchorEl, x, y) {
  const pinned = state.prefs.pinned.includes(s.id);
  const dir = gitCwd(s);
  showMenu(
    [
      [T("conv.new_same"), "", () => quickCreate(s), "plus"],
      newWithEntry(s),
      isClaude(s) && [T("conv.rename"), "F2", () => startRename(s.id), "pencil"],
      [pinned ? T("conv.unpin") : T("conv.pin"), "", () => togglePin(s.id), "pin"],
      "-",
      (gitCache.get(dir) || gitCache.get(s.cwd)) && [
        T("git.open"),
        "Ctrl+Shift+G",
        () => openGitPanel(dir, s.id),
        "branch",
      ],
      dir && [T("editor.open"), "Ctrl+Alt+E", () => openInEditor(dir), "code"],
      placesEntry(T("menu.folders"), s, dir, openFolder, "folder"),
      placesEntry(T("menu.open_terminal"), s, dir, openTerminalIn, "terminal"),
      "-",
      s.cwd && !isStandaloneCwd(s.cwd) && spaceEntry(s.cwd),
      s.cwd &&
        PROJECT !== s.cwd && [
          T("win.open_here", { name: baseName(s.cwd) }),
          "",
          () => openProjectWindow(s.cwd),
          "window",
        ],
      s.cwd && [T("proj.menu"), "", () => openProjectSettings(s.cwd), "sliders"],
      "-",
      isClaude(s) && [T("conv.export"), "", () => exportSession(s), "download"],
      [T("conv.copy_id"), "", () => copyText(s.id, T("copy.session")), "hash"],
      "-",
      state.terms.has(s.id) && [T("menu.restart"), "Ctrl+Shift+R", () => restartConv(s), "refresh"],
      state.terms.get(s.id)?.alive && [T("conv.stop"), "", () => closeTabKey(s.id), "stop", true],
      [T("conv.delete"), "", () => deleteConv(s), "trash", true],
    ],
    anchorEl,
    x,
    y,
  );
}
/** Take a conversation out of the list, after asking; the toast that follows can bring it back. */
async function deleteConv(s) {
  const sure = await askUser(T("conv.delete_text", { title: s.title }), {
    title: T("conv.delete_title"),
    ok: T("conv.delete"),
    cancel: T("conv.delete_cancel"),
  });
  if (!sure) return;
  if (state.terms.has(s.id)) {
    if (!(await mayStop(s.id))) return;
    stopConv(s.id);
  }
  state.closedTabs = state.closedTabs.filter((x) => x.id !== s.id);
  try {
    await invoke("delete_session", { id: s.id });
  } catch (e) {
    toast(T("conv.delete_failed"), true, String(e));
    return;
  }
  const undo = el("button", "toast-copy", T("conv.delete_undo"));
  undo.onclick = async () => {
    $("#toast").hidden = true;
    await invoke("restore_session", { id: s.id }).catch((e) => toast(T("conv.delete_failed"), true, String(e)));
    loadPage(true);
  };
  toast(T("conv.deleted", { title: s.title }), false, "", undo);
  loadPage(true);
}
// ------------------------------------------------------------------ spaces of a folder
/** Save the spaces as they are now, and show them. */
async function saveSpaces(list) {
  try {
    await invoke("save_profiles", { profiles: list });
  } catch (e) {
    toastError(e);
    return false;
  }
  await loadProfiles();
  syncCurrentProfile(state.current);
  loadPage(true);
  return true;
}
/** Put a folder (and everything under it) in space `id`: it leaves the space that named it. */
async function moveFolderToSpace(folder, id) {
  const here = normalizeProfilePath(folder);
  const list = state.profiles.map((p) => ({
    ...p,
    roots: (p.roots || []).filter((r) => normalizeProfilePath(r) !== here),
  }));
  const target = list.find((p) => p.id === id);
  if (!target) return;
  target.roots.push(folder);
  if (await saveSpaces(list)) toast(T("spaces.moved", { folder: baseName(folder), name: target.name }));
}
/** A new space holding this folder: Settings → Spaces, its name to check before saving. */
async function newSpaceWithFolder(folder) {
  await openTab("profiles");
  profileDrafts.push(profileDraft({ name: baseName(folder), roots: [folder] }));
  renderProfilesEditor();
  const inputs = $$("#profilesList .prof-name");
  inputs[inputs.length - 1]?.focus();
}
/** The groups of the list that came before spaces become spaces, once (the main window does it). */
async function spacesFromGroups() {
  if (PROJECT || PROFILE_WIN) return;
  const p = state.prefs;
  const old = ["groups", "groupOf", "folderGroup", "defaultGroupName", "groupFilter"];
  const groups = [{ id: "default", name: p.defaultGroupName || T("spaces.default_name") }, ...(p.groups || [])];
  const made = await invoke("spaces_from_groups", { groups, folders: p.folderGroup || {} }).catch(() => null);
  if (!made) return; // tried again at the next start
  if (old.some((k) => k in p)) {
    for (const k of old) delete p[k];
    savePrefs();
  }
  if (made.length) toast(T("spaces.from_groups", { names: made.map((x) => x.name).join(", ") }));
}
function openFolderMenu(folder, x, y) {
  const pinned = (state.prefs.pinnedFolders || []).includes(folder);
  showMenu(
    [
      [T("folder.new_here"), "", () => openWizard(folder), "plus"],
      [pinned ? T("folder.unpin") : T("folder.pin"), "", () => togglePinFolder(folder), "pin"],
      isHiddenFolder(folder)
        ? [T("folder.show"), "", () => showFolderAgain(folder), "eye"]
        : [T("folder.hide"), "", () => hideFolder(folder), "close"],
      "-",
      gitCache.get(folder) && [T("git.open"), "", () => openGitPanel(folder), "branch"],
      [T("editor.open"), "", () => openInEditor(folder), "code"],
      [T("reveal.folder"), "", () => openFolder(folder), "folder"],
      [T("folder.terminal"), "", () => openTerminalIn(folder), "terminal"],
      [T("folder.copy_path"), "", () => copyText(folder, T("copy.path")), "copy"],
      "-",
      // A folder's space follows from the spaces' folders: putting it in one adds it there.
      folder && !isStandaloneCwd(folder) && spaceEntry(folder),
      PROJECT !== folder && [
        T("win.open_here", { name: baseName(folder) }),
        "",
        () => openProjectWindow(folder),
        "window",
      ],
      [T("proj.menu"), "", () => openProjectSettings(folder), "sliders"],
    ],
    null,
    x,
    y,
  );
}
/** Put `text` on the clipboard, then say `done` (if given). The webview may refuse a copy that no
 * click started (OSC 52 from the terminal): the system clipboard tool then does it. */
async function copyText(text, done) {
  try {
    await navigator.clipboard.writeText(text).catch(() => invoke("copy_text", { text }));
    if (done) toast(done);
  } catch {
    toast(T("copy.failed"), true);
  }
}
/** Save the conversation as Markdown, at a path picked in the save dialog. */
async function exportSession(s) {
  try {
    const md = await call("export_session", { id: s.id });
    const name = `${
      s.title
        .replace(/[^\p{L}\p{N} _-]+/gu, "")
        .trim()
        .slice(0, 60) || s.id
    }.md`;
    const path = await call("save_markdown", { name, content: md });
    if (!path) return;
    toast(T("conv.exported", { path: shortPath(path) }));
  } catch {
    /* toast shown */
  }
}

// ------------------------------------------------------------------ renaming
// The title is stored like Claude Code's /rename: a "custom-title" record appended to the
// session file. It wins over Claude's generated title; an empty title goes back to it.
function startRename(id) {
  if (!isClaude(state.sessions.find((x) => x.id === id))) return;
  state.renaming = id;
  renderList();
}
async function commitRename(s, value) {
  state.renaming = null;
  const title = value.trim();
  if (title === (s.custom_title || "") || (!s.custom_title && title === s.title)) return renderList();
  // A running Claude keeps its title in memory and writes it back to the file: rename
  // through Claude itself, with /rename typed in its terminal.
  const t = state.terms.get(s.id);
  if (t?.alive) {
    if (!title) {
      toast(T("rename.live_reset"), true);
      return renderList();
    }
    const id = safeKey(t.respawnKey || s.id);
    await invoke("pty_write", { id, data: `/rename ${title.replace(/[\r\n]+/g, " ")}` }).catch(() => {});
    setTimeout(() => invoke("pty_write", { id, data: "\r" }).catch(() => {}), 150);
    s.custom_title = title;
    s.title = title;
    toast(T("rename.live"));
    syncCurrentTitle();
    renderList();
    setTimeout(refresh, 2000);
    return;
  }
  try {
    await call("rename_session", { id: s.id, title });
    s.custom_title = title || null;
    s.title = title || s.ai_title || s.title;
    toast(title ? T("rename.done") : T("rename.reset"));
  } catch {
    /* toast shown */
  }
  syncCurrentTitle();
  renderList();
  refresh();
}
function syncCurrentTitle() {
  const cur = state.current;
  if (!cur?.session) return;
  const fresh = state.sessions.find((s) => s.id === cur.session.id);
  if (fresh) cur.session = fresh;
  if ($("#ttlEdit").hidden) $("#ttl").textContent = cur.session.title;
}
// Header title: double-click or ✎ to rename the open conversation.
function startHeaderRename() {
  const s = state.current?.session;
  if (!s || !isClaude(s)) return;
  const input = $("#ttlEdit");
  input.value = s.custom_title || s.title;
  input.placeholder = s.ai_title
    ? T("conv.rename_placeholder_ai", { title: s.ai_title })
    : T("conv.rename_placeholder");
  $("#ttl").hidden = true;
  input.hidden = false;
  input.focus();
  input.select();
}
function endHeaderRename(save) {
  const input = $("#ttlEdit");
  if (input.hidden) return;
  input.hidden = true;
  $("#ttl").hidden = false;
  if (save && state.current?.session) commitRename(state.current.session, input.value);
}
$("#ttl").ondblclick = startHeaderRename;
$("#renameBtn").onclick = startHeaderRename;
$("#ttlEdit").onkeydown = (e) => {
  if (e.key === "Enter") endHeaderRename(true);
  if (e.key === "Escape") endHeaderRename(false);
};
$("#ttlEdit").onblur = () => endHeaderRename(true);

// ------------------------------------------------------------------ list controls
$("#convs").addEventListener("scroll", (e) => {
  const ul = e.currentTarget;
  if (ul.scrollTop + ul.clientHeight > ul.scrollHeight - 60) loadPage(false);
});
let searchTimer;
$("#q").addEventListener("input", (e) => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    state.query = e.target.value.trim();
    $("#convs").scrollTop = 0;
    loadPage(true);
  }, 250);
});
function setPref(key, value) {
  const was = needsAll();
  state.prefs[key] = value;
  savePrefs();
  if (key === "lang") return applyLang();
  if (["headIcons", "winButtons", "tabStyle", "tabOverflow"].includes(key)) applyHeadLayout();
  if (key === "sbHidden") applySbItems();
  if (key === "uiZoom") applyUiZoom();
  if (key === "listPrs") prCache.clear();
  if (key === "showQuota") refreshQuota();
  syncPrefControls();
  if (needsAll() !== was) loadPage(true);
  else renderList();
}
$$("[data-pref]").forEach((i) => (i.onchange = () => setPref(i.dataset.pref, i.value)));
/** Browser settings: those found on this computer in a list, a command of one's own beside it. */
async function loadBrowsers() {
  state.browsers ||= await invoke("installed_browsers").catch(() => []);
  for (const input of $$("[data-pref='browser'], [data-pref='browserDev']")) browserPick(input);
}
function browserPick(input) {
  const key = input.dataset.pref;
  const pick = $(`#${key}Pick`);
  const value = state.prefs[key] || "";
  const own = !!value && !state.browsers.some((b) => b.cmd === value);
  const entries = [
    ["", T(key === "browser" ? "ui.browser_default" : "ui.browser_same")],
    ...state.browsers.map((b) => [b.cmd, b.name]),
    ["other", T("ui.browser_other")],
  ];
  pick.replaceChildren(
    ...entries.map(([v, label]) => {
      const o = el("option", "", label);
      o.value = v;
      return o;
    }),
  );
  pick.value = own ? "other" : value;
  input.hidden = !own;
  pick.onchange = () => {
    input.hidden = pick.value !== "other";
    if (input.hidden) setPref(key, pick.value);
    else input.focus();
  };
}
$$("[data-pref-bool]").forEach((i) => (i.onchange = () => setPref(i.dataset.prefBool, i.checked)));
/** Re-translate everything after a language change. */
function applyLang() {
  setLang(state.prefs.lang);
  applyI18n();
  renderTip();
  syncPrefControls();
  renderProfileSwitch();
  renderList();
  if (state.current) showCurrent();
  else $("#ttl").textContent = T("head.none");
  updateCheckBadges();
  if (wizVisible()) renderWizard();
  const tab = $("#overlay nav [aria-selected='true']")?.dataset.tab;
  if (!$("#overlay").hidden && tab && tab !== "ui") openTab(tab);
}

function syncPrefControls() {
  $$("[data-pref]").forEach((i) => (i.value = state.prefs[i.dataset.pref]));
  $$("[data-pref-bool]").forEach((i) => (i.checked = !!state.prefs[i.dataset.prefBool]));
  $$("[data-menu-pref]").forEach((w) => {
    const val = state.prefs[w.dataset.menuPref];
    $$("[data-val]", w).forEach((b) => b.setAttribute("aria-checked", b.dataset.val === val));
  });
  $("#activeOnly")?.setAttribute("aria-checked", String(!!state.prefs.activeOnly));
  // Marked while the list is not shown as by default: a filter never hides conversations unseen.
  const p = state.prefs;
  $("#viewBtn")?.classList.toggle("on", p.group !== "folder" || p.sort !== "recent" || !!p.activeOnly);
  // Here, not with the launchers: the field sits on the Interface tab, which never renders them.
  // Not even shown until `odesk --bookmarklet on`.
  $("#bookmarkletField").hidden = !state.bookmarkletOk;
  renderProjectsDirSetting();
  renderWizDrivePanel();
  if (state.defaultProjectsDir === undefined) {
    state.defaultProjectsDir = "";
    invoke("default_projects_dir")
      .then((p) => {
        state.defaultProjectsDir = p || "";
        renderProjectsDirSetting();
        renderList();
      })
      .catch(() => {});
  }
  applyTheme();
}
function closeMenus(except) {
  closeCtxMenus();
  $$(".menu-wrap").forEach((w) => {
    if (w === except) return;
    $(".menu", w).hidden = true;
    $("[aria-haspopup]", w).setAttribute("aria-expanded", "false");
  });
}
/** The button of a `.menu-wrap` opens and closes its menu; `onOpen` fills it first. */
function dropdown(wrap, onOpen) {
  const btn = $("[aria-haspopup]", wrap);
  const menu = $(".menu", wrap);
  btn.onclick = (e) => {
    e.stopPropagation();
    closeMenus(wrap);
    if (menu.hidden) onOpen?.();
    menu.hidden = !menu.hidden;
    btn.setAttribute("aria-expanded", !menu.hidden);
    if (!menu.hidden) ($("[aria-checked='true']", menu) || $("button", menu))?.focus();
  };
}
dropdown($("#viewWrap"));
dropdown($("#spaceWrap"), fillSpaceMenu);
$$("[data-menu-pref]").forEach((w) =>
  $$("[data-val]", w).forEach(
    (b) =>
      (b.onclick = () => {
        closeMenus();
        setPref(w.dataset.menuPref, b.dataset.val);
        syncPrefControls();
      }),
  ),
);
// The menu stays open after these: they are clicked again to see their effect.
$("#activeOnly").onclick = () => {
  setPref("activeOnly", !state.prefs.activeOnly);
  syncPrefControls();
};
/** The group headers on screen (not inside a folded one), each with its level: 0 the header
 * over everything, 1 a profile or group section, 2 a folder, date or agent. */
function shownHeaders() {
  const out = [];
  let mainClosed = false;
  let spaceClosed = false;
  for (const g of groups()) {
    if (mainClosed || (g.under && state.prefs.collapsed[g.under])) continue;
    if (g.space) spaceClosed = false;
    else if (spaceClosed && !g.under) continue;
    const closed = !!state.prefs.collapsed[g.key];
    if (g.main) mainClosed = closed;
    if (g.space) spaceClosed = closed;
    if (g.label !== null)
      out.push({ g, closed, level: g.main ? 0 : g.space || g.parent || g.key === "pinned" ? 1 : 2 });
  }
  return out;
}
/** One level per click, so each click changes what is seen: Collapse folds the deepest level
 * still open, Expand opens the highest level still folded (what is inside stays as it was). */
function setAllGroups(collapse) {
  const headers = shownHeaders().filter((h) => h.closed !== collapse);
  if (!headers.length) return;
  const levels = headers.map((h) => h.level);
  const level = collapse ? Math.max(...levels) : Math.min(...levels);
  for (const { g } of headers.filter((h) => h.level === level)) {
    if (collapse) {
      state.prefs.collapsed[g.key] = true;
      forgetShown(g);
    } else delete state.prefs.collapsed[g.key];
  }
  savePrefs();
  renderList();
}
$("#collapseAll").onclick = () => setAllGroups(true);
$("#expandAll").onclick = () => setAllGroups(false);
function togglePinFolder(folder) {
  const pf = state.prefs.pinnedFolders || [];
  state.prefs.pinnedFolders = pf.includes(folder) ? pf.filter((x) => x !== folder) : [...pf, folder];
  savePrefs();
  renderList();
}
/** A button that pins folder `f`, or takes its pin off: pinned, it comes first in New conversation. */
function pinFolderButton(f, after, cls = "btn sm") {
  const on = isPinnedFolder(f);
  const b = el("button", `${cls} pin-folder${on ? " on" : ""}`);
  b.type = "button";
  b.setAttribute("aria-pressed", String(on));
  b.title = T("folder.pin_tip");
  const label = el("span", "", T(on ? "folder.pinned" : "folder.pin"));
  label.prepend(svgIcon("pin"));
  b.append(label);
  b.onclick = () => {
    togglePinFolder(f);
    after();
  };
  return b;
}

/** `fn` at most once per frame, with the latest event: a drag's pointer moves come faster than
 * the page can lay itself out again, and each one waiting its turn made the handle lag behind. */
function perFrame(fn) {
  let last = null;
  return (ev) => {
    if (!last) requestAnimationFrame(() => (fn(last), (last = null)));
    last = ev;
  };
}
// Sidebar width: drag the handle between the list and the terminal; double-click resets it.
const SIDE_MIN = 200,
  SIDE_MAX = 700;
function applySideWidth() {
  const w = Math.min(SIDE_MAX, Math.max(SIDE_MIN, state.prefs.sideWidth || PREF_DEFAULTS.sideWidth));
  document.documentElement.style.setProperty("--side-w", `${w}px`);
  state.terms.forEach((t) => !t.el.hidden && t.fit.fit());
  if (dockOpen()) applyGitWidth();
}
$("#resizer").addEventListener("pointerdown", (e) => {
  const r = e.currentTarget;
  // Without it, WebKitGTK starts selecting the list's text as the pointer moves.
  e.preventDefault();
  r.setPointerCapture(e.pointerId);
  document.body.classList.add("resizing");
  const move = perFrame((ev) => {
    state.prefs.sideWidth = Math.round(ev.clientX);
    applySideWidth();
  });
  r.addEventListener("pointermove", move);
  r.addEventListener(
    "pointerup",
    () => {
      r.removeEventListener("pointermove", move);
      document.body.classList.remove("resizing");
      // After the last move still waiting for its frame.
      requestAnimationFrame(() => savePrefs());
    },
    { once: true },
  );
});
$("#resizer").ondblclick = () => {
  state.prefs.sideWidth = PREF_DEFAULTS.sideWidth;
  applySideWidth();
  savePrefs();
};
$("#resizer").onkeydown = (e) => {
  const step = e.key === "ArrowLeft" ? -20 : e.key === "ArrowRight" ? 20 : 0;
  if (!step) return;
  state.prefs.sideWidth = Math.min(SIDE_MAX, Math.max(SIDE_MIN, state.prefs.sideWidth + step));
  applySideWidth();
  savePrefs();
};

// ------------------------------------------------------------------ conversations & terminals
function settingsFor(id) {
  return { dirs: [], model: "", effort: "", yolo: false, net: "", server: "", ...(state.settings[id] || {}) };
}
/** What a conversation keeps of its draft, to be resumed as it was started. */
const keptSettings = (d) => ({
  dirs: d.dirs,
  model: d.model,
  effort: d.effort || "",
  yolo: !!d.yolo,
  net: d.net || "",
  server: d.server || "",
});

/** Launcher template for a folder: folder override, space default, else global default.
 * `except` leaves one folder's own override out: what that folder inherits. */
function launcherFor(cwd, except) {
  const match = (state.prefs.launchers || [])
    .filter(
      (l) =>
        l.folder &&
        l.template &&
        l.folder !== except &&
        cwd &&
        (cwd === l.folder || cwd.startsWith(`${l.folder.replace(/\/+$/, "")}/`)),
    )
    .sort((a, b) => b.folder.length - a.folder.length)[0];
  return match?.template || profileForCwd(cwd)?.launcher || state.prefs.launcher || DEFAULT_LAUNCHER;
}
/** Fill a template: {values} are shell-quoted; a [segment] whose value is empty is dropped. */
function renderLauncher(template, vals) {
  const fill = (part) => part.replace(/\{(\w+)\}/g, (_, k) => shq(vals[k]));
  return template
    .replace(/\[([^\]]*)\]/g, (_, seg) => ([...seg.matchAll(/\{(\w+)\}/g)].every((m) => vals[m[1]]) ? fill(seg) : ""))
    .replace(/\{(\w+)\}/g, (_, k) => (vals[k] ? shq(vals[k]) : ""))
    .replace(/\s+/g, " ")
    .trim();
}
function launchVals(cur) {
  const fresh = !cur.session;
  return {
    id: cur.session?.id || "",
    // A resumed Copilot / agy conversation, or the AI picked in New conversation.
    // The agent of a resumed conversation, Claude included: a launcher whose own default is
    // another agent (or odev's favorite_cli) would otherwise resume it with the wrong one.
    cli: cur.session ? cliFlag(cur.session.agent || "claude") : cur.draft.cli ? cliFlag(cur.draft.cli) : "",
    dirs: cur.draft.dirs.join(","),
    clip: cur.clipDir || "",
    net: cur.draft.net || "",
    settings: aiServerFlag(cur),
    model: cur.draft.model || "",
    yolo: cur.draft.yolo ? "-y" : "",
    db: fresh ? cur.draft.db || "" : "",
    version: fresh ? cur.draft.version || "" : "",
    prompt: fresh ? cur.draft.prompt?.trim() || "" : "",
  };
}
const launchLine = (cur) => renderLauncher(launcherFor(cur.draft.cwd), launchVals(cur));
const isDefaultLauncher = (cur) => launcherFor(cur.draft.cwd) === DEFAULT_LAUNCHER;

function argsFor(cur, { force = true } = {}) {
  // A task copied from Odoo, shown as a chat: its own command (`odev analysis --paste …`, taskArgs).
  if (!cur.session && cur.draft.odevArgs) {
    const [name, ...rest] = cur.draft.odevArgs;
    return force ? [name, "-f", ...rest] : [name, ...rest];
  }
  const args = force ? ["ai", "-f"] : ["ai"];
  // Every conversation is resumed with its own agent (Claude included: odev's favorite_cli may
  // be another one), through odev so it keeps its sandbox.
  if (cur.session) args.push("--cli", cliFlag(cur.session.agent || "claude"));
  if (!cur.session && cur.draft.cli) args.push("--cli", cliFlag(cur.draft.cli));
  if (cur.session) args.push("--resume", cur.session.id);
  if (cur.draft.dirs.length) args.push("-d", cur.draft.dirs.join(","));
  if (cur.clipDir) args.push("--clipboard", cur.clipDir);
  // The filter chosen for this conversation (New conversation), else odev's setting.
  if (cur.draft.net) args.push("--net-filter", cur.draft.net);
  const server = aiServerFlag(cur);
  if (server) args.push(server);
  if (cur.draft.model) args.push("--model", cur.draft.model);
  if (cur.draft.yolo) args.push("-y");
  // Asked for from the chat (chatRemoteControl), for this start only.
  if (cur.remote) args.push("--remote-control");
  // New conversations only: `odev ai [database] [-V version] [prompt]`.
  if (!cur.session) {
    if (cur.draft.db) {
      args.push(cur.draft.db);
      // Odesk already confirmed customer-data / neutralized databases in the wizard; with -f,
      // odev's default=False confirm would otherwise silently drop the database.
      if (!cur.draft.yolo) args.push("--allow-customer-data");
    }
    if (cur.draft.version) args.push("-V", cur.draft.version);
    if (cur.draft.prompt?.trim()) args.push(cur.draft.prompt.trim());
  }
  return args;
}

function openSession(s) {
  if (state.renaming) return;
  setPeek(false);
  if (state.terms.has(s.id)) return showSession(s);
  // Running in another window: bring that one forward rather than start it twice.
  invoke("pty_owner", { id: safeKey(s.id) })
    .catch(() => null)
    .then((owner) => (owner && owner !== WIN ? invoke("focus_window", { label: owner }) : showSession(s)));
}
function showSession(s) {
  state.tabSessions.set(s.id, s);
  state.current = { key: s.id, session: s, task: null, draft: { ...settingsFor(s.id), cwd: s.cwd || "" } };
  showCurrent();
  if (!state.terms.get(s.id)?.alive) launch();
}

function profileById(id) {
  return id ? state.profiles.find((p) => p.id === id) || null : null;
}

function normalizeProfilePath(p) {
  if (!p) return "";
  const s = shortPath(p.trim()).replace(/\/+/g, "/");
  return s.length > 1 ? s.replace(/\/+$/, "") : s;
}

/** The folder names of a path; a leading "" for the filesystem root. */
const pathSegments = (p) => p.split("/").filter((x, i) => x || i === 0);
/** `*` and `?` inside one folder name, as profiles.rs reads them. */
const globSegment = (pat, name) =>
  new RegExp(
    `^${pat
      .replace(/[.+^${}()|[\]\\]/g, "\\$&")
      .replace(/\*/g, ".*")
      .replace(/\?/g, ".")}$`,
  ).test(name);
/** Whether `target` is the folder `pat` names or one inside it; `**` spans any number of folders. */
function globPrefix(pat, target) {
  if (!pat.length) return true;
  if (pat[0] === "**") return globPrefix(pat.slice(1), target) || (!!target.length && globPrefix(pat, target.slice(1)));
  return !!target.length && globSegment(pat[0], target[0]) && globPrefix(pat.slice(1), target.slice(1));
}

/** The folders the profiles name outright (no wildcard), where their conversations can start. */
function profileFolders() {
  const roots = state.profiles.flatMap((p) => p.roots || []).map((r) => r.trim().replace(/\/+$/, ""));
  return [...new Set(roots.filter((r) => r.startsWith("/") && !/[*?]/.test(r)))];
}
function profileForCwd(cwd) {
  const target = normalizeProfilePath(cwd);
  if (!target || !state.profiles.length) return null;
  const segs = pathSegments(target);
  let best = null;
  let bestScore = -1;
  for (const profile of state.profiles) {
    for (const root of profile.roots || []) {
      const norm = normalizeProfilePath(root);
      if (!norm || !globPrefix(pathSegments(norm), segs)) continue;
      // The most specific root wins: a wildcard counts for less than a letter.
      const score = norm.length - (norm.match(/[*?]/g) || []).length;
      if (score > bestScore) {
        best = profile;
        bestScore = score;
      }
    }
  }
  return best;
}

const activeProfileObj = () => profileById(PROFILE_WIN || state.prefs.activeProfile);
const wizardProfile = () => (wiz.active && wiz.draft?.cwd ? profileForCwd(wiz.draft.cwd) : null);
/** The profile the window's colour and badge show: the new conversation's being set up, else the
 * open conversation's, else the one the list is filtered on. Not the filter first: a conversation
 * of another profile would wear that profile's colour. */
const effectiveProfile = () => wizardProfile() || state.currentProfile || activeProfileObj();
/** The profile id of conversation `s` ("" for none): the backend's, else its folder's. */
const sessionProfileId = (s) => profileById(s.profile)?.id || profileForCwd(s.cwd || s.last_cwd)?.id || "";
function sessionMatchesProfile(s, profile) {
  return !profile || sessionProfileId(s) === profile.id;
}

function renderProfileBadge() {
  const prof = effectiveProfile();
  // The sidebar's badge stands in for the switcher where there is none (a profile's or a
  // project's window): next to it, it would only repeat the tab already selected.
  const switcher = !$("#spaceWrap").hidden;
  // The header's badge, next to the tab bar's chip of the same profile, only repeats it.
  const bar = $("#tabbar");
  const chipped = !!prof && !!bar && !bar.hidden && $$(".tab-chip-n", bar).some((n) => n.textContent === prof.name);
  for (const id of ["#profileBadge", "#headProfileBadge"]) {
    const badge = $(id);
    if (!badge) continue;
    badge.hidden = !prof || (id === "#profileBadge" ? switcher : chipped);
    if (!prof) continue;
    badge.replaceChildren();
    const dot = el("span", "profile-dot");
    if (prof.accent) dot.style.background = prof.accent;
    badge.append(dot, document.createTextNode(prof.name));
    badge.title = (prof.roots || []).join(", ");
  }
}

/** A space of the header's menu: picked by a click, its other actions on a right-click. */
function spaceItem(id, label, accent, selected) {
  const btn = el("button", "space-item");
  btn.type = "button";
  btn.role = "menuitemradio";
  btn.setAttribute("aria-checked", String(selected));
  const dot = el("span", "profile-dot");
  // "All" is no space: a hollow dot, the colours belong to the spaces.
  if (accent) dot.style.background = accent;
  else dot.classList.add("all");
  btn.append(dot, el("span", "space-item-n", label));
  btn.onclick = () => {
    closeMenus();
    setActiveProfile(id);
  };
  if (id) {
    btn.title = T("profiles.menu_hint");
    btn.oncontextmenu = (e) => {
      e.preventDefault();
      closeMenus();
      showMenu(
        [
          [T("profiles.only", { name: label }), "", () => setActiveProfile(id), "eye"],
          [T("profiles.open_window"), "", () => openProfileWindow(id, label), "window"],
          "-",
          [T("profiles.edit"), "", () => openTab("profiles"), "user"],
        ],
        null,
        e.clientX,
        e.clientY,
      );
    };
  }
  return btn;
}

/** The spaces, filled when the menu opens: "All", each space (Ctrl+1…9 in this order), a new one. */
function fillSpaceMenu() {
  const cur = activeProfileObj()?.id || "";
  const add = el("button", "space-item add", T("profiles.add_tip"));
  add.type = "button";
  add.role = "menuitem";
  add.onclick = async () => {
    closeMenus();
    await openTab("profiles");
    $("#profileAdd").click();
  };
  $("#spaceMenu").replaceChildren(
    spaceItem("", T("profile.all"), "", cur === ""),
    ...state.profiles.map((p) => spaceItem(p.id, p.name, p.accent, cur === p.id)),
    el("div", "menu-sep"),
    add,
  );
}

/** The bar over the list shows the space picked, while there are spaces. */
function renderProfileSwitch() {
  const wrap = $("#spaceWrap");
  const on = state.profiles.length > 0 && !PROJECT && !PROFILE_WIN;
  wrap.hidden = !on;
  const prof = on ? activeProfileObj() : null;
  document.body.classList.toggle("profile-all", on && !prof);
  if (!on) return;
  const dot = $(".profile-dot", wrap);
  dot.style.background = prof?.accent || "";
  dot.classList.toggle("all", !prof);
  $(".space-name", wrap).textContent = prof ? prof.name : T("profile.all");
  if (!$("#spaceMenu").hidden) fillSpaceMenu();
}

/** Ctrl+1 is "All", Ctrl+2 the first space, and so on. */
function switchSpace(n) {
  if (!$("#spaceWrap").hidden && n <= state.profiles.length) setActiveProfile(n ? state.profiles[n - 1].id : "");
}

function setActiveProfile(id) {
  state.prefs.activeProfile = id || "";
  savePrefs();
  renderProfileSwitch();
  applyBrand();
  renderProfileBadge();
  renderList();
}

async function loadProfiles() {
  state.profiles = await call("list_profiles").catch(() => []);
  if (state.prefs.activeProfile && !activeProfileObj()) state.prefs.activeProfile = "";
  renderProfileSwitch();
  syncPrefControls();
  renderTabs();
  applyBrand();
  renderProfileBadge();
}

// ------------------------------------------------------------------ settings → profiles
let profileDrafts = [];
function profileField(labelText, control, cls = "", extra = null) {
  const wrap = el("div", `prof-field${cls ? ` ${cls}` : ""}`);
  const lbl = el("label");
  lbl.append(el("span", "", labelText));
  if (extra) lbl.append(extra);
  wrap.append(lbl, control);
  return wrap;
}

function profileHead(p, idx) {
  const head = el("div", "prof-head");
  const color = el("input", "prof-color");
  color.type = "color";
  color.title = T("profiles.accent");
  color.setAttribute("aria-label", T("profiles.accent"));
  color.value = /^#[0-9a-f]{6}$/i.test(p.accent || "") ? p.accent : "#714b67";
  color.oninput = () => (p.accent = color.value);

  const name = el("input", "input prof-name");
  name.placeholder = T("profiles.name");
  name.setAttribute("aria-label", T("profiles.name"));
  name.value = p.name || "";
  name.oninput = () => (p.name = name.value);

  const btn = (label, title, disabled, onclick) => {
    const b = el("button", "icon-btn", label);
    b.type = "button";
    b.title = title;
    b.setAttribute("aria-label", title);
    b.disabled = disabled;
    b.onclick = onclick;
    return b;
  };
  const swap = (j) => {
    [profileDrafts[j], profileDrafts[idx]] = [profileDrafts[idx], profileDrafts[j]];
    renderProfilesEditor();
  };
  const saved = p.id && profileById(p.id);
  head.append(
    color,
    name,
    btn("↗", T("profiles.open_window"), !saved, () => saved && openProfileWindow(saved.id, saved.name)),
    btn("↑", T("profiles.move_up"), idx === 0, () => swap(idx - 1)),
    btn("↓", T("profiles.move_down"), idx === profileDrafts.length - 1, () => swap(idx + 1)),
    btn("✕", T("profiles.delete"), false, () => (profileDrafts.splice(idx, 1), renderProfilesEditor())),
  );
  return head;
}

/** A part of a space's card: its title, a hint, then `body`. */
function profilePart(title, hint, body) {
  const box = el("div", "prof-roots");
  const lbl = el("div", "prof-sub");
  lbl.append(el("b", "", title), el("span", "hint", hint));
  box.append(lbl, body);
  return box;
}
/** Folders as chips, each with its ✕, then the button that adds some with the folder picker. */
function profileChips(list, empty, add) {
  const chips = el("div", "prof-chips");
  if (!list.length) chips.append(el("span", "hint", empty));
  list.forEach((dir, i) => {
    const chip = el("span", "prof-chip mono");
    chip.title = dir;
    const x = el("button", "prof-chip-x", "✕");
    x.type = "button";
    x.title = T("profiles.remove_folder");
    x.setAttribute("aria-label", `${T("profiles.remove_folder")} ${dir}`);
    x.onclick = () => (list.splice(i, 1), renderProfilesEditor());
    chip.append(el("span", "", dir), x);
    chips.append(chip);
  });
  const btn = el("button", "btn sm", T("profiles.add_folder"));
  btn.type = "button";
  btn.onclick = async () => (await add(await pickDirs())) && renderProfilesEditor();
  chips.append(btn);
  return chips;
}
/** Its folders: picked with the folder picker, a pattern only under Advanced. */
function profileRoots(p) {
  const add = (dirs) => {
    for (const dir of dirs) if (!p.roots.includes(dir)) p.roots.push(dir);
    return true;
  };
  return profilePart(
    T("profiles.roots"),
    T("profiles.roots_hint"),
    profileChips(p.roots, T("profiles.roots_empty"), add),
  );
}
/** Other folders its conversations can open, each checked as in a conversation's own. */
function profileDirs(p) {
  const chips = profileChips(p.dirs, T("spaces.dirs_empty"), (dirs) => addDirs(p.dirs, dirs));
  return profilePart(T("spaces.dirs"), T("spaces.dirs_hint"), chips);
}
/** The AI its new conversations start with: one chosen, or the last one started in it. */
function profileAgent(p) {
  const on = usableAgents();
  // An AI no longer installed or ticked still shows, to be changed.
  const shown = p.agent && !on.includes(p.agent) ? [...on, p.agent] : on;
  const seg = el("div", "seg");
  seg.role = "radiogroup";
  seg.setAttribute("aria-label", T("spaces.agent"));
  for (const [a, label] of [["", T("spaces.agent_last")], ...shown.map((x) => [x, AGENT_LABEL[x] || x])]) {
    const b = el("button", "", label);
    b.type = "button";
    b.role = "radio";
    b.setAttribute("aria-checked", String(a === (p.agent || "")));
    b.onclick = () => ((p.agent = a), renderProfilesEditor());
    seg.append(b);
  }
  return profilePart(T("spaces.agent"), T("spaces.agent_hint"), seg);
}

function profileToggle(label, checked, onchange, tip = "") {
  const row = el("label", "prof-toggle");
  const input = el("input", "switch");
  input.type = "checkbox";
  input.checked = checked;
  input.onchange = () => onchange(input.checked);
  if (tip) row.title = tip;
  row.append(input, el("span", "", label));
  return row;
}

/** What only a developer sets: the start command, the browser, the commit prompt, a folder
 * pattern. Closed, and says how many are set. */
function profileAdvanced(p) {
  const det = el("details", "prof-adv");
  const set = [p.launcher, p.browser, p.commit_prompt].filter((v) => (v || "").trim()).length;
  det.append(el("summary", "", set ? T("profiles.advanced_set", { n: set }) : T("profiles.advanced")));
  const field = (key, value, ph, onInput, area = false) => {
    const input = el(area ? "textarea" : "input", area ? "input" : "input mono");
    input.placeholder = ph;
    input.value = value || "";
    input.oninput = () => onInput(input.value);
    return profileField(T(key), input, area ? "full" : "");
  };
  const pattern = el("input", "input mono");
  pattern.placeholder = "~/work/*-odoo";
  pattern.onkeydown = (e) => {
    if (e.key !== "Enter" || !pattern.value.trim()) return;
    e.preventDefault();
    p.roots.push(pattern.value.trim());
    renderProfilesEditor();
  };
  const grid = el("div", "prof-grid");
  grid.append(
    field("profiles.launcher", p.launcher, T("profiles.launcher_ph"), (v) => (p.launcher = v)),
    field("profiles.browser", p.browser, T("profiles.browser_ph"), (v) => (p.browser = v)),
    profileField(T("profiles.pattern"), pattern, "full"),
    field(
      "profiles.commit_prompt",
      p.commit_prompt,
      T("profiles.commit_prompt_ph"),
      (v) => (p.commit_prompt = v),
      true,
    ),
  );
  det.append(grid);
  return det;
}

function renderProfilesEditor() {
  const list = $("#profilesList");
  if (!list) return;
  list.replaceChildren();
  if (!profileDrafts.length) {
    list.append(el("div", "prof-empty", T("profiles.empty")));
    return;
  }
  profileDrafts.forEach((p, idx) => {
    const card = el("div", "prof-card");
    card.style.setProperty("--grp", p.accent || "#714b67");
    card.append(
      profileHead(p, idx),
      profileRoots(p),
      profileAgent(p),
      profileDirs(p),
      profileToggle(T("profiles.odoo_features"), p.odoo_features !== false, (v) => (p.odoo_features = v)),
    );
    // Offered only once the command line authorized yolo; kept as it is otherwise.
    if (state.yoloOk)
      card.append(profileToggle(T("profiles.yolo"), !!p.yolo, (v) => (p.yolo = v), T("profiles.yolo_tip")));
    card.append(profileAdvanced(p));
    list.append(card);
  });
}

/** A profile as the editor holds it; the same from the file, after a save or new. */
const profileDraft = (p) => ({
  id: p.id || "",
  name: p.name || "",
  roots: [...(p.roots || [])],
  launcher: p.launcher || "",
  accent: p.accent || "#714b67",
  odoo_features: p.odoo_features !== false,
  commit_prompt: p.commit_prompt || "",
  browser: p.browser || "",
  yolo: !!p.yolo,
  agent: p.agent || "",
  dirs: [...(p.dirs || [])],
});

async function loadProfilesEditor() {
  const err = $("#profilesError");
  if (err) err.hidden = true;
  const loaded = await call("list_profiles").catch(() => state.profiles);
  profileDrafts = loaded.map(profileDraft);
  renderProfilesEditor();
}

$("#profileAdd").onclick = () => {
  profileDrafts.push(profileDraft({}));
  renderProfilesEditor();
  const inputs = $$("#profilesList .prof-name");
  inputs[inputs.length - 1]?.focus();
};

$("#saveProfiles").onclick = async () => {
  const err = $("#profilesError");
  if (err) err.hidden = true;
  const payload = profileDrafts.map((p) => ({
    id: (p.id || "").trim(),
    name: (p.name || "").trim(),
    roots: (p.roots || []).map((s) => s.trim()).filter(Boolean),
    launcher: (p.launcher || "").trim() || null,
    accent: (p.accent || "").trim() || null,
    odoo_features: p.odoo_features !== false,
    commit_prompt: (p.commit_prompt || "").trim() || null,
    browser: (p.browser || "").trim() || null,
    yolo: !!p.yolo,
    agent: p.agent || null,
    dirs: [...(p.dirs || [])],
  }));
  try {
    const saved = await invoke("save_profiles", { profiles: payload });
    profileDrafts = saved.map(profileDraft);
    await loadProfiles();
    syncCurrentProfile(state.current);
    renderProfilesEditor();
    renderList();
    refresh();
    toast(T("profiles.saved"));
  } catch (e) {
    if (err) {
      err.textContent = String(e);
      err.hidden = false;
    }
  }
};

function setCurrentProfile(profile) {
  state.currentProfile = profile || null;
  document.body.dataset.profile = state.currentProfile?.id || "";
  applyBrand();
  renderProfileBadge();
}

function syncCurrentProfile(cur) {
  if (!cur || cur.task) return setCurrentProfile(null);
  const cwd = cur.draft?.cwd || cur.session?.cwd || cur.session?.last_cwd || "";
  const direct = profileById(cur.session?.profile) || profileForCwd(cwd);
  if (direct) return setCurrentProfile(direct);
  if (!cwd) return setCurrentProfile(null);
  setCurrentProfile(null);
  const key = cur.key;
  invoke("resolve_profile", { cwd })
    .then((profile) => {
      if (state.current?.key === key) setCurrentProfile(profile);
    })
    .catch(() => {});
}

function showCurrent() {
  const cur = state.current;
  wiz.active = false;
  syncCurrentProfile(cur);
  endHeaderRename(false);
  syncHeader(cur);
  showPanel(state.prefs.panels?.[cur.key]);
  // The docked source control follows the conversation shown (the same one: read again only,
  // the commit message being typed is kept).
  if (dockOpen()) gitp.conv && gitp.root === (curCwd() || null) ? gitRefresh() : openGitPanel();
  if (filesDockOpen()) refreshFilesPanel();
  else refreshFileMarks();
  updateGitButton();
  updateFilesButton();
  updateStatus();
  syncConvBar();
  // Tasks and not-yet-saved conversations do not replace the conversation to reopen.
  if (cur.session && !PROJECT && state.prefs.lastOpen !== cur.session.id) rememberOpen(cur.session.id);
  showTerm(cur);
  revealInList(cur);
  renderTermSecGate();
}

/** Header of the conversation shown: title, pills and the buttons that depend on it. */
function syncHeader(cur) {
  refreshQuota();
  $("#ttl").textContent = cur.task ? cur.task.title : cur.session ? cur.session.title : T("head.new");
  $("#renameBtn").hidden = !cur.session || !isClaude(cur.session);
  $("#yoloPill").hidden = !(
    state.yoloOk &&
    !cur.task &&
    (cur.draft.yolo || yoloFor(cur.draft.cwd || cur.session?.cwd))
  );
  $("#instrBtn").disabled = !!cur.task;
  $("#addFileBtn").disabled = !!cur.task;
  $("#filesBtn").disabled = !!cur.task;
  $("#relaunch").disabled = !state.terms.has(cur.key);
  updateFilesButton();
  agentsSwitched();
  $("#dirsPop").hidden = true;
}

/** Show the terminal of `cur` alone, each hidden one keeping where it was scrolled to. */
function showTerm(cur) {
  // The same one drawn again: the cursor stays in the bottom panel if the user is there.
  const stay = state.terms.get(cur.key)?.el.hidden === false && !!bpInUse();
  for (const [k, t] of state.terms) {
    if (!t.el.hidden && k !== cur.key) {
      t.scrollLine = t.term.scrollAnchor().line;
    }
    t.el.hidden = k !== cur.key;
  }
  wiz.active = false;
  $("#empty").hidden = state.terms.has(cur.key);
  const t = state.terms.get(cur.key);
  if (!t) return;
  if (t.deferred) {
    // Reopened at start without running: it starts now that it is wanted.
    t.deferred = false;
    launch(cur);
  }
  acknowledgeTerm(t, cur.key);
  if (!translucent()) setGpu(t.term, true);
  requestAnimationFrame(() => focusTerm(t, stay));
}

/** Dismiss the desktop notification still shown for tab `key` (and its pre-adoption key, if any). */
function clearTabNotif(key, t) {
  const keys = new Set([key, t?.key, t?.respawnKey].filter(Boolean));
  for (const k of keys) invoke("clear_notif", { key: k }).catch(() => {});
}

/** Opening a tab acknowledges its notification: the bell does not stay lit once viewed. */
function acknowledgeTerm(t, key = "") {
  if (!t.waiting && !t.notified) return;
  t.waiting = false;
  t.rang = false;
  t.notified = false;
  clearTabNotif(key, t);
  updateStatusbar();
}

function focusTerm(t, stay = false) {
  // Restore scroll before fit(): WebKitGTK resets viewportY to 0 while hidden, so fitting first
  // would snapshot savedLine = 0 and schedule a rAF that scrolls the terminal back to the top.
  if (t.scrollLine == null) t.term.scrollToBottom();
  else t.term.scrollToLine(Math.min(t.scrollLine, t.term.buffer.active.baseY));
  t.fit.fit();
  t.term.refresh(0, t.term.rows - 1);
  if (!stay) focusKeepScroll(t.term);
}
/** xterm's focus() lets WebKitGTK scroll the viewport to its top, where the helper textarea sits:
 * a terminal read higher up (a selection, say) jumped away from what the user was looking at. */
function focusKeepScroll(term) {
  // A chat over it has put its own focus() on the terminal: its box, not the terminal hidden below.
  if (term.textarea && !Object.hasOwn(term, "focus")) term.textarea.focus({ preventScroll: true });
  else term.focus();
}

/** Shown from a tab, Ctrl+Tab or elsewhere: the list follows, as VS Code's explorer does. */
function revealInList(cur) {
  const reveal = cur.key !== revealedKey;
  revealedKey = cur.key;
  if (reveal) unfoldTo(cur.key);
  renderList();
  if (reveal) $("#convs .conv[aria-selected='true']")?.scrollIntoView({ block: "nearest" });
}

/** Last conversation the list was brought to: a group folded by hand afterwards stays folded. */
let revealedKey = null;
/** Unfold the groups holding conversation (or task) `key`: its own and the ones above it. */
function unfoldTo(key) {
  let main = null;
  let space = null;
  let found = null;
  for (const g of groups()) {
    if (g.main) main = g;
    if (g.space) space = g;
    if (g.main || g.space || g.parent) continue;
    if ([...g.items].some((x) => (g.task ? x.key : x.id) === key)) {
      found = g;
      break;
    }
  }
  if (!found) return;
  // Tasks and Active come before Main, Pinned before the groups: none of them is inside.
  const active = found.under === "active" && "active";
  const keys = [found.key, active, main?.key, space?.key].filter(Boolean);
  const folded = keys.filter((k) => state.prefs.collapsed[k]);
  if (!folded.length) return;
  for (const k of folded) delete state.prefs.collapsed[k];
  if (space && folded.includes(space.key)) foldOtherSpaces(space.key);
  savePrefs();
}
/** One space open at a time (Settings → the list): opening `key` folds the other spaces. */
function foldOtherSpaces(key) {
  if (!state.prefs.spaceAccordion) return;
  for (const g of groups()) {
    if (!g.space || g.key === key || state.prefs.collapsed[g.key]) continue;
    forgetShown(g);
    state.prefs.collapsed[g.key] = true;
  }
}

function rememberOpen(id) {
  state.prefs.lastOpen = id;
  savePrefs();
}
/**
 * Keep the conversations running in this window in the preferences, to reopen them all at the
 * next start. Not before that start's own reopening has read them: the empty list of a window
 * just opened would overwrite them. New conversations (no session file yet) and tasks are left out.
 */
let openSetReady = false;
function rememberOpenSet() {
  if (PROJECT || !openSetReady) return;
  const ids = [...state.terms.entries()]
    // A tab reopened at start waits for its click (deferred): it is still open, and kept.
    .filter(([k, t]) => (t.alive || t.deferred) && !k.startsWith("task-") && !k.startsWith("new-"))
    .map(([k]) => k);
  if (JSON.stringify(ids) === JSON.stringify(state.prefs.openIds || [])) return;
  state.prefs.openIds = ids;
  savePrefs();
}
/**
 * Reopen the conversations running at quit, the one that was shown last, so that it is the one
 * on screen, even when they are not in the first page of the list.
 */
async function reopenLast() {
  const last = state.prefs.lastOpen;
  const ids = [...new Set([...(state.prefs.openIds || []).filter((id) => id !== last), last].filter(Boolean))];
  let items = state.sessions;
  const missing = ids.filter((id) => !items.some((x) => x.id === id));
  // Those older than the first page, alone: the whole list would read every conversation.
  if (missing.length) items = items.concat(await invoke("sessions_by_id", { ids: missing }).catch(() => []));
  try {
    const curs = ids
      .map((id) => items.find((x) => x.id === id))
      .filter((s) => s && !state.terms.has(s.id))
      .map((s) => ({ key: s.id, session: s, task: null, draft: { ...settingsFor(s.id), cwd: s.cwd || "" } }));
    if (!curs.length || !$("#setup").hidden) return;
    // Something opened meanwhile (a click during the start) stays on screen; else the last shown.
    const shown = state.current ? null : curs.at(-1);
    if (shown) state.current = shown;
    // All the tabs at once, in their order (each terminal is added before launch's first wait),
    // rather than one after the other, each shown in turn while it starts.
    const runs = curs.map((c) => launch(c, c !== shown));
    for (const [k, t] of state.terms) t.el.hidden = k !== state.current.key;
    if (shown) showCurrent();
    document.body.classList.remove("starting");
    openSetReady = true;
    rememberOpenSet();
    await Promise.allSettled(runs);
    preScanDeferred(curs.filter((c) => c !== shown));
  } finally {
    document.body.classList.remove("starting");
    openSetReady = true;
    rememberOpenSet();
  }
}

function updateStatus() {
  const t = state.current && state.terms.get(state.current.key);
  $("#stopBtn").hidden = !t?.alive || !!state.current?.task;
  const pill = $("#status");
  // Only an ended session is worth a badge: an open one is running by definition.
  pill.hidden = !t || t.alive || t.deferred;
  if (t) {
    pill.textContent = t.alive ? T("conv.running") : t.starting ? T("conv.starting") : T("conv.ended");
    pill.className = `pill ${t.alive || t.starting ? "ok" : "off"}`;
  }
  updateStatusbar();
}

/** An xterm.js terminal in a new box appended to `parent`. */
/** Give the left margin half of the room left over beside the grid (see createTerminal). */
function balanceMargins(term) {
  const xt = term.element;
  const screen = xt?.querySelector(".xterm-screen");
  if (!screen || !xt.clientWidth) return;
  const cs = getComputedStyle(xt);
  const pad = parseFloat(cs.paddingLeft) + parseFloat(cs.paddingRight);
  const vp = xt.querySelector(".xterm-viewport");
  // A classic scroll bar takes real room; an overlay one (GTK, macOS) takes none.
  const bar = vp ? vp.offsetWidth - vp.clientWidth : 0;
  // The grid's width from its columns: right after a fit that widened it (the list hidden), the
  // screen element still has its former width until the renderer's next frame, and the whole
  // gap went to the left margin, leaving an empty band beside the terminal.
  const cell = term._core?._renderService?.dimensions?.css?.cell?.width;
  const grid = cell ? cell * term.cols : screen.getBoundingClientRect().width;
  const spare = xt.clientWidth - pad - bar - grid;
  if (spare > 1) xt.style.paddingLeft = `${parseFloat(cs.paddingLeft) + Math.floor(spare / 2)}px`;
}
/** Size the scroll area and its position again from the buffer. Output written while the terminal
 * was hidden (another tab shown) was measured at a height of 0: back on screen, the scroll area
 * stayed too short and at the wrong place, with no scroll bar and no way down, until a key moved
 * the terminal to its bottom. xterm only measures again when the buffer grows, which a full
 * scrollback or an idle program never does. */
function syncScrollArea(term) {
  const vp = term._core?.viewport;
  if (!vp || !term.element?.offsetParent) return;
  if (typeof vp._innerRefresh === "function") vp._innerRefresh();
  else vp.syncScrollArea?.(true);
}
/**
 * Where the reader wants the terminal to stay: at the bottom, or on a line they scrolled to.
 * Leaving full screen or moving the window to another screen makes WebKitGTK reset the scroll
 * area to 0, which xterm takes for a scroll to the top: reading the buffer at fit time then sent
 * every conversation to its first line. Only the reader's own wheel, keys or pointer move the
 * anchor away from the bottom; any other scroll counts only when it lands at the bottom.
 */
function trackScrollAnchor(box, term) {
  const anchor = { atBottom: true, line: null };
  let lastInput = 0;
  let held = false;
  const input = () => (lastInput = performance.now());
  box.addEventListener("wheel", input, { capture: true, passive: true });
  box.addEventListener("keydown", input, true);
  box.addEventListener(
    "pointerdown",
    () => {
      held = true;
      input();
      window.addEventListener("pointerup", () => (held = false), { capture: true, once: true });
    },
    true,
  );
  box.addEventListener("pointermove", () => held && input(), true);
  const sample = () => {
    const buf = term.buffer.active;
    const atBottom = buf.viewportY >= buf.baseY - 1;
    if (!atBottom && !held && performance.now() - lastInput > 800) return;
    anchor.atBottom = atBottom;
    anchor.line = atBottom ? null : buf.viewportY;
  };
  // Keys and output fire onScroll; the wheel and the scroll bar only scroll the page, which xterm
  // reads in its own listener: sample once it has.
  term.onScroll(sample);
  box.addEventListener("scroll", () => setTimeout(sample), true);
  return anchor;
}
/** Settings → Conversations → Copy what I select: `read` gives the selection made in `box`, once the
 * button is released, wherever it is. */
function copyOnSelect(box, read) {
  box.addEventListener(
    "mousedown",
    (e) => {
      if (e.button !== 0 || !state.prefs.copyOnSelect || e.target.closest("input, textarea, button")) return;
      const before = read();
      const done = () =>
        setTimeout(() => {
          const text = read();
          if (text.trim() && text !== before) copyText(text, T("copy.done"));
        });
      window.addEventListener("mouseup", done, { once: true, capture: true });
    },
    true,
  );
}
function createTerminal(parent) {
  const box = el("div", "term");
  parent.append(box);
  copyOnSelect(box, () => term.getSelection() || "");
  // A right-click clears xterm's selection before the menu opens (and goes to the program when it
  // tracks the mouse): the selection is kept aside, and the click stays for the menu.
  box.addEventListener(
    "mousedown",
    (e) => {
      if (e.button !== 2) return;
      box.rightSel = term.getSelection() || "";
      e.stopPropagation();
      // As xterm does for its own clicks: the focus stays in the terminal, or the program is
      // told it lost it, and WebKit runs its own right-click handling on the page.
      e.preventDefault();
    },
    true,
  );
  // When the program tracks the mouse (Claude Code in full screen), xterm reports every move to
  // it as typing, and typing clears the selection: a Shift+drag selection vanished as soon as
  // the pointer moved toward the right-click. Moves are not reported while a selection is shown.
  box.addEventListener(
    "mousemove",
    (e) => {
      if (!e.buttons && term.hasSelection() && term.modes.mouseTrackingMode !== "none") e.stopPropagation();
    },
    true,
  );
  const term = new Terminal({
    ...termOptions(),
    fontWeightBold: "600",
    cursorInactiveStyle: "outline",
    allowProposedApi: true,
    allowTransparency: true,
    customGlyphs: true,
    drawBoldTextInBrightColors: false,
    scrollback: 10000,
  });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  // The fit addon floors the column count and leaves the remainder, plus the room it keeps for a
  // scroll bar that overlay scroll bars never draw, all on the right: the right margin looked
  // twice the left one. Every fit (whoever calls it) now splits that remainder between both sides.
  const rawFit = fit.fit.bind(fit);
  let fitRaf = 0;
  const anchor = trackScrollAnchor(box, term);
  term.scrollAnchor = () => ({ ...anchor });
  fit.fit = () => {
    const { atBottom, line: savedLine } = anchor;
    const xt = term.element;
    if (xt) xt.style.paddingLeft = "";
    rawFit();
    balanceMargins(term);
    if (atBottom) term.scrollToBottom();
    else if (savedLine != null) term.scrollToLine(Math.min(savedLine, term.buffer.active.baseY));
    syncScrollArea(term);
    // Re-sync on the next frame, after xterm's deferred viewport sync and WebKit layout settle
    // (closing a sidebar or the bottom terminal otherwise leaves scrollTop stale).
    cancelAnimationFrame(fitRaf);
    fitRaf = requestAnimationFrame(() => {
      if (box.hidden) return;
      syncScrollArea(term);
      if (atBottom) term.scrollToBottom();
      else if (savedLine != null) term.scrollToLine(Math.min(savedLine, term.buffer.active.baseY));
      term.refresh(0, term.rows - 1);
    });
  };
  // Emoji and CJK take two cells, as Claude Code expects.
  try {
    term.loadAddon(new Unicode11Addon.Unicode11Addon());
    term.unicode.activeVersion = "11";
  } catch {
    /* default widths */
  }
  // Links (OSC 8 ones and plain URLs, Ctrl+click as in other terminals) open in the default
  // browser: xterm's own handler asked for a confirmation and opened them in the app's webview.
  const openLink = (e, uri) => {
    if (e.button === 0 && (e.ctrlKey || e.metaKey)) openUrl(uri).catch((err) => toastError(err));
  };
  // The link under the pointer, for the right-click menu (see linkEntries).
  const hover = (e, uri) => (box.hoverLink = uri);
  const leave = () => (box.hoverLink = null);
  term.options.linkHandler = { activate: openLink, hover, leave, allowNonHttpProtocols: false };
  term.registerLinkProvider({
    provideLinks(y, done) {
      const line = term.buffer.active.getLine(y - 1)?.translateToString(true) || "";
      const links = [];
      for (const m of line.matchAll(/https?:\/\/[^\s"'<>`]+[^\s"'<>`.,;:!?)\]]/g))
        links.push({
          text: m[0],
          range: { start: { x: m.index + 1, y }, end: { x: m.index + m[0].length, y } },
          activate: openLink,
          hover,
          leave,
        });
      done(links.length ? links : undefined);
    },
  });
  term.open(box);
  ownImeText(term, box);
  setGpu(term, !translucent());
  term.attachCustomKeyEventHandler((e) => {
    // xterm sends a bare CR for Shift/Ctrl+Enter, the same as Enter: they send ESC CR instead,
    // the new line Claude Code expects (what its /terminal-setup binds Shift+Enter to).
    if (e.key === "Enter" && (e.shiftKey || e.ctrlKey) && !e.altKey && !e.metaKey) {
      if (e.type === "keydown") term.input("\x1b\r");
      e.preventDefault();
      return false;
    }
    return terminalKeyFilter(e);
  });
  // WebKitGTK can drop focus from xterm's hidden textarea on paste (e.g. context menu):
  // restore focus right away so the first Enter is never swallowed.
  // Capture: xterm's textarea stops the paste event from reaching its parent.
  // Not over a question just opened about that paste, nor from a field of the chat drawn over it.
  const back = () => requestAnimationFrame(() => overlayOpen() || term.focus());
  box.addEventListener("paste", (e) => inChat(e) || back(), true);
  // xterm sends a typed Ctrl+V as ^V: nothing is pasted in a shell, and Claude Code only looks for
  // an image then ("No image found in the clipboard"). Kept from xterm's textarea but not prevented,
  // the key becomes the webview's own paste, which xterm reads. Not readClip: on GNOME, wl-paste
  // opens a window to read the clipboard, which takes the keyboard focus away from Odesk until a click.
  box.addEventListener(
    "keydown",
    (e) => {
      if (inChat(e) || !e.ctrlKey || e.shiftKey || e.altKey || e.metaKey || e.key.toLowerCase() !== "v") return;
      e.stopPropagation();
    },
    true,
  );
  return { term, fit, box };
}

/** How long after the user's last key or click in a terminal its program may copy (OSC 52). */
const OSC52_GRACE_MS = 5000;

/** Linux: text the input method commits (IBus on X11 handles every key, é included) is sent by
 * Odesk, once, whatever order the events come in. xterm read it back from its hidden textarea at
 * positions that go stale with IBus: letters were lost, then sent again with every new one (é, éé,
 * ééé). A key xterm sends itself (term.onKey) comes back as the same input right after: skipped. */
function ownImeText(term, box) {
  if (!/Linux/.test(navigator.userAgent)) return;
  const ta = term.textarea;
  let composing = false;
  let sentByXterm = null;
  term.onKey(({ key }) => (sentByXterm = { key, at: performance.now() }));
  // Capture on the box runs before xterm's own listeners on the textarea: they never see these.
  const mine = (e) => e.target === ta && (e.stopPropagation(), true);
  const clear = () => setTimeout(() => composing || (ta.value = ""));
  box.addEventListener("compositionstart", (e) => mine(e) && (composing = true), true);
  box.addEventListener("compositionupdate", mine, true);
  box.addEventListener("compositionend", (e) => mine(e) && ((composing = false), clear()), true);
  // 229: a key the input method took. xterm would diff the textarea for it.
  box.addEventListener("keydown", (e) => e.keyCode === 229 && mine(e), true);
  box.addEventListener(
    "input",
    (e) => {
      const typed = e.inputType === "insertText" || e.inputType === "insertFromComposition";
      if (!typed && !/CompositionText$/.test(e.inputType)) return; // pastes, deletions: xterm's
      if (!mine(e) || !typed || !e.data) return;
      const echo = sentByXterm?.key === e.data && performance.now() - sentByXterm.at < 50;
      sentByXterm = null;
      if (!echo) term.input(e.data);
      clear();
    },
    true,
  );
}

/** One copied picture's path or file:// URI (see clip_image_file). */
const IMAGE_PATH = /^(file:\/\/)?\/[^\n]*\.(png|jpe?g|gif|webp|bmp)$/i;

/** The clipboard for the terminal's Paste menu: { text, image } (see paste_text, which reads it
 * outside the webview: WebKit's readText may ask for a confirmation click). The webview's own
 * when that fails. */
function readClip() {
  return invoke("paste_text")
    .catch(() => navigator.clipboard.readText().then((text) => ({ text, image: false })))
    .catch(() => (toast(T("paste.failed"), true), { text: "", image: false }));
}

/** An event of the chat drawn over a conversation's terminal, in the same box: the terminal's own
 * keys, paste and menu leave it to the chat. */
const inChat = (e) => !!e.target.closest?.(".cv");
async function ensureTerm(key, onExit) {
  let t = state.terms.get(key);
  if (t) {
    t.term.reset();
    return t;
  }
  const { term, fit, box } = createTerminal($("#terms"));
  t = { term, fit, el: box, alive: false, unlisten: [] };
  state.terms.set(key, t);
  // Not gated on t.alive: the program asks for the cursor position (CPR) as it starts, before
  // pty_spawn has returned, and complains when the answer never comes.
  // Middle-click pastes the primary selection; on Linux WebKitGTK hands it to the terminal twice
  // (as a paste and as an input). Right after a middle-click, the same text again is dropped.
  box.addEventListener("mousedown", (e) => {
    if (e.button === 1) t.midClick = { at: Date.now(), data: null };
  });
  // An image (a screenshot): Ctrl+V, for Claude Code to read it from the clipboard.
  // In the sandbox, the agent reads the image Odesk saved in the conversation's clipboard folder.
  const sendImageKey = async () => {
    if (t.exited) return;
    if (t.clipDir) await invoke("clip_stage", { folder: t.clipDir }).catch(() => false);
    invoke("pty_write", { id: safeKey(t.respawnKey || key), data: "\x16" }).catch(() => {});
  };
  // A copied image file comes as its path, which the agent cannot open: Odesk puts the image
  // itself on the clipboard (clip_image_file) and hands it over as Ctrl+V.
  const pasteText = async (text) => {
    // What is pasted here goes to the AI, but in the terminal of a command (a fix, an update).
    const found = state.tasks.some((x) => x.key === key) ? [] : findSecrets(text, true);
    if (found.length && !(await secretMayGo(found, "paste"))) return;
    return IMAGE_PATH.test(text.trim())
      ? invoke("clip_image_file", { text })
          .catch(() => false)
          .then((done) => (done ? sendImageKey() : term.paste(text)))
      : term.paste(text);
  };
  const paste = () =>
    readClip().then((clip) => {
      term.focus();
      if (clip.image) sendImageKey();
      else if (clip.text) return pasteText(clip.text);
    });
  // Capture: xterm's textarea stops the paste event from reaching its parent. With no text,
  // xterm would still send an empty bracketed paste, which Claude Code also takes as "read
  // the clipboard's image": kept from xterm, or the image is pasted twice.
  box.addEventListener(
    "paste",
    (e) => {
      const text = e.clipboardData?.getData("text/plain");
      if (inChat(e) || (text && !IMAGE_PATH.test(text.trim()) && !findSecrets(text, true).length)) return;
      e.stopPropagation();
      if (text) e.preventDefault(); // else typed in xterm's textarea while the question is open
      if (text) pasteText(text);
      else sendImageKey();
    },
    true,
  );
  // The webview's own menu copies the page's selection, and xterm's is not one: nothing was copied.
  box.addEventListener("contextmenu", async (e) => {
    if (inChat(e)) return;
    e.preventDefault();
    e.stopPropagation();
    const sel = term.getSelection() || box.rightSel;
    const link = linkEntries(box.hoverLink);
    const picked = link.length || !sel ? link : await pickedEntries(sel, null);
    showMenu(
      [
        ...picked,
        sel && [T("term.copy"), "", () => copyText(sel, T("copy.done")), "copy"],
        sel && [T("term.run"), "", () => runSelection(sel), "play"],
        [T("term.paste"), "", paste, "paste"],
        [T("term.select_all"), "", () => (term.selectAll(), term.focus()), "select"],
      ],
      null,
      e.clientX,
      e.clientY,
    );
  });
  term.onData((data) => {
    if (t.exited) return;
    const mid = t.midClick;
    if (mid && data.length > 1) {
      // The paste, then at once its copy: only that one copy goes.
      if (mid.data === data && Date.now() - mid.dataAt < 150) {
        t.midClick = null;
        return;
      }
      if (!mid.data && Date.now() - mid.at < 1000) Object.assign(mid, { data, dataAt: Date.now() });
      else t.midClick = null;
    }
    if (t.alive) {
      t.notified = false;
      setWaiting(t, false);
    }
    invoke("pty_write", { id: safeKey(t.respawnKey || key), data }).catch(() => {});
  });
  // Colour queries (OSC 10 / 11 "?"): Claude Code picks its light or dark theme from the answer.
  const answerColor = (n, which) => (data) => {
    if (data !== "?") return false;
    const rgb = rgbOf(termTheme()[which]);
    const c = rgb.map((x) => x.toString(16).padStart(2, "0").repeat(2)).join("/");
    invoke("pty_write", { id: safeKey(t.respawnKey || key), data: `\x1b]${n};rgb:${c}\x1b\\` }).catch(() => {});
    return true;
  };
  term.parser.registerOscHandler(10, answerColor(10, "foreground"));
  term.parser.registerOscHandler(11, answerColor(11, "background"));
  // Copy asked by the program (OSC 52 "c;<base64>"): Claude Code copies a selection this way.
  // The webview may refuse a copy that no click started: the system clipboard tool then does it.
  // Only right after the user acted in this terminal (a selection, /copy): the AI writing the
  // clipboard on its own would put there what the user pastes next, a command among others.
  for (const type of ["keydown", "mousedown", "mouseup"]) {
    box.addEventListener(type, () => (t.actedAt = Date.now()), true);
  }
  term.parser.registerOscHandler(52, (data) => {
    const b64 = data.slice(data.indexOf(";") + 1);
    if (!b64 || b64 === "?") return true;
    if (Date.now() - (t.actedAt || 0) > OSC52_GRACE_MS) {
      if (Date.now() - (t.copyRefusedAt || 0) > OSC52_GRACE_MS) toast(T("term.copy_refused"), true);
      t.copyRefusedAt = Date.now();
      return true;
    }
    let text;
    try {
      text = new TextDecoder().decode(Uint8Array.from(atob(b64), (c) => c.charCodeAt(0)));
    } catch {
      return true;
    }
    copyText(text);
    return true;
  });
  term.onResize(({ cols, rows }) => invoke("pty_resize", { id: safeKey(key), cols, rows }).catch(() => {}));
  // After a resize (tab bar shown, list hidden…), refit and re-sync scroll/repaint.
  new ResizeObserver(() => {
    if (!box.hidden) fit.fit();
  }).observe(box);
  t.unlisten.push(
    await listen(`pty-data-${safeKey(key)}`, (e) => {
      term.write(e.payload);
      watchActivity(t.key || key, t, e.payload.length);
      // Tasks (fixes, updates, feeder) keep their output for the history.
      if (key.startsWith("task-") && (t.log || "").length < HIST_OUT_CAP) t.log = (t.log || "") + e.payload;
    }),
  );
  // Claude Code asks for attention with a bell or an OSC 9 / 777 notification. OSC 9;4 is a
  // progress report (Ghostty's), not a notification.
  term.onBell(() => attention(t.key || key, t));
  term.parser.registerOscHandler(9, (data) => (/^4;/.test(data) || attention(t.key || key, t), true));
  term.parser.registerOscHandler(777, (data) => (/^notify;/.test(data) && attention(t.key || key, t), true));
  t.unlisten.push(
    await listen(`pty-exit-${safeKey(key)}`, () => {
      t.alive = false;
      t.exited = true;
      t.waiting = false;
      t.rang = false;
      t.notified = false;
      onExit(t);
      if (state.current && state.terms.get(state.current.key) === t) updateStatus();
      renderList();
    }),
  );
  return t;
}

/**
 * Start `cur` in its terminal. In the `background` (the start's reopening), it is not shown and
 * not run either: its tab waits to be clicked, which starts it (see showCurrent), so that opening
 * Odesk does not boot a dozen agents at once.
 */
const launching = new Map(); // conversation → settled once its start is over
async function launch(cur = state.current, background = false) {
  const key = cur.key;
  // One start at a time per conversation: opening a deferred tab both wakes it (showCurrent) and
  // starts it (showSession), which scanned and spawned it twice.
  if (launching.has(key)) return;
  let over;
  launching.set(key, new Promise((done) => (over = done)));
  try {
    await launchOnce(cur, background);
  } finally {
    launching.delete(key);
    over();
  }
}
/** Start the agent of `cur`: as a chat, with odev ai in its terminal, or with the folder's own
 * command (Settings → Advanced). Returns the command line, for the record. */
async function startAgent(key, cur, run, t, cwd, scannedDirs) {
  const blocker = state.prefs.chatView && chatBlocker(cur);
  if (blocker) t.term.write(`\x1b[90m${blocker}\x1b[0m\r\n`);
  // For this start only: the next one (Restart) is a chat again.
  delete cur.asTerminal;
  delete cur.remote;
  if (run.asTerminal) t.term.write(`\x1b[90m${T(run.remote ? "term.remote_on" : "term.as_terminal")}\x1b[0m\r\n`);
  if (wantsChat(run)) return chatStart(key, t, run, cwd, scannedDirs);
  const size = { cwd: cur.draft.cwd || null, cols: t.term.cols, rows: t.term.rows };
  if (isDefaultLauncher(cur))
    return call("pty_spawn", {
      id: safeKey(key),
      args: argsFor(run, { force: scannedDirs.length > 0 }),
      scannedDirs,
      ...size,
    });
  return call("pty_spawn_template", {
    id: safeKey(key),
    template: launcherFor(cur.draft.cwd),
    vals: launchVals(run),
    lang: getLang(),
    ...size,
  });
}
/** Two reports on different folders as one: findings win, then whatever kept a scan from being clean. */
function mergeScans(a, b) {
  if (!a || !b) return a || b;
  const both = [a, b];
  const status = both.find((r) => r.status === "findings") || both.find((r) => r.status !== "clean") || a;
  const all = (k) => both.flatMap((r) => r[k] || []);
  const found = { findings: all("findings"), aside: all("aside") };
  return { status: status.status, scanned: all("scanned"), failed: all("failed"), ...found };
}
/** Run or reuse the pre-launch secret scan for `folders`; returns the scanned dirs or `null` if cancelled.
 * What New conversation checked, and the user's answer to it, stand: only the folders added since (the
 * attached documents') are checked, and asked about if something is found there. */
async function prepareScan(key, cur, run, t, folders) {
  if (state.prefs.scanMode === "off") return [];
  const preScan = cur.draft?.preScan;
  const left = folders.filter((d) => d && !preScan?.paths.includes(d));
  if (preScan?.allowed) run.draft.allowSecrets = true;
  if (left.length || !preScan) {
    // The scan can take a while on big folders: say so rather than leave an empty terminal.
    t.term.write(`\x1b[90m${T("term.checking")}\x1b[0m\r\n`);
    chatScanning(key);
    const gate = await secretsGate(key, left);
    if (!gate) {
      chatDropEarly(key);
      t.term.write(`\x1b[33m${T("sec.cancelled")}\x1b[0m\r\n`);
      updateStatus();
      $("#relaunch").disabled = false;
      return null;
    }
    if (gate === "override") run.draft.allowSecrets = true;
  }
  if (preScan) {
    secrets.reports.set(key, mergeScans(preScan.report, left.length ? secrets.reports.get(key) : null));
    renderTabs();
    renderSecrets();
  }
  const report = secrets.reports.get(key);
  writeScanOutcome(t, report, !!run.draft.allowSecrets);
  return report?.status === "clean" || report?.status === "findings" ? report.scanned || [] : [];
}
async function spawnPrepared(key, cur, t) {
  if (stopping.has(key)) {
    t.term.write(`\x1b[90m${T("term.stopping")}\x1b[0m\r\n`);
    await stopping.get(key);
    if (state.terms.get(key) !== t) {
      // Closed again meanwhile; and opened once more, that start was refused, this one being under way.
      if (state.current?.key === key) setTimeout(() => launch());
      return;
    }
  }
  if (wantsChat(cur)) {
    const cwd = cur.draft.cwd || cur.session?.cwd;
    if (cur.session && isClaude(cur.session)) {
      const live = await call("chat_live", { session: cur.session.id }).catch(() => null);
      if (live?.elsewhere) return chatFollow(key, t, cur, cwd);
    }
    chatEarly(key, t, cur, cwd);
  }
  if (cur.draft?.dirs?.length) cur.draft.dirs = await safeDirs(cur.draft.dirs);
  // A new conversation got its project's folders in the wizard (and may have dropped some
  // there); a saved one gets them added at each start, its own settings left as they are.
  // Yolo: a new conversation follows the wizard's box (ticked there by its folder's default);
  // a saved one its own setting or its folder's default.
  const cwd = cur.draft.cwd || cur.session?.cwd;
  const yolo = !!state.yoloOk && (!!cur.draft.yolo || (!!cur.session && yoloFor(cwd)));
  const extra = cur.session ? projectDirsFor(cwd).filter((d) => !cur.draft.dirs.includes(d)) : [];
  const dirs = extra.length ? [...cur.draft.dirs, ...(await safeDirs(extra))] : cur.draft.dirs;
  const run = { ...cur, draft: { ...cur.draft, dirs, yolo } };
  t.agentDirs = dirs; // what its sandbox shows besides the conversation's folder (handPaths)
  // Where a pasted image reaches the agent, which cannot read the clipboard (see clip.rs).
  run.clipDir = t.clipDir = await invoke("clip_folder", { key: safeKey(key) }).catch(() => null);
  const scannedDirs = await prepareScan(key, cur, run, t, [cwd, ...dirs]);
  if (scannedDirs === null || t.superseded) return;
  t.term.write(`\x1b[90m${T("term.starting")}\x1b[0m\r\n`);
  const server = otherAiServer(key);
  if (server) t.term.write(`\x1b[90m${T("aisrv.now", { server: aiServerText(server) })}\x1b[0m\r\n`);
  chatSpacing(key);
  // The built-in odev ai launch, or the user's own command for this folder (Settings → Advanced).
  const line = await startAgent(key, cur, run, t, cwd, scannedDirs);
  if (t.superseded) return;
  t.launchCmd = line;
  t.alive = !t.exited;
  syncConvBar();
  renderList();
  if (!cur.session) {
    const p = state.pendingNew.find((x) => x.key === key);
    if (p) p.started = Date.now() / 1000 - 5;
    watchNew();
  }
}
async function launchOnce(cur, background) {
  const key = cur.key;
  // Register a new conversation's folder and AI before the first tab render, so its tab lands
  // straight in its profile/folder group with the right icon and title instead of jumping later.
  if (!cur.session) {
    const existing = state.pendingNew.find((p) => p.key === key);
    if (existing) {
      existing.cwd = cur.draft.cwd;
      existing.draft = cur.draft;
    } else {
      state.pendingNew.push({ key, cwd: cur.draft.cwd, started: Date.now() / 1000 - 5, draft: cur.draft });
    }
  }
  // The terminal (and its tab) first: whatever goes wrong next is written in it, rather than
  // leaving the previous conversation on screen with nothing said.
  const t = await ensureTerm(key, (x) => {
    x.term.write(`\r\n\x1b[90m${T("term.ended")}\x1b[0m\r\n`);
    refresh();
  });
  const shown = state.terms.get(state.current?.key);
  if (background && shown && shown !== t) {
    t.el.hidden = true;
    shown.fit.fit();
    t.term.resize(shown.term.cols, shown.term.rows);
  } else {
    showCurrent();
    t.fit.fit();
  }
  t.exited = false;
  if (background && !t.alive) {
    t.deferred = true;
    t.term.write(`\x1b[90m${T("term.deferred")}\x1b[0m\r\n`);
    renderTabs();
    return;
  }
  t.starting = true;
  t.launchCmd = ""; // the last start's, which may have had other folders
  syncConvBar();
  updateStatus();
  renderTabs();
  try {
    if (await settleAiServer(cur)) await spawnPrepared(key, cur, t);
    else t.term.write(`\x1b[33m${T("aisrv.not_started")}\x1b[0m\r\n`);
  } catch (e) {
    chatDropEarly(key);
    t.term.write(`\x1b[31m${T("term.odev_failed")}\x1b[0m\r\n`);
    if (e) t.term.write(`\x1b[31m${String(e?.message || e)}\x1b[0m\r\n`);
  }
  t.starting = false;
  if (state.current?.key !== key) return;
  updateStatus();
  $("#relaunch").disabled = false;
}

/**
 * Run a shell command (fix, update…) in its own terminal, listed under "Tâches". With `conv`
 * (an analysis or a scaffold: `odev ai` under another name), the agent's session file turns
 * it into a conversation like any other, in its folder's group, once it appears. Otherwise a
 * shell stays open in the tab once the command ends, to go on with other commands. `key` runs
 * it again in that task's tab.
 */
async function runTask(
  title,
  command,
  after,
  cwd = "",
  { conv = false, cli = "", dirs = [], key = "", server = "" } = {},
) {
  let task = key && state.tasks.find((x) => x.key === key);
  if (!task) {
    task = { key: `task-${Date.now()}`, title, command, cwd };
    state.tasks.unshift(task);
  }
  task.after = after;
  state.current = { key: task.key, session: null, task, draft: { dirs: [], model: "", cwd } };
  const t = await ensureTerm(task.key, () => endTask(task, t, null));
  t.run = { done: false };
  if (!conv && !t.taskOsc) {
    // The exit status, written by the script as the command ends (see reporting_exit).
    t.taskOsc = t.term.parser.registerOscHandler(7770, (code) => (endTask(task, t, code === "0"), true));
  }
  showCurrent();
  t.fit.fit();
  t.term.focus();
  t.exited = false;
  t.log = "";
  try {
    const line = await call("pty_spawn_shell", {
      id: safeKey(task.key),
      command,
      cwd: cwd || null,
      cols: t.term.cols,
      rows: t.term.rows,
      keepShell: !conv,
    });
    t.term.write(`\x1b[90m${line}\x1b[0m\r\n`);
    t.alive = !t.exited && !t.run.done;
    if (conv) {
      const draft = { dirs, model: "", cwd, cli: cli || "claude", server };
      state.pendingNew.push({ key: task.key, cwd, started: Date.now() / 1000 - 5, draft, task: true });
      watchNew();
    }
  } catch {
    t.term.write(`\x1b[31m${T("term.cmd_failed")}\x1b[0m\r\n`);
  }
  updateStatus();
  // Its tab and row were drawn before it started: they would say "ended" all along.
  renderList();
}
/** Task `task`'s command ended (`ok`: its exit status, null when unknown): said, logged, its
 * follow-up run, once. */
function endTask(task, t, ok) {
  if (t.run?.done) return;
  t.run = { done: true };
  // Its shell lives on (see runTask): a terminal like any other, not a finished tab.
  t.alive = !t.exited;
  t.waiting = false;
  const color = ok === false ? 31 : 90;
  t.term.write(`\r\n\x1b[${color}m${T(ok === false ? "term.task_failed" : "term.task_ended")}\x1b[0m\r\n`);
  logRun({ title: task.title, command: task.command, cwd: task.cwd, ok, output: t.log || "", echo: false });
  task.after?.(ok);
  if (state.current?.key === task.key) updateStatus();
  renderList();
}
/** Conversations whose agent is being stopped: odev takes seconds to close its sandbox. */
const stopping = new Map();
/** Stop the agent of conversation `key`, started as `id`: settled once it is gone. Nothing waits for
 * it but the same conversation opened again, which would else be taken for one open elsewhere. */
function stopAgent(key, id) {
  const gone = Promise.allSettled(["pty_kill", "chat_kill"].map((cmd) => invoke(cmd, { id: safeKey(id) }))).then(() => {
    if (stopping.get(key) === gone) stopping.delete(key);
  });
  stopping.set(key, gone);
  return gone;
}
/** Kill the process of terminal `key` and drop the terminal. */
function disposeTerm(key) {
  const t = state.terms.get(key);
  if (!t) return;
  t.unlisten.forEach((u) => u());
  void stopAgent(key, t.respawnKey || key);
  setGpu(t.term, false);
  t.term.dispose();
  t.el.remove();
  state.terms.delete(key);
  // A new conversation closed before its session file appeared: nothing left to adopt.
  state.pendingNew = state.pendingNew.filter((p) => p.key !== key);
}
/** Back to the home screen when the open conversation or task is closed. */
function clearCurrent() {
  state.current = null;
  wiz.active = false;
  $("#ttl").textContent = T("head.none");
  $("#empty").hidden = false;
  $("#status").hidden = true;
  $("#renameBtn").hidden = true;
  $("#stopBtn").hidden = true;
  $("#instrBtn").disabled = $("#relaunch").disabled = $("#addFileBtn").disabled = true;
  $("#filesBtn").disabled = true;
  agentsSwitched();
  closeWizDocks();
  updateStatusbar();
  if (!wiz.draft) initWizDraft();
  renderWizard();
  renderWizFiles();
  renderTabs();
}
/** Quit a running conversation (as /exit would): its terminal closes; clicking it resumes it. */
/**
 * The tab to show once `key` closes: the nearest running one, on its right first (the tabs opened
 * last), in its own group before the others; else an ended one. Never one reopened at start and
 * still greyed: showing it would start it.
 */
function neighborKey(key) {
  const keys = tabOrder();
  const at = keys.indexOf(key);
  const i = at < 0 ? keys.length : at;
  const group = tabGroups().find((g) => g.keys.includes(key))?.keys || [];
  const near = [...keys.slice(i + 1), ...keys.slice(0, i).reverse()];
  const usable = near.filter((k) => !state.terms.get(k).deferred);
  const running = usable.filter((k) => {
    const t = state.terms.get(k);
    return t.alive || t.starting || chats.get(k)?.boot;
  });
  return running.find((k) => group.includes(k)) ?? running[0] ?? usable[0] ?? null;
}
/** After closing the current tab, show `next`; without one, New conversation. */
function leaveClosed(key, next) {
  if (state.current?.key !== key) return;
  if (!next || !state.terms.has(next)) return clearCurrent();
  // Show it as it is: an ended session is not relaunched just because its tab comes back.
  const s = state.sessions.find((x) => x.id === next);
  if (!s) return openTabKey(next);
  state.current = { key: next, session: s, task: null, draft: { ...settingsFor(next), cwd: s.cwd || "" } };
  showCurrent();
}
function stopConv(key) {
  const closedSession = state.sessions.find((x) => x.id === key);
  if (closedSession) state.closedTabs = [...state.closedTabs.filter((x) => x.id !== key), closedSession].slice(-30);
  const next = neighborKey(key);
  disposeTerm(key);
  leaveClosed(key, next);
  toast(T("conv.stopped"));
  renderList();
}
/** Reopen the most recently closed conversation tab (LIFO, Ctrl+Shift+T). */
function reopenClosed() {
  while (state.closedTabs.length) {
    const entry = state.closedTabs.pop();
    if (state.terms.has(entry.id)) continue;
    const s = state.sessions.find((x) => x.id === entry.id) || entry;
    return openSession(s);
  }
}
function closeTask(key) {
  const next = neighborKey(key);
  disposeTerm(key);
  state.tasks = state.tasks.filter((x) => x.key !== key);
  leaveClosed(key, next);
  renderList();
}

/** Look for the session file of a new conversation every 2 s (not 15) until it shows up. */
function watchNew() {
  if (state.watchingNew) return;
  state.watchingNew = true;
  const tick = async () => {
    // A task's agent works where odev puts it (the client's repository it found), not
    // necessarily in the folder the task was started from: ask the terminal, each time, as
    // odev itself answers until the agent is started.
    // One started with no folder runs where odev put it (its playground): asked the same way.
    // Any other one too: the agent records the real folder, which differs from the one it was
    // started in when that is a link (~/perso/infra -> SoEz).
    for (const p of state.pendingNew) {
      const cmd = chats.has(p.key) ? "chat_cwd" : "pty_cwd";
      p.agentCwd = (await invoke(cmd, { id: safeKey(p.key) }).catch(() => null)) || p.agentCwd;
    }
    // The list may be filtered (a search, a project window) and never show the new one.
    if (state.query || PROJECT)
      state.recent =
        (await invoke("list_sessions", { offset: 0, limit: 50, query: null }).catch(() => null))?.items || [];
    await refresh();
    if (state.pendingNew.length) setTimeout(tick, 2000);
    else {
      state.watchingNew = false;
      state.recent = [];
    }
  };
  setTimeout(tick, 2000);
}
/** The session file/row created for the conversation started as `p`, once it is there. */
function newSessionOf(p) {
  const known = [...state.sessions, ...state.recent];
  // A chat is told its conversation by the agent itself (Claude or ACP): no guess, which would
  // take another conversation of the same folder, written meanwhile, for this one, or miss it
  // when the agent runs in another folder than the one started from.
  const chat = chats.get(p.key);
  if (chat?.early) return undefined; // its agent is not started: it has written nothing
  if (chat?.proto === claudeProto || chat?.proto === acpProto) {
    const id = chat.sessionId || chat.acp?.sessionId;
    return id ? known.find((s) => s.id === id && !state.terms.has(s.id)) : undefined;
  }
  const pCwd = normalizeProfilePath(p.cwd);
  const aCwd = normalizeProfilePath(p.agentCwd);
  return known.find((s) => {
    const sCwd = normalizeProfilePath(s.cwd);
    return (
      s.mtime >= p.started &&
      !state.terms.has(s.id) &&
      (!pCwd || sCwd === pCwd || (!!aCwd && sCwd === aCwd)) &&
      // Started with a given AI: not another one's conversation in the same folder.
      (!p.draft?.cli || (s.agent || "claude") === p.draft.cli)
    );
  });
}
/** Tie a conversation started here to the session file/row created for it. */
function adoptNewSessions() {
  state.pendingNew = state.pendingNew.filter((p) => {
    const t = state.terms.get(p.key);
    // Its terminal is gone: storing it under the session id would leave an empty entry that
    // breaks every later redraw of the tabs.
    if (!t) return false;
    const match = newSessionOf(p);
    if (!match) return true;
    state.tabSessions.set(match.id, match);
    state.terms.delete(p.key);
    state.terms.set(match.id, t);
    moveSecrets(p.key, match.id);
    movePanel(p.key, match.id);
    moveChat(p.key, match.id);
    // An analysis or scaffold is now a conversation: out of "Tasks", into its folder's group.
    if (p.task) state.tasks = state.tasks.filter((x) => x.key !== p.key);
    // Event names keep the original key: the PTY was spawned under it.
    const kept = keptSettings(p.draft);
    invoke("set_conv_settings", { id: match.id, settings: kept }).catch(() => {});
    state.settings[match.id] = kept;
    // Shown or not, its PTY stays under the original key: closing it must still kill it.
    t.respawnKey = p.key;
    t.key = match.id;
    if (state.current?.key === p.key) {
      state.current = { key: match.id, session: match, task: null, draft: { ...p.draft, cwd: match.cwd || p.cwd } };
      rememberOpen(match.id);
      syncCurrentProfile(state.current);
      $("#ttl").textContent = match.title;
      $("#renameBtn").hidden = !isClaude(match);
      renderSecrets();
    }
    return false;
  });
}

/** Keep a conversation's secret-scan report when its temporary or cleared key becomes a session id. */
function moveSecrets(from, to) {
  if (secrets.reports.has(from)) {
    secrets.reports.set(to, secrets.reports.get(from));
    secrets.reports.delete(from);
  }
  if (secrets.running.delete(from)) secrets.running.add(to);
}

/** A conversation's chat follows its key: the usage, the model and the paste look it up by that key. */
function moveChat(from, to) {
  const chat = chats.get(from);
  if (!chat) return;
  chat.key = to;
  chats.delete(from);
  chats.set(to, chat);
}

/** Move terminal `t` (a conversation's, running under key `from`) to session `s`. */
function moveTerm(from, t, s) {
  state.terms.delete(from);
  state.terms.set(s.id, t);
  moveSecrets(from, s.id);
  movePanel(from, s.id);
  // Event names keep the original key: the PTY was spawned under it.
  t.respawnKey ||= from;
  t.key = s.id;
  moveChat(from, s.id);
  const kept = state.settings[from];
  if (kept) {
    invoke("set_conv_settings", { id: s.id, settings: kept }).catch(() => {});
    state.settings[s.id] = { ...kept };
  }
  if (state.current?.key === from) {
    state.current = { key: s.id, session: s, task: null, draft: { ...state.current.draft, cwd: s.cwd || "" } };
    rememberOpen(s.id);
    $("#ttl").textContent = s.title;
    $("#renameBtn").hidden = false;
    renderSecrets();
  }
}

/**
 * `/clear` in a terminal: Claude Code goes on in a new session file, which opens with that
 * command. The terminal follows it, rather than staying on the cleared conversation while the
 * new one shows up beside it. Its terminal is the live one in the same folder whose
 * conversation stopped being written at that moment.
 */
function adoptClearedSessions() {
  let moved = 0;
  for (const s of state.sessions) {
    if (!s.cleared_at || state.terms.has(s.id)) continue;
    const at = Date.parse(s.cleared_at) / 1000;
    if (!(at > Date.now() / 1000 - 600)) continue;
    let best = null;
    for (const [key, t] of state.terms) {
      const old = state.sessions.find((x) => x.id === key);
      if (!t.alive || !old || old.agent !== "claude" || old.cwd !== s.cwd) continue;
      // A chat is told its session by Claude itself: no guess, which could take another
      // terminal's /clear in the same folder for its own.
      const chat = chats.get(key);
      if (chat) {
        if (chat.sessionId !== s.id) continue;
        best = { key, t, old };
        break;
      }
      // Still written to after the /clear: another Claude is running it.
      if (old.mtime > at + 5 || old.mtime < at - 3600) continue;
      if (!best || old.mtime > best.old.mtime) best = { key, t, old };
    }
    if (!best) continue;
    moveTerm(best.key, best.t, s);
    moved++;
  }
  return moved;
}

async function relaunch() {
  const cur = state.current;
  if (!cur) return;
  if (cur.task) return runTask(cur.task.title, cur.task.command, cur.task.after, cur.task.cwd, { key: cur.key });
  const t = state.terms.get(cur.key);
  const under = t && launching.get(cur.key);
  if (under) dropStart(cur.key, t);
  if (t?.respawnKey) {
    // Started as a new conversation: from now on resume it under its real session id.
    t.unlisten.forEach((u) => u());
    void stopAgent(cur.key, t.respawnKey);
    setGpu(t.term, false);
    t.term.dispose();
    t.el.remove();
    state.terms.delete(cur.key);
  } else if (t) {
    await stopAgent(cur.key, cur.key);
    t.alive = false;
  }
  if (under) {
    // Its agent may have come up between the two.
    chatDropPending(chats.get(cur.key));
    await under;
    t.superseded = false;
    // Closed meanwhile.
    if (!t.respawnKey && state.terms.get(cur.key) !== t) return;
  }
  await launch(state.current?.key === cur.key ? state.current : cur);
}
/** The start of `key` under way is of no use any more (its folders changed, say): it stops where it is. */
function dropStart(key, t) {
  t.superseded = true;
  secrets.pending.get(key)?.done(false);
  chatDropPending(chats.get(key));
}
$("#relaunch").onclick = relaunch;
/** Restart conversation `s` from its tab or its row in the list, bringing it to the front first. */
function restartConv(s) {
  if (state.current?.key === s.id) return relaunch();
  // Showing an ended conversation already starts it again.
  const alive = state.terms.get(s.id)?.alive;
  openSession(s);
  if (alive && state.current?.key === s.id) relaunch();
}
$("#stopBtn").onclick = () => state.current && !state.current.task && closeTabKey(state.current.key);

// ------------------------------------------------------------------ notifications
// Claude's own bell / OSC notifications mark a conversation as waiting for its user, and send a
// desktop notification when it is in the background (another one open, or the window not
// focused). Settings → Conversations → Notifications: "guess" also takes a pause after a burst of
// output for waiting, which a long command or a slow tool looks like too; "off" keeps the
// waiting dot but sends no notification.
const QUIET_MS = 7000;
const notifApi = () => window.__TAURI__.notification;
async function askNotifyPermission() {
  try {
    const api = notifApi();
    if (api && !(await api.isPermissionGranted())) await api.requestPermission();
  } catch {
    /* notifications unavailable */
  }
}
const inBackground = (key) => !document.hasFocus() || wiz.active || state.current?.key !== key;
function titleOf(key) {
  const s = state.sessions.find((x) => x.id === key);
  if (s) return s.title && s.title !== "(untitled)" ? s.title : baseName(s.cwd) || T("head.new");
  const t = state.tasks.find((x) => x.key === key);
  if (t?.title) return t.title;
  const p = state.pendingNew.find((x) => x.key === key);
  return baseName(p?.cwd) || T("head.new");
}
function agentOf(key) {
  const s = state.sessions.find((x) => x.id === key);
  if (s) return s.agent || "claude";
  const p = state.pendingNew.find((x) => x.key === key);
  return p?.draft?.cli || state.current?.draft?.cli || "claude";
}
/* Network of the `odev ai` sandboxes (netguard.rs): odev asks before the agent reaches a host
   its profile does not allow, and says which ports of the sandbox it published on the host. */
const net = {
  asks: new Map(),
  ports: new Map(),
  sessions: new Map(),
  hidden: new Set(),
  portTimers: new Map(), // ports card key → its auto-close timer, started once
  portsHover: "",
  portsDue: new Set(), // cards whose time ran out while the mouse was on them
  drawerOpen: false,
  drawerTab: "activity",
  scopeAll: false, // every conversation rather than the one shown
  sort: "latest",
  unfolded: new Set(), // lists of the panel the user opened: what is allowed stays folded
  seq: 0,
  checking: new Set(), // questions Odesk may answer from the user's list, not shown meanwhile
  defaults: [], // the sites odev allows out of the box
  allowed: [], // odev's ai.net_allow and ai.net_allow_<space>, as Odesk reads them
  blocked: [], // odev's ai.net_deny: a question about one of these is refused without showing it
};
function netPanel() {
  let panel = $("#netPanel");
  if (!panel) {
    panel = el("div", "net-panel");
    panel.id = "netPanel";
    panel.setAttribute("aria-live", "polite");
    document.body.append(panel);
  }
  return panel;
}
/** A drawer of the status bar, added to the page, closed, the first time it is asked for. */
function drawerEl(id, tag, cls) {
  let drawer = $(`#${id}`);
  if (!drawer) {
    drawer = el(tag, cls);
    drawer.id = id;
    drawer.hidden = true;
    document.body.append(drawer);
  }
  return drawer;
}
const netDrawerEl = () => drawerEl("netDrawer", "section", "net-drawer");
/** Answer a network question: "everywhere" is Odesk's own, for the conversation then for all. */
async function netDecide(ask, decision) {
  if (decision !== "everywhere") return call("net_answer", { session: ask.session.id, id: ask.id, decision });
  await call("net_answer", { session: ask.session.id, id: ask.id, decision: "session" });
  await netAllowEverywhere(ask.host);
}
/** odev's shared list is read by a sandbox only when it starts: the running ones get a grant, also
 * those of the other windows, which this one does not know. */
async function netAllowEverywhere(host) {
  await call("net_allow_shared_add", { host });
  await Promise.all([loadNetBlocked(), loadNetAllowed()]);
  const known = [...net.sessions.keys()];
  await grantHostSessions(known, host);
  await call("net_grant_others", { host, known });
  toast(T("net.everywhere_done", { host }), false, "", null, 6000);
}
async function loadNetBlocked() {
  net.blocked = await invoke("net_deny_list").catch(() => []);
}
async function loadNetAllowed() {
  net.allowed = await invoke("net_allow_list").catch(() => []);
}
/** Whether `site` is on the list shared by every space, or on the one of this conversation's space.
 * As in odev, never an address nor a GitHub organisation, asked about each time. */
const netListed = (session, site) =>
  netCanAlways(site) &&
  net.allowed.some(
    (list) => (!list.profile || list.profile === session.profile) && list.hosts.some((p) => netPatternMatch(site, p)),
  );
/** Answer for the user when the site is on their list: a space started by its own command (Sarang)
 * has a sandbox that never reads odev's lists. Not for a site this conversation had already been
 * allowed: asked about again, it was withdrawn ("Stop allowing"). */
async function netAnswerListed(session, message) {
  const had = net.sessions.get(session.id)?.had;
  if (!had || had.has(message.host) || !netListed(session, message.host)) return false;
  // Another window may have taken the site off the list since.
  await loadNetAllowed();
  if (!netListed(session, message.host)) return false;
  had.add(message.host);
  return invoke("net_answer", { session: session.id, id: message.id, decision: "session" }).then(
    () => true,
    () => false,
  );
}
/** The sites a run is or was allowed, by its own lists or by an answer. */
function netRemember(run) {
  for (const p of [...run.allow, ...run.grants.map((g) => g.host)]) run.had.add((p || "").trim().toLowerCase());
}
const netBlocked = (host) => net.blocked.some((p) => netPatternMatch((host || "").toLowerCase(), p));
/** What Chrome and Firefox contact on their own as the agent opens a page (updates, start page, usage
 * figures, lists of dangerous sites, clock):
 * nothing the agent asked for, and pages work without. Refused without a question; one the user
 * allowed in Settings is never asked about, so it still goes through. */
const BROWSER_OWN_HOSTS = new Set([
  // Chrome, Chromium
  "update.googleapis.com",
  "clients2.google.com",
  "redirector.gvt1.com",
  "android.clients.google.com",
  "optimizationguide-pa.googleapis.com",
  "content-autofill.googleapis.com",
  // Firefox (its own default settings name them), and the start page Fedora gives it
  "firefox.settings.services.mozilla.com",
  "firefox-settings-attachments.cdn.mozilla.net",
  "content-signature-2.cdn.mozilla.net",
  "detectportal.firefox.com",
  "incoming.telemetry.mozilla.org",
  "push.services.mozilla.com",
  "location.services.mozilla.com",
  "contile.services.mozilla.com",
  "ads.mozilla.org",
  "merino.services.mozilla.com",
  "ohttp-gateway-merino.services.mozilla.com",
  "normandy.cdn.mozilla.net",
  "aus5.mozilla.org",
  "services.addons.mozilla.org",
  "versioncheck.addons.mozilla.org",
  "versioncheck-bg.addons.mozilla.org",
  "shavar.services.mozilla.com",
  "tracking-protection.cdn.mozilla.net",
  "safebrowsing.googleapis.com",
  "start.fedoraproject.org",
]);
const netDecisions = (host) => (netCanAlways(host) ? ["session", "everywhere", "deny"] : ["session", "deny"]);
/** odev asks about `github.com/<org>` before the agent uses that organisation's GitHub token. */
const githubOrgOf = (host) => /^github\.com\/([a-z0-9-]+)$/.exec(host)?.[1] || "";
const netAskText = (host) =>
  host === "github.com/gists"
    ? T("net.ask_gist")
    : githubOrgOf(host)
      ? T("net.ask_github", { org: githubOrgOf(host) })
      : T("net.ask", { host });
/** The terminal tab a sandbox belongs to (netguard.rs names its PTY id), or "". */
function netPtyTab(session) {
  if (!session.pty) return "";
  const match = [...state.terms].find(
    ([k, t]) => safeKey(t.respawnKey || k) === session.pty && !t.exited && (t.alive || t.starting),
  );
  return match ? match[0] : "";
}
/** The open conversation a run belongs to, "" when several share its folder: never a guess. */
function netTabOf(session) {
  if (session.chat) {
    const match = [...chats.entries()].find(([, c]) => c.id === session.chat && chatLive(c));
    return match ? match[0] : "";
  }
  if (session.pty) return netPtyTab(session);
  const norm = (p) => (p || "").replace(/\/+$/, "");
  const here = [...state.terms].filter(
    ([k, t]) => !t.exited && (t.alive || t.starting) && norm(tabCwd(k)) === norm(session.cwd),
  );
  return here.length === 1 ? here[0][0] : "";
}
/** Who asks: the card floats over any conversation, its answer is for that one only. */
function netAskFrom(session) {
  const from = el("div", "net-from");
  const tab = netTabOf(session);
  const folder = baseName(session.cwd);
  const name = tab ? titleOf(tab) : folder;
  from.append(el("span", "net-from-name", name));
  if (tab && state.current?.key !== tab) {
    const open = el("button", "net-from-open", T("net.open_conv"));
    open.type = "button";
    open.onclick = () => openTabKey(tab);
    from.append(open);
  }
  from.title = [name, name !== folder && folder, session.profile && T("net.space", { profile: session.profile })]
    .filter(Boolean)
    .join(" · ");
  return from;
}
function netAskCard(key, ask) {
  const card = el("div", "net-card ask");
  card.append(netAskFrom(ask.session), el("div", "net-title", netAskText(ask.host)));
  card.append(el("div", "net-sub", T("net.where")));
  const row = el("div", "net-actions");
  for (const decision of netDecisions(ask.host)) {
    const btn = el("button", decision === "session" ? "btn sm primary" : "btn sm", T(`net.${decision}`));
    markAnswer(btn, decision === "session", decision === "deny");
    btn.title = T(`net.${decision}_tip`);
    btn.onclick = () =>
      netDecide(ask, decision)
        .catch(() => {})
        .finally(() => {
          net.asks.delete(key);
          renderNet();
        });
    row.append(btn);
  }
  card.append(row);
  // odev refuses an unanswered question after a minute: the bar runs down, resumed where it was on a redraw
  const bar = el("div", "net-timer");
  bar.style.animationDelay = `-${(Date.now() - ask.at) / 1000}s`;
  card.append(bar);
  return card;
}
/** The ports card closes on its own: the ports stay listed under Running services in the status bar. */
const PORTS_CARD_MS = 15000;
function hidePortsCard(hk) {
  net.hidden.add(hk);
  net.portsDue.delete(hk);
  renderNet();
}
function autoHidePortsCard(hk, card) {
  if (!net.portTimers.has(hk)) {
    const due = () => (net.portsHover === hk ? net.portsDue.add(hk) : hidePortsCard(hk));
    net.portTimers.set(hk, setTimeout(due, PORTS_CARD_MS));
  }
  card.onmouseenter = () => (net.portsHover = hk);
  card.onmouseleave = () => {
    net.portsHover = "";
    if (net.portsDue.has(hk)) hidePortsCard(hk);
  };
}
function netPortsCard(id, { session, ports }) {
  const card = el("div", "net-card ports");
  const hk = `${id}:${JSON.stringify(ports)}`;
  autoHidePortsCard(hk, card);
  const close = el("button", "net-close", "×");
  close.title = T("net.hide");
  close.onclick = () => hidePortsCard(hk);
  card.append(close, el("div", "net-sub", T("net.ports", { folder: baseName(session.cwd) })));
  for (const [inner, outer] of Object.entries(ports)) {
    const label = Number(inner) === outer ? `localhost:${outer}` : `${inner} → localhost:${outer}`;
    const link = el("a", "net-port", label);
    link.href = "#";
    link.onclick = (e) => {
      e.preventDefault();
      openUrl(`http://localhost:${outer}`, session?.cwd).catch(() => {});
    };
    card.append(link);
  }
  return card;
}
/** The filtered runs the pill counts: those of the conversation shown (its folder), or every one
 * when none is shown. null when the conversation shown reaches the internet unfiltered. */
function netSessionsShown() {
  const cwd = state.current?.key ? tabCwd(state.current.key) : "";
  if (!cwd) return [...net.sessions];
  const here = [...net.sessions].filter(([, s]) => s.session.cwd === cwd);
  return here.length ? here : null;
}
/** What the panel and the chip show: the runs of the conversation shown, or every one. */
function netScope() {
  const here = netSessionsShown();
  const all = [...net.sessions];
  // An unfiltered conversation has nothing of its own to show: the others, and the panel says so.
  const wide = net.scopeAll || !here;
  return { sessions: wide ? all : here, wide, unfiltered: !here, more: !!here && here.length < all.length };
}
/** What odev lets the agent be allowed: the host alone on the web's ports, `host:port` otherwise. */
const netSite = (ev) =>
  [80, 443].includes(Number(ev.port)) || ev.host.includes("/") ? ev.host : `${ev.host}:${ev.port}`;
/** Why allowing the site would change nothing, or "": the refusal is not about the lists. */
function netFixedWhy(ev) {
  if (ev.kind === "readonly") return "readonly";
  if (ev.kind !== "deny") return "";
  if (ev.source === "server name") return "identity";
  return (ev.source || "").startsWith("github ") ? "github" : "";
}
const NET_SITES_MAX = 500;
/** Keep one line per site rather than the last connections, where a busy site would push out a
 * refused one. Its last connection says whether it is refused. */
function netTrack(sites, ev) {
  if (!ev.host) return;
  const why = netFixedWhy(ev);
  // Refused for its organisation: odev said so just before, under github.com/<organisation>.
  if (why === "github" && sites.get(`github.com/${ev.source.slice(7)}`)?.refused) return;
  const key = why ? `${netSite(ev)}#${why}` : netSite(ev);
  const s = sites.get(key) || { key, site: netSite(ev), why, ok: 0, denied: 0 };
  s.ts = ev.ts || "";
  s.seq = ++net.seq;
  s.refused = !!why || ev.kind === "deny";
  s.failed = ev.kind === "error";
  if (ev.kind === "audit") s.audit = true;
  // odev says "github" on top of the "allow" of the same connection: not counted twice.
  if (ev.kind === "github") s.github = true;
  else if (s.refused) s.denied += 1;
  else if (!s.failed) s.ok += 1;
  sites.delete(key);
  sites.set(key, s);
  if (sites.size > NET_SITES_MAX) {
    const oldest = [...sites.values()].find((x) => !x.refused) || sites.values().next().value;
    sites.delete(oldest.key);
  }
}
function netSitesOf(history) {
  const sites = new Map();
  for (const ev of history || []) netTrack(sites, ev);
  return sites;
}
const netNewer = (a, b) => b.ts.localeCompare(a.ts) || b.seq - a.seq;
/** The sites of several runs, one line each; `refusedIn`: the runs where it is refused. */
function netMerged(sessions) {
  const byKey = new Map();
  for (const [sid, { sites }] of sessions) {
    for (const s of sites.values()) {
      const m = byKey.get(s.key) || { ...s, ok: 0, denied: 0, sids: [], refusedIn: [] };
      m.ok += s.ok;
      m.denied += s.denied;
      m.sids.push(sid);
      if (s.refused) m.refusedIn.push(sid);
      for (const flag of ["audit", "github", "failed"]) m[flag] ||= s[flag];
      if (netNewer(s, m) < 0) Object.assign(m, { ts: s.ts, seq: s.seq });
      byKey.set(s.key, m);
    }
  }
  return [...byKey.values()].sort(netNewer);
}
const netAllowedNow = (m) => !m.why && m.refusedIn.every((sid) => netHostAllowed(sid, m.site));
function netSorted(sessions) {
  const out = { refused: [], browser: [], watched: [], reached: [] };
  for (const m of netMerged(sessions)) {
    if (m.refusedIn.length) out[BROWSER_OWN_HOSTS.has(m.site) ? "browser" : "refused"].push(m);
    else out[m.audit ? "watched" : "reached"].push(m);
  }
  return out;
}
function renderNetPill() {
  const pill = $("#sbNet");
  if (!pill) return;
  const active = net.sessions.size > 0;
  pill.hidden = !active;
  if (!active) {
    net.drawerOpen = false;
    return;
  }
  // Other conversations are filtered, not this one: said, greyed, rather than their figures.
  const shown = netSessionsShown();
  const { refused, watched, reached } = netSorted(shown || []);
  const blocked = refused.filter((m) => !netAllowedNow(m)).length;
  const ok = watched.length + reached.length;
  pill.textContent = !shown
    ? T("net.pill_off")
    : blocked
      ? tn("net.pill_refused", blocked, { ok })
      : tn("net.pill", ok);
  pill.title = T(shown ? "net.pill_tip" : "net.pill_off_tip");
  pill.classList.toggle("off", !shown);
  pill.classList.toggle("warn", !!shown && blocked > 0);
  pill.classList.toggle("ok", !!shown && blocked === 0);
  pill.setAttribute("aria-expanded", String(net.drawerOpen));
  if (!pill.onclick) {
    pill.onclick = () => {
      net.drawerOpen = !net.drawerOpen;
      if (net.drawerOpen) closeStatusDrawers("net");
      renderNet();
    };
  }
}
function netPatternMatch(host, pattern) {
  const p = (pattern || "").trim().toLowerCase();
  if (!p) return false;
  if (!p.includes("*")) return host === p;
  const re = new RegExp(`^${p.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*")}$`);
  return re.test(host);
}
const NET_ONCE_MS = 120000;
/** odev does not say when a "Once" runs out: its age is kept here, from the first time it was listed. */
function netGrants(grants, before = []) {
  const now = Date.now();
  return (grants || []).map((g) => {
    const known = before.find((b) => b.host === g.host && b.scope === "once" && netGrantLive(b));
    return { ...g, at: (g.scope === "once" && known?.at) || now };
  });
}
const netGrantLive = (g) => g.scope !== "once" || Date.now() - g.at < NET_ONCE_MS;
function netHostAllowed(sid, host) {
  const s = net.sessions.get(sid);
  if (!s || !host) return false;
  const h = host.toLowerCase();
  if (s.deny.some((p) => netPatternMatch(h, p))) return false;
  return (
    s.grants.some((g) => (g.host || "").toLowerCase() === h && netGrantLive(g)) ||
    s.allow.some((p) => netPatternMatch(h, p))
  );
}
function grantHostSessions(sids, host) {
  const targets = [...sids].filter((sid) => !netHostAllowed(sid, host));
  return Promise.all(
    targets.map((sid) =>
      call("net_grant", { session: sid, host, decision: "session" }).then(() => {
        const s = net.sessions.get(sid);
        if (s && !netHostAllowed(sid, host)) s.grants.push({ host, scope: "session" });
      }),
    ),
  );
}
/** Segmented radio control; the picked value is read back from `current`. */
function netSeg(values, current, labelPrefix, onPick) {
  const seg = el("div", "seg");
  seg.setAttribute("role", "radiogroup");
  for (const v of values) {
    const b = el("button", "", T(`${labelPrefix}${v}`));
    b.setAttribute("role", "radio");
    b.setAttribute("aria-checked", String(current === v));
    b.onclick = () => onPick(v);
    seg.append(b);
  }
  return seg;
}
/** The folders of the runs a line is about, said only when the panel shows several conversations. */
function netFolders(sids) {
  if (!netScope().wide) return "";
  const names = [...new Set(sids.map((sid) => baseName(net.sessions.get(sid)?.session.cwd)))].filter(Boolean);
  return names.length > 2 ? T("net.folders_more", { a: names[0], n: names.length - 1 }) : names.join(", ");
}
function netRow(name, details, ...actions) {
  const row = el("div", "net-row");
  const what = el("div", "net-what");
  what.append(el("div", "net-site", name));
  const sub = details.filter(Boolean).join(" · ");
  if (sub) what.append(el("div", "net-sub", sub));
  row.append(what, ...actions);
  return row;
}
/** Allow a refused site: in the runs that refused it, or for good, everywhere. */
async function netAllowSite(m, always) {
  await (always ? netAllowEverywhere(m.site) : grantHostSessions(m.refusedIn, m.site));
}
/** odev matches its lists on names only: an address, or a GitHub organisation, is never allowed for good. */
const netCanAlways = (site) => !githubOrgOf(site) && site.includes(".") && !/^[\d.]+(:\d+)?$|:.*:/.test(site);
function netAllowButton(m, always) {
  const btn = el("button", always ? "btn sm" : "btn sm primary", T(always ? "net.everywhere" : "net.allow_btn"));
  btn.title = T(always ? "net.everywhere_tip" : "net.session_tip");
  btn.onclick = () => {
    btn.disabled = true;
    netAllowSite(m, always)
      .then(() => renderNet())
      .catch(() => (btn.disabled = false));
  };
  return btn;
}
/** Why a refused site has no Allow button, or "". */
function netStuck(m) {
  if (m.why) return T(`net.why_${m.why}`);
  const listed =
    netBlocked(m.site) ||
    m.refusedIn.some((sid) => net.sessions.get(sid)?.deny.some((p) => netPatternMatch(m.site, p)));
  return listed ? T("net.why_blocked") : "";
}
function netRefusedRow(m) {
  const said = tn("net.refused", m.denied, { ts: m.ts.slice(0, 5) });
  const folders = netFolders(m.refusedIn);
  if (netAllowedNow(m)) return netRow(m.site, [T("net.allowed_now"), folders]);
  const stuck = netStuck(m);
  if (stuck) return netRow(m.site, [said, stuck, folders]);
  const buttons = [netAllowButton(m, false)];
  if (netCanAlways(m.site)) buttons.push(netAllowButton(m, true));
  // What browsers contact by themselves is refused unasked already.
  if (netCanAlways(m.site) && !BROWSER_OWN_HOSTS.has(m.site)) buttons.push(netBlockButton(m.site));
  return netRow(m.site, [said, folders], ...buttons);
}
/** Refuse `patterns` for good, allowed by mistake. odev reads its blocked list when a conversation
 * starts: the running ones lose their permission, and Odesk refuses the question that follows. */
async function netBlockSite(site, patterns) {
  const isDefault = patterns.some((p) => net.defaults.some((d) => netPatternMatch(p.replace(/^\*\./, ""), d)));
  if (isDefault && !(await confirmAction(T("net.block_default", { host: site }), T("net.block_btn")))) return;
  for (const host of patterns) await call("net_deny_shared_add", { host });
  await loadNetBlocked();
  const runs = [...net.sessions.keys()];
  await Promise.allSettled(runs.flatMap((session) => patterns.map((host) => call("net_revoke", { session, host }))));
  // Watched only, or allowed by a rule for a whole domain (*.site), which odev does not withdraw
  // from a running conversation: these stop at their next start.
  const wide = (p) => p.includes("*") && (patterns.includes(p.trim().toLowerCase()) || netPatternMatch(site, p));
  const later = [...net.sessions.values()].some((run) => run.audit || run.allow.some(wide));
  toast(T(later ? "net.blocked_later" : "net.blocked_done", { host: site }));
  renderNet();
}
function netBlockButton(site, patterns = [site]) {
  const btn = el("button", "btn sm", T("net.block_btn"));
  btn.title = T("net.block_tip");
  btn.onclick = () => {
    btn.disabled = true;
    netBlockSite(site, patterns)
      .catch(() => {})
      .finally(() => (btn.disabled = false));
  };
  return btn;
}
function netReachedRow(m) {
  const notes = [m.github ? T("net.with_github") : "", m.failed && !m.ok ? T("net.failed") : "", netFolders(m.sids)];
  const row = netRow(m.site, notes);
  row.classList.add("quiet");
  if (m.ok) row.append(el("span", "net-when", tn("net.times", m.ok)));
  row.append(el("span", "net-when", m.ts.slice(0, 5)));
  if (netBlocked(m.site)) row.append(el("span", "net-when", T("net.blocked_now")));
  else if (netCanAlways(m.site)) row.append(netBlockButton(m.site));
  return row;
}
/** Registrable domain, roughly: the last two labels, three under a short second level (co.uk, com.au). */
function netRootDomain(host) {
  if (/^[\d.]+$|:/.test(host)) return host;
  const labels = host.split(".");
  const n = labels.length > 2 && labels.at(-1).length === 2 && labels.at(-2).length <= 3 ? 3 : 2;
  return labels.slice(-n).join(".");
}
/** By name, the hosts of one domain stay together (api.github.com next to github.com). */
const netByName = (a, b) => netRootDomain(a.site).localeCompare(netRootDomain(b.site)) || a.site.localeCompare(b.site);
const NET_SORTS = { latest: netNewer, count: (a, b) => b.ok - a.ok || netByName(a, b), name: netByName };
function netSortBar() {
  const bar = el("div", "net-sort");
  const pick = (sort) => {
    net.sort = sort;
    renderNetDrawer();
  };
  bar.append(el("span", "", T("list.sort_by")), netSeg(Object.keys(NET_SORTS), net.sort, "net.sort_", pick));
  return bar;
}
/** A titled list; with an `id` it is folded until asked for. */
function netSection(title, count, rows, id = "") {
  const sec = el("section", "net-sec");
  const label = `${title} (${count})`;
  if (!id) {
    sec.append(el("div", "net-sec-title", label), ...rows());
    return sec;
  }
  const open = net.unfolded.has(id);
  const head = el("button", "net-sec-title fold", `${open ? "▾" : "▸"} ${label}`);
  head.setAttribute("aria-expanded", String(open));
  head.onclick = () => {
    if (open) net.unfolded.delete(id);
    else net.unfolded.add(id);
    renderNetDrawer();
  };
  sec.append(head, ...(open ? rows() : []));
  return sec;
}
const netBrowserRows = (sites) => [el("p", "hint net-why", T("net.browser_why")), ...sites.map(netRefusedRow)];
function netActivity(sessions) {
  const { refused, browser, watched, reached } = netSorted(sessions);
  const out = [];
  if (refused.length) out.push(netSection(T("net.sec_refused"), refused.length, () => refused.map(netRefusedRow)));
  else out.push(el("div", "net-empty", T("net.none_refused")));
  if (watched.length) out.push(netSection(T("net.sec_watched"), watched.length, () => watched.map(netReachedRow)));
  const sorted = () => [netSortBar(), ...[...reached].sort(NET_SORTS[net.sort]).map(netReachedRow)];
  if (reached.length) out.push(netSection(T("net.sec_reached"), reached.length, sorted, "reached"));
  if (browser.length)
    out.push(netSection(T("net.sec_browser"), browser.length, () => netBrowserRows(browser), "browser"));
  return out;
}
/** The patterns of several runs, each once; `x.com` and `*.x.com` are one line. */
function netRuleLines(sessions, patternsOf) {
  const lines = new Map();
  for (const [sid, s] of sessions) {
    for (const raw of patternsOf(s)) {
      const pattern = raw.trim().toLowerCase();
      const site = pattern.replace(/^\*\./, "");
      const line = lines.get(site) || { site, patterns: new Set(), sids: new Set() };
      line.patterns.add(pattern);
      line.sids.add(sid);
      lines.set(site, line);
    }
  }
  return [...lines.values()].sort(netByName);
}
function netRuleNote({ site, patterns }) {
  if (!patterns.has(`*.${site}`)) return "";
  return T(patterns.has(site) ? "net.with_subs" : "net.only_subs");
}
function netRevokeButton(line, asks) {
  const x = el("button", "btn sm", T("net.revoke"));
  x.title = T("net.revoke_tip");
  x.onclick = async () => {
    if (asks && !(await confirmAction(T("net.revoke_confirm", { host: line.site }), T("net.revoke")))) return;
    const runs = [...line.sids].filter((session) => net.sessions.has(session));
    const revokes = runs.flatMap((session) => [...line.patterns].map((host) => call("net_revoke", { session, host })));
    await Promise.allSettled(revokes);
  };
  return x;
}
function netRules(sessions) {
  const listed = (s) => new Set(s.allow.map((p) => p.trim().toLowerCase()));
  // "Always" is both a grant and a line of the list: said once, with the list.
  const grants = netRuleLines(sessions, (s) =>
    s.grants.filter((g) => netGrantLive(g) && !listed(s).has(g.host)).map((g) => g.host),
  );
  const isDefault = (line) => [...line.patterns].every((p) => net.defaults.includes(p));
  const allow = netRuleLines(sessions, (s) => s.allow);
  const added = allow.filter((line) => !isDefault(line));
  const included = allow.filter(isDefault);
  const deny = netRuleLines(sessions, (s) => [...s.deny, ...net.blocked]);
  const block = (line) =>
    netCanAlways(line.site) && !netBlocked(line.site) ? [netBlockButton(line.site, [...line.patterns])] : [];
  const row = (asks) => (line) =>
    netRow(line.site, [netRuleNote(line), netFolders([...line.sids])], netRevokeButton(line, asks), ...block(line));
  const out = [];
  if (sessions.some(([, s]) => s.audit)) out.push(el("div", "net-note", T("net.audit_note")));
  if (grants.length) out.push(netSection(T("net.sec_grants"), grants.length, () => grants.map(row(false))));
  if (added.length) out.push(netSection(T("net.sec_added"), added.length, () => added.map(row(true))));
  if (included.length)
    out.push(netSection(T("net.sec_included"), included.length, () => included.map(row(true)), "included"));
  const denied = () => deny.map((line) => netRow(line.site, [netRuleNote(line), netFolders([...line.sids])]));
  if (deny.length) out.push(netSection(T("net.sec_blocked"), deny.length, denied));
  const settings = el("button", "link-btn", T("net.open_settings"));
  settings.onclick = () => {
    net.drawerOpen = false;
    renderNet();
    openTab("domains");
  };
  out.push(settings);
  return out;
}
function netDrawerHead() {
  const head = el("div", "net-drawer-head");
  const tabs = netSeg(["activity", "rules"], net.drawerTab, "net.tab_", (tab) => {
    net.drawerTab = tab;
    renderNetDrawer();
  });
  const close = el("button", "net-close", "×");
  close.title = T("net.hide");
  close.setAttribute("aria-label", T("net.hide"));
  close.onclick = () => {
    net.drawerOpen = false;
    renderNet();
  };
  head.append(el("strong", "", T("net.drawer_title")), tabs, close);
  return head;
}
function netScopeBar({ unfiltered, more }) {
  if (unfiltered) return [el("div", "net-note", T("net.unfiltered_note"))];
  if (!more) return [];
  const box = el("input");
  box.type = "checkbox";
  box.className = "switch";
  box.checked = net.scopeAll;
  box.onchange = () => {
    net.scopeAll = box.checked;
    renderNetDrawer();
  };
  const label = el("label", "net-scope");
  label.append(box, el("span", "", T("net.scope_all", { n: net.sessions.size })));
  return [label];
}
function renderNetDrawer() {
  const drawer = netDrawerEl();
  drawer.hidden = !net.drawerOpen || !net.sessions.size;
  if (drawer.hidden) return;
  // Redrawn at every connection: the reading position is kept.
  const top = drawer.dataset.tab === net.drawerTab ? $(".net-drawer-list", drawer)?.scrollTop || 0 : 0;
  drawer.dataset.tab = net.drawerTab;
  const scope = netScope();
  const list = el("div", "net-drawer-list");
  list.append(...(net.drawerTab === "rules" ? netRules(scope.sessions) : netActivity(scope.sessions)));
  drawer.replaceChildren(netDrawerHead(), ...netScopeBar(scope), list);
  list.scrollTop = top;
  positionDrawerAbove(drawer, $("#sbNet"));
}
/** A run shown as a chat, or owned by a chat or terminal in another Odesk window: floating cards
 * here would say it twice (or appear in the wrong window). */
const netInChat = (session) => !!session.chat || netChats(session).length > 0;
const netHandledElsewhere = (session) => netInChat(session) || (!!session.pty && !netPtyTab(session));
function renderNet() {
  const panel = netPanel();
  panel.replaceChildren(
    ...[...net.asks].filter(([, ask]) => !netHandledElsewhere(ask.session)).map(([key, ask]) => netAskCard(key, ask)),
    ...[...net.ports]
      .filter(([, p]) => !netHandledElsewhere(p.session))
      .filter(([id, p]) => Object.keys(p.ports).length && !net.hidden.has(`${id}:${JSON.stringify(p.ports)}`))
      .map(([id, p]) => netPortsCard(id, p)),
  );
  panel.hidden = !panel.childElementCount;
  askKeysSoon();
  renderNetPill();
  renderNetDrawer();
}
function onNetEvent({ payload: { session, message } }) {
  // A project window only hears about its own folder; the main window about every run.
  if (!inProject(session.cwd)) return;
  // odev names the host and the port apart, and allows a host for the web's ports only: allowed
  // without its port, the site would be asked about again and again.
  const site = message.type === "ask" && message.port ? netSite(message) : message.host;
  // A site blocked for good while this sandbox ran: odev still asks, Odesk refuses for the user.
  const blocked = netBlocked(message.host) || netBlocked(site);
  const unasked = !githubOrgOf(message.host) && (blocked || BROWSER_OWN_HOSTS.has(message.host));
  if (message.type === "ask" && unasked) {
    call("net_answer", { session: session.id, id: message.id, decision: "deny" }).catch(() => {});
    return;
  }
  if (message.type !== "ask") return netFollow(session, message);
  message.host = site;
  const show = () => netFollow(session, message);
  if (!netListed(session, site)) return show();
  // Closed or answered elsewhere while the list was read: nothing left to ask.
  net.checking.add(`${session.id}:${message.id}`);
  netAnswerListed(session, message).then((done) => {
    if (net.checking.delete(`${session.id}:${message.id}`) && !done) show();
  });
}
/** Show what a sandbox says: its chat, the question cards, the pill and the panel. */
function netFollow(session, message) {
  chatOnNet(session, message);
  const key = `${session.id}:${message.id}`;
  if (message.type === "hello") {
    net.ports.set(session.id, { session, ports: message.ports || {} });
    loadNetAllowed();
    net.sessions.set(session.id, {
      session,
      had: new Set(),
      audit: !!message.audit,
      github: !!message.github,
      allow: message.allow || [],
      deny: message.deny || [],
      grants: netGrants(message.grants),
      sites: netSitesOf(message.history),
    });
    netRemember(net.sessions.get(session.id));
  } else if (message.type === "ports") {
    net.ports.set(session.id, { session, ports: message.ports || {} });
    refreshServices();
  } else if (message.type === "event") {
    const s = net.sessions.get(session.id);
    if (s) netTrack(s.sites, message);
  } else if (message.type === "rules") {
    const s = net.sessions.get(session.id);
    if (s) {
      s.allow = message.allow || [];
      s.deny = message.deny || [];
      s.grants = netGrants(message.grants, s.grants);
      netRemember(s);
    }
  } else if (message.type === "ask") {
    net.asks.set(key, { ...message, session, at: net.asks.get(key)?.at ?? Date.now() });
    // A chat rings itself (stepButtons → attention); another window rings its own terminals.
    if (!netHandledElsewhere(session) && (document.hidden || !document.hasFocus())) {
      sendDesktopNotif(netTabOf(session) || tabKeyForCwd(session.cwd), "Odesk", netAskText(message.host));
    }
  } else if (message.type === "settled") {
    net.asks.delete(key);
    net.checking.delete(key);
  } else if (message.type === "closed") {
    net.ports.delete(session.id);
    net.sessions.delete(session.id);
    for (const asks of [net.asks, net.checking])
      for (const k of [...asks.keys()]) if (k.startsWith(`${session.id}:`)) asks.delete(k);
  }
  renderNet();
}
/* ---------------------------------------------------------------- chat view (experimental)
   A Claude conversation shown as a chat instead of a terminal: `odev ai --structured` (chat.rs)
   still runs the agent in its sandbox, Odesk shows its messages and asks the user's yes or no.
   What the agent does is folded into a discreet "N steps" list per answer; the sandbox's network
   (netguard.rs: sites reached or blocked, questions, services opened) lands among those steps. */
const chats = new Map(); // conversation key → chat
function wantsChat(cur) {
  // Asked for from the chat (chatOpenTerminal): the agent's own terminal screen for that start.
  return !!state.prefs.chatView && !cur.asTerminal && !chatBlocker(cur);
}
/** The agents Sarang can show as a chat (its --structured), the other launcher that speaks it. */
const SARANG_CHAT_AGENTS = new Set(["claude", "agy", "copilot"]);
/** Whether the folder's own command (Settings → Advanced) starts with Sarang (chat.rs checks it too). */
const isSarangLauncher = (cur) => /(^|\/)sarang$/.test(launcherFor(cur.draft.cwd).trim().split(/\s+/)[0] || "");
/** Why a conversation stays in the terminal although the chat view is on, or "". */
function chatBlocker(cur) {
  const cli = cur.session?.agent || cur.draft?.cli || "claude";
  const name = AGENT_LABEL[cli] || cli;
  if (!isDefaultLauncher(cur)) {
    if (!isSarangLauncher(cur)) return T("chat.not_launcher");
    return SARANG_CHAT_AGENTS.has(cli) ? "" : T("chat.not_sarang_cli", { cli: name });
  }
  if (!state.aiOptions?.structured) return T("chat.not_plugin");
  if (cli !== "claude" && !state.aiOptions?.structured_agents) return T("chat.not_cli", { cli: name });
  return "";
}
function chatSend(c, message) {
  return call("chat_send", { id: c.id, message });
}
function chatNearBottom(c) {
  return c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight < 80;
}
/** Where the thread stops following an answer: the user's message still in view when it is short,
 * else its end, so that the answer can be read from its first line. Infinity: nothing holds it. */
function chatHoldTop(c) {
  const me = c.hold;
  if (!me?.isConnected) return Infinity;
  const box = me.getBoundingClientRect();
  const edge = box.height < c.log.clientHeight / 3 ? box.top : box.bottom;
  return Math.max(0, edge - c.log.getBoundingClientRect().top + c.log.scrollTop - 8);
}
/** To the end of the thread, but no further than the start of the answer being written: the
 * reader scrolls on as they read. Once they have, the thread follows its end again. */
function chatStick(c) {
  const top = chatHoldTop(c);
  if (c.log.scrollTop > top + 2) c.hold = null;
  c.log.scrollTop = Math.min(c.log.scrollHeight - c.log.clientHeight, c.hold ? top : Infinity);
}
/** To the end of a past just read back: what came faster than the page scrolled left it behind. */
function chatToEnd(c) {
  c.hold = null;
  c.atEnd = true; // hidden for now (another tab): it goes there once shown
  chatStick(c);
}
function chatAdd(c, parent, node) {
  const stick = chatNearBottom(c);
  parent.append(node);
  if (stick) chatStick(c);
  return node;
}
/* ---- A password or a key about to go to the AI: asked first. Looked for here, in the text alone: at once,
 * nothing runs and nothing leaves the window. Whole folders are gitleaks' work (secretsGate). */
const SECRET_KEYS = [
  ["GitHub", /\b(?:gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{60})/g],
  ["GitLab", /\bglpat-[\w-]{20}/g],
  ["Anthropic", /\bsk-ant-[\w-]{20}/g],
  ["OpenAI", /\bsk-(?!ant-)(?:[a-z]+-)?[A-Za-z0-9_]{20}/g],
  ["Google", /\bAIza[\w-]{35}/g],
  ["AWS", /\b(?:AKIA|ASIA)[A-Z0-9]{16}\b/g],
  ["Slack", /\bxox[abeoprs]-[\w-]{10}/g],
  ["Stripe", /\b[sr]k_live_[A-Za-z0-9]{16}/g],
  ["JWT", /(?<![\w-])eyJ[\w-]{10,2000}\.eyJ[\w-]{10}/g],
];
const SECRET_PRIVATE = /-----BEGIN [A-Z ]{0,40}PRIVATE KEY/g;
// https://user:password@host, then `password = "…"`: a value with letters and digits, not a call.
const SECRET_IN_URL = /\b[a-z][a-z0-9+.-]{1,20}:\/\/[^\s:/@]{1,100}:([^\s@/]{3,200})@/gi;
const SECRET_NAMED =
  /(?:password|passwd|pwd|passphrase|mot de passe|mdp|secret|token|api[_-]?key)["'`]?\s{0,3}[:=]\s{0,3}["'`]?((?=[^\s\d]{0,200}\d)(?=[^\sa-z]{0,200}[a-z])(?:[^\s"'`(),;<>{}$]|\$(?!\{)){8,200})(?=[\s"'`,;]|$)/gi;
/** Whether a word pasted alone looks made by a password manager: characters of every kind, mixed. */
function looksLikePassword(word) {
  if (!/^\S{10,128}$/.test(word) || !/[a-z]/.test(word) || !/[A-Z]/.test(word) || !/\d/.test(word)) return false;
  // A link, a path, an e-mail address, a call or an assignment.
  if (/^(?:[a-z][\w+.-]*:\/\/|[/~.]|[\w.+-]+@[\w-]+\.\w)|\w\(.*\)|\w=\w|->|=>/i.test(word)) return false;
  if (/[^\w\-./:]/.test(word)) return true;
  // Letters and digits only: a name keeps its words together (SaleOrderLine2), a password does not.
  const kinds = word.replace(/[a-z]/g, "a").replace(/[A-Z]/g, "A").replace(/\d/g, "0");
  const turns = [...kinds].filter((k, i) => i && k !== kinds[i - 1]).length;
  return !/[./:]/.test(word) && word.length >= 14 && turns / (word.length - 1) >= 0.42;
}
/** Words pasted that look like a password, to know them again in the message: in memory only. */
const pastedWords = new Set();
function notePasted(text) {
  const word = (text || "").trim();
  if (!state.prefs.secretGuard || !looksLikePassword(word)) return;
  pastedWords.add(word);
  if (pastedWords.size > 20) pastedWords.delete(pastedWords.values().next().value);
}
/** What looks like a secret in `text`: [{ label, value }]. `alone`: the text is itself a paste. */
function findSecrets(text, alone = false) {
  if (!state.prefs.secretGuard || !text) return [];
  const found = [];
  const add = (label, value) => found.some((f) => f.value.includes(value)) || found.push({ label, value });
  for (const [name, shape] of SECRET_KEYS)
    for (const [value] of text.matchAll(shape)) add(T("secret.key", { name }), value);
  for (const [value] of text.matchAll(SECRET_PRIVATE)) add(T("secret.private"), value);
  for (const shape of [SECRET_IN_URL, SECRET_NAMED])
    for (const [, value] of text.matchAll(shape)) add(T("secret.password"), value);
  const word = text.trim();
  if (alone && looksLikePassword(word)) add(T("secret.password"), word);
  for (const pasted of pastedWords) if (text.includes(pasted)) add(T("secret.password"), pasted);
  return found;
}
/** Asks whether the secrets `found` may go to the AI, naming each by its first characters only.
 * `what`: "send" (a message) or "paste" (in a conversation's terminal). */
function secretMayGo(found, what) {
  const names = [
    ...new Set(found.map((f) => (/^-----/.test(f.value) ? f.label : `${f.label} (${f.value.slice(0, 3)}…)`))),
  ];
  const more = names.length > 5 ? ["…"] : [];
  return askUser(T(`secret.${what}_ask`, { found: [...names.slice(0, 5), ...more].join(", ") }), {
    title: T("secret.title"),
    ok: T(`secret.${what}_ok`),
    cancel: T(`secret.${what}_cancel`),
    note: T("secret.note"),
  });
}
/** True when the message written waits for the user's word on a secret in it; it goes once accepted. */
function chatHoldSecret(c) {
  const text = c.input.value;
  const accepted = c.secretOk === text;
  c.secretOk = null;
  const found = accepted ? [] : findSecrets(text);
  if (!found.length) return false;
  void secretMayGo(found, "send").then((yes) => {
    if (!yes || c.ended || c.input.value !== text) return;
    c.secretOk = text;
    // The AI may have started or ended an answer meanwhile: Send would then stop it.
    if (c.busy) chatQueueAdd(c);
    else c.input.form.requestSubmit();
  });
  return true;
}
function chatComposer(c) {
  const box = el("form", "cv-composer");
  const input = el("textarea", "cv-input");
  input.rows = 1;
  input.placeholder = T("chat.placeholder");
  const row = el("div", "cv-composer-row");
  const attach = el("button", "cv-pill cv-attach");
  attach.append(icon("paperclip"));
  attach.type = "button";
  attach.title = T("chat.attach");
  attach.setAttribute("aria-label", T("chat.attach"));
  attach.onclick = () => chatPickFiles(c);
  c.opts = { model: { current: "", list: [] }, effort: { current: "", list: [] } };
  c.model = chatChip(c, "model");
  c.effort = chatChip(c, "effort");
  c.autoChip = chatAutoButton(c);
  c.queueBtn = el("button", "cv-go queue", "↑");
  c.queueBtn.type = "button";
  c.queueBtn.title = T("chat.queue_tip");
  c.queueBtn.hidden = true;
  c.queueBtn.onclick = () => chatQueueAdd(c);
  c.go = el("button", "cv-go", "↑");
  c.go.type = "submit";
  row.append(attach, c.model, c.effort, c.autoChip, el("span", "cv-spacer"), voiceButton(c), c.queueBtn, c.go);
  chatChips(c);
  // Pending approvals and queued follow-up messages dock on top of the text area, in the same frame.
  c.approvals = el("div", "cv-approvals");
  c.queueBox = el("div", "cv-queue");
  c.queued = [];
  c.images = [];
  c.files = []; // files the next message mentions: paths, relative to the conversation's folder
  c.thumbs = el("div", "cv-thumbs");
  box.append(c.approvals, c.queueBox, c.thumbs, input, c.voiceBar, row);
  box.onsubmit = (e) => {
    e.preventDefault();
    if (c.busy) {
      c.manualStop = true;
      return c.proto.stop?.(c);
    }
    if (c.preparing) return chatQueueAdd(c);
    chatSlashClose(c);
    const text = input.value.trim();
    if (!text && !c.images.length && !c.files.length) return;
    if (chatHoldSecret(c)) return;
    if (chatTrySlash(c, text, c.images, c.files)) {
      input.value = "";
      input.style.height = "";
      return;
    }
    if (voice.c === c) voiceStop();
    const images = c.images.splice(0);
    const files = c.files.splice(0);
    chatThumbs(c);
    input.value = "";
    input.style.height = "";
    chatQueueSyncBtn(c);
    chatUser(c, text, images, files);
  };
  input.oninput = () => {
    voiceKeep(c);
    chatGrow(input);
    chatSlashSync(c);
    chatQueueSyncBtn(c);
  };
  input.addEventListener("paste", (e) => chatPaste(c, e));
  input.addEventListener("keydown", (e) => chatPasteKey(c, e));
  input.onkeydown = (e) => {
    if (chatSlashKey(c, e) || chatQueueKey(c, e)) return;
    if (e.key === "Escape" && voiceKeep(c)) return e.preventDefault();
    if (e.key === "Escape" && c.infoPop && !c.infoPop.hidden) {
      e.preventDefault();
      chatInfoHide(c);
      return;
    }
    // Escape stops the answer under way, as in Claude Code or ChatGPT.
    if (e.key === "Escape" && c.busy) {
      e.preventDefault();
      e.stopPropagation();
      c.manualStop = true;
      c.proto.stop?.(c);
      return;
    }
    // Shift+Tab cycles the modes, as in Claude Code in a terminal. WebKitGTK names the key
    // ISO_Left_Tab when Shift is held (see comboOf).
    const tab = e.key === "Tab" || e.key === "ISO_Left_Tab";
    if (tab && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      chatCycleMode(c);
      return;
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      if (chatQueueEnter(c, e)) return;
      if (c.busy) chatQueueAdd(c);
      else box.requestSubmit();
    }
  };
  c.input = input;
  return box;
}
/* ---- Dictation (prototype): the microphone fills the message, sent by itself after a silence.
   The sound is cut into phrases here, and turned into text on this computer (voice.rs). */
const voice = { c: null, run: null };
const VOICE_RATE = 16000; // what whisper reads
const VOICE_PIECE_MS = 100; // voice-worklet.js
const VOICE_PAUSE_MS = 700; // a silence this long ends a phrase
const VOICE_MIN_MS = 300; // shorter is a click or a cough
const VOICE_MAX_MS = 25000; // whisper reads 30 s at a time
const VOICE_LOW_HZ = 150; // lower is not a voice
const VOICE_DRAFT_MS = 1500; // said since the last draft before a new one
const VOICE_SLOW_MS = 6000; // a phrase longer to write than this, and than itself: too slow
const VOICE_DEAF_S = 6; // listening this long without a voice: says so
const VOICE_ROOM_PIECES = 40; // 4 s, whose quiet moments are the noise of the room
/** Cuts the sound into phrases: call it with each piece, it answers `{ speaking, phrase }`, the
 * phrase (a list of pieces) once it is over. Speech is what stands out of the room's own noise,
 * followed all along: a noisy room would else be one endless phrase. */
function voiceCutter(rate) {
  const levels = []; // of the last seconds, speech included: nobody speaks that long without a gap
  const keep = 1 - (2 * Math.PI * VOICE_LOW_HZ) / rate;
  const filter = [0, 0, 0]; // the last sample, once and twice filtered
  let before = []; // the pieces just before the voice rose, or its first syllable is lost
  let phrase = null;
  let peak = 0;
  let quiet = 0;
  let voiced = 0;
  /** How loud a piece is, without what is lower than a voice: a microphone's constant offset or the
   * hum of the mains would else cover it. */
  const levelOf = (piece) => {
    let sum = 0;
    for (const x of piece) {
      const once = keep * (filter[1] + x - filter[0]);
      filter[2] = keep * (filter[2] + once - filter[1]);
      filter[0] = x;
      filter[1] = once;
      sum += filter[2] ** 2;
    }
    return Math.sqrt(sum / piece.length);
  };
  const end = () => {
    const said = voiced * VOICE_PIECE_MS >= VOICE_MIN_MS ? phrase : null;
    phrase = null;
    peak = quiet = voiced = 0;
    return said;
  };
  // Not the quietest moment of all: a noise that wavers stays well above it, and no phrase would end.
  const room = () => [...levels].sort((a, b) => a - b)[Math.floor(levels.length / 5)];
  /** Whether someone speaks. Going on takes less than starting, the end of a sentence being said
   * lower, but more than a trace of the voice: a microphone that adjusts itself raises the noise
   * as soon as nobody speaks. */
  const isLoud = (level) => {
    if (!phrase) return level > Math.max(0.0012, room() * 2.1);
    const recent = levels.slice(-3).reduce((sum, x) => sum + x, 0) / 3;
    return recent > Math.max(0.0007, room() * 1.5, peak * 0.08);
  };
  return {
    push(piece) {
      const level = levelOf(piece);
      levels.push(level);
      if (levels.length > VOICE_ROOM_PIECES) levels.shift();
      const loud = isLoud(level);
      if (!phrase) {
        before = [...before, piece].slice(-3);
        if (!loud) return { speaking: false, phrase: null };
        phrase = before;
        before = [];
      } else phrase.push(piece);
      peak = Math.max(peak, level);
      if (loud) voiced++;
      quiet = loud ? 0 : quiet + 1;
      const over = quiet * VOICE_PIECE_MS >= VOICE_PAUSE_MS || phrase.length * VOICE_PIECE_MS >= VOICE_MAX_MS;
      return over ? { speaking: false, phrase: end() } : { speaking: true, phrase: null };
    },
    flush: () => (phrase ? end() : null),
    current: () => phrase || [],
    levels: () => ({ loudest: Math.max(0, ...levels), room: levels.length ? room() : 0 }),
  };
}
/** The pieces of a phrase as 16-bit samples at whisper's rate. */
function voicePcm(pieces, rate) {
  const all = new Float32Array(pieces.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of pieces) {
    all.set(p, at);
    at += p.length;
  }
  const step = rate / VOICE_RATE;
  const out = new Int16Array(Math.floor(all.length / step));
  for (let i = 0; i < out.length; i++) {
    // The mean of the samples it stands for: picking one of them would fold the hiss into the voice.
    const from = Math.floor(i * step);
    const to = Math.max(from + 1, Math.floor((i + 1) * step));
    let sum = 0;
    for (let j = from; j < to; j++) sum += all[j];
    out[i] = Math.max(-1, Math.min(1, sum / (to - from))) * 32767;
  }
  return new Uint8Array(out.buffer);
}
function voiceButton(c) {
  const b = el("button", "cv-go cv-mic");
  b.type = "button";
  b.append(icon("mic"));
  b.title = T("voice.start");
  b.setAttribute("aria-label", T("voice.start"));
  b.setAttribute("aria-pressed", "false");
  b.onclick = () => (voice.c === c ? voiceStop(true) : voiceStart(c));
  c.mic = b;
  c.voiceBar = el("div", "cv-voice");
  c.voiceBar.setAttribute("role", "status");
  c.voiceBar.hidden = true;
  return b;
}
/** Offer to install the program that writes what is said, in a task the user can follow. */
async function voiceInstall(command) {
  if (!command) return toast(T("voice.no_engine"), true);
  const yes = await askUser(T("voice.engine_text"), {
    title: T("voice.model_title"),
    ok: T("voice.engine_ok"),
    cancel: T("confirm.cancel"),
    enterOk: true,
  });
  if (yes) runTask(T("voice.engine_task"), command, (ok) => ok !== false && toast(T("voice.engine_done")));
}
/** What dictation needs is there: offers the model's download, says how to get the rest. */
async function voiceReady() {
  const precise = state.prefs.voiceModel === "precise";
  const has = await call("voice_status", { precise }).catch(() => null);
  if (!has) return false;
  if (!has.engine) return (await voiceInstall(has.install), false);
  if (!has.missing_mb) return true;
  const yes = await askUser(T("voice.model_text", { mb: has.missing_mb }), {
    title: T("voice.model_title"),
    ok: T("voice.model_ok"),
    cancel: T("confirm.cancel"),
    enterOk: true,
  });
  if (!yes) return false;
  toast(T("voice.model_busy"));
  const done = await call("voice_fetch_model", { precise }).then(
    () => true,
    () => false,
  );
  if (done) toast(T("voice.model_done"));
  return false; // the user clicks again when they are ready to speak
}
async function voiceStart(c) {
  if (voice.starting) return;
  voice.starting = true;
  try {
    if (!(await voiceReady()) || c.ended) return;
    voiceStop();
    await voiceOpen(c);
  } catch (e) {
    voiceStop();
    toast(T("voice.no_mic"), true, String(e));
  } finally {
    voice.starting = false;
  }
}
async function voiceOpen(c) {
  if (!navigator.mediaDevices?.getUserMedia) throw new Error("getUserMedia");
  const run = {
    cut: null,
    heard: Date.now(),
    phrase: 0,
    drafted: 0,
    slot: { at: 0, text: "" },
    pending: 0,
    queue: Promise.resolve(),
    timer: 0,
    left: 0,
  };
  voice.c = c;
  voice.run = run;
  run.stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
  });
  run.ctx = new AudioContext();
  await run.ctx.resume(); // may start paused, so long after the click
  await run.ctx.audioWorklet.addModule("voice-worklet.js");
  // Stopped while the system was asking for the microphone.
  if (voice.run !== run) return voiceClose(run);
  run.cut = voiceCutter(run.ctx.sampleRate);
  // Both kept on `run`: a node nothing refers to may be collected, and the sound stops coming.
  run.tap = new AudioWorkletNode(run.ctx, "voice-tap", { numberOfOutputs: 0 });
  run.tap.port.onmessage = (e) => voicePiece(c, run, e.data);
  run.source = run.ctx.createMediaStreamSource(run.stream);
  run.source.connect(run.tap);
  run.heard = Date.now();
  // Not on a piece of sound: there may be none at all.
  run.watch = setInterval(() => voiceBar(c, run), 1000);
  c.mic.setAttribute("aria-pressed", "true");
  c.mic.title = T("voice.stop");
  c.mic.setAttribute("aria-label", T("voice.stop"));
  voiceBar(c, run);
  c.input.focus();
}
function voiceClose(run) {
  clearInterval(run.timer);
  clearInterval(run.watch);
  run.stream?.getTracks().forEach((t) => t.stop());
  run.ctx?.close().catch(() => {});
}
/** The microphone is off. `keep`: the phrase under way is still written, but nothing is sent. */
function voiceStop(keep = false) {
  const { c, run } = voice;
  voice.c = voice.run = null;
  if (!run) return;
  voiceClose(run);
  const last = keep && run.cut?.flush();
  if (last) voiceWrite(c, run, last);
  c.voiceQueue = run.queue;
  c.mic.setAttribute("aria-pressed", "false");
  c.mic.title = T("voice.start");
  c.mic.setAttribute("aria-label", T("voice.start"));
  voiceBar(c, run);
}
/** The microphone is off and all that was said is written: before the message is used. */
async function voiceSettle(c) {
  if (voice.c === c) voiceStop(true);
  await c.voiceQueue;
}
function voicePiece(c, run, piece) {
  if (voice.run !== run) return;
  // Never listening to a conversation the user no longer sees.
  if (c.ended || !c.root.offsetParent) return voiceStop();
  const { speaking, phrase } = run.cut.push(piece);
  if (speaking) {
    voiceHold(run);
    run.heard = Date.now();
  }
  if (speaking) voiceDraft(c, run);
  if (phrase) voiceWrite(c, run, phrase);
  else if (!speaking && run.drafted) voiceForget(c, run);
  if (speaking !== run.speaking) {
    run.speaking = speaking;
    voiceBar(c, run);
  }
}
/** Write `text` in the message as what a phrase says, instead of what its `slot` said before. What
 * the user changed meanwhile, or sent, is theirs: false, and nothing is written. */
function voicePut(c, slot, text) {
  const { input } = c;
  const { value, selectionStart, selectionEnd } = input;
  if (!slot.text) {
    const had = value.trimEnd();
    slot.at = had ? had.length + 1 : 0;
    input.value = had && text ? `${had} ${text}` : had + text;
  } else {
    // Moved when the phrase before it got its final text.
    const at = value.startsWith(slot.text, slot.at) ? slot.at : value.indexOf(slot.text);
    if (at < 0) return false;
    const end = at + slot.text.length;
    input.value = value.slice(0, at) + text + value.slice(end);
    const moved = (pos) => (pos >= end ? pos + text.length - slot.text.length : Math.min(pos, at + text.length));
    input.setSelectionRange(moved(selectionStart), moved(selectionEnd));
    slot.at = at;
  }
  slot.text = text;
  chatGrow(input);
  chatQueueSyncBtn(c);
  input.dispatchEvent(new Event("voicetext"));
  return true;
}
/** What was being heard was no phrase after all (a cough). */
function voiceForget(c, run) {
  if (run.slot.text) voicePut(c, run.slot, "");
  run.slot = { at: 0, text: "" };
  run.phrase++;
  run.drafted = 0;
}
/** While the user speaks, what they said so far, read again from the start of the phrase each time,
 * in the message. One at a time, and none while a phrase is being written. */
async function voiceDraft(c, run) {
  const said = run.cut.current();
  if (!state.prefs.voiceDraft || run.drafting || run.pending) return;
  if ((said.length - run.drafted) * VOICE_PIECE_MS < VOICE_DRAFT_MS) return;
  run.drafted = said.length;
  run.drafting = true;
  const phrase = run.phrase;
  const headers = { lang: state.prefs.voiceLang, draft: "1" };
  // A draft that fails is only missing: the phrase itself says what goes wrong.
  const text = await invoke("voice_transcribe", voicePcm(said, run.ctx.sampleRate), { headers }).catch(() => "");
  run.drafting = false;
  if (!text || phrase !== run.phrase || voice.run !== run) return;
  voicePut(c, run.slot, text);
}
/** "More accurate" without a graphics chip takes longer than speaking: back to "Fast", and said.
 * Twice in a row, as a chip's very first phrase is slow too. */
function voicePace(precise, took, pieces) {
  const slow = precise && took > Math.max(VOICE_SLOW_MS, pieces * VOICE_PIECE_MS);
  voice.slow = slow ? (voice.slow || 0) + 1 : 0;
  if (voice.slow < 2 || state.prefs.voiceModel !== "precise") return;
  voice.slow = 0;
  setPref("voiceModel", "fast");
  toast(T("voice.too_slow"));
}
/** One phrase after the other, or a short one would be written before the long one it follows. */
function voiceWrite(c, run, phrase) {
  const pcm = voicePcm(phrase, run.ctx.sampleRate);
  const slot = run.slot;
  run.slot = { at: 0, text: "" };
  const draft = c.draft?.(); // New conversation: another one may be open once the text is there
  run.pending++;
  run.phrase++; // a draft still on its way is too late
  run.drafted = 0;
  voiceBar(c, run);
  run.queue = run.queue.then(async () => {
    const headers = { lang: state.prefs.voiceLang };
    const precise = state.prefs.voiceModel === "precise";
    if (precise) headers.precise = "1";
    const start = Date.now();
    const text = await invoke("voice_transcribe", pcm, { headers }).catch((e) => {
      toast(T("voice.failed"), true, String(e));
      return slot.text; // better than nothing
    });
    voicePace(precise, Date.now() - start, phrase.length);
    run.pending--;
    const wanted = !c.ended && draft === c.draft?.() && (text || slot.text);
    if (wanted && voicePut(c, slot, text) && text) run.said = !c.neverSends;
    voiceCountdown(c, run);
  });
}
/** Everything said is written: sent after the wait chosen in Settings, unless the user goes on. */
function voiceCountdown(c, run) {
  const wait = Number(state.prefs.voiceDelay);
  if (voice.run === run && wait && run.said && !run.pending && !run.speaking && !run.timer) {
    run.left = wait;
    run.timer = setInterval(() => {
      if (--run.left > 0) return voiceBar(c, run);
      voiceSend(c);
    }, 1000);
  }
  voiceBar(c, run);
}
function voiceHold(run) {
  clearInterval(run.timer);
  run.timer = 0;
}
/** The user takes over (typing, Cancel, Escape): what is written waits for them, until they speak again. */
function voiceKeep(c) {
  if (voice.c !== c || !voice.run.timer) return false;
  voiceHold(voice.run);
  voice.run.said = false;
  voiceBar(c, voice.run);
  return true;
}
/** Sent as Enter does, in the queue when the AI is busy: never as an answer to its questions. The
 * microphone is then off, not to send on what is said in the room. */
function voiceSend(c) {
  voiceStop();
  if (c.busy) chatQueueAdd(c);
  else c.input.form.requestSubmit();
}
function voiceState(run) {
  if (run.timer) return "sending";
  if (run.pending && !run.speaking) return "writing";
  // Only before the first phrase: the user may well have finished.
  const deaf = !run.speaking && !run.phrase && Date.now() - run.heard > VOICE_DEAF_S * 1000;
  return deaf ? "deaf" : "listening";
}
/** How loud the voice and the room are, from 0 to 10000: 0 and 0 when no sound comes at all. */
function voiceLevels(run) {
  const { loudest = 0, room = 0 } = run.cut?.levels() || {};
  return { voice: Math.round(loudest * 10000), room: Math.round(room * 10000) };
}
/** The button says that it listens, by pulsing, and stronger on a voice. The line under the message is
 * only there for more: a phrase being written, the countdown, or what is wrong. */
function voiceBar(c, run) {
  const on = voice.run === run;
  const bar = c.voiceBar;
  c.mic.classList.toggle("speaking", on && !!run.speaking);
  const key = voiceState(run);
  bar.hidden = (!on && !run.pending) || key === "listening";
  if (bar.hidden) return bar.replaceChildren();
  const parts = [el("span", "", T(`voice.${key}`, { n: run.left, ...voiceLevels(run) }))];
  if (key === "sending") {
    const cancel = el("button", "cv-btn", T("voice.cancel"));
    cancel.type = "button";
    cancel.onclick = () => voiceKeep(c);
    parts.push(cancel);
  }
  bar.replaceChildren(...parts);
}
/* ---- Stacked follow-up messages queued while the agent is busy, with Send now / Edit / Remove. */
const chatHasDraft = (c) => !!(c.input?.value.trim() || c.images?.length || c.files?.length);
function chatQueueSyncBtn(c) {
  if (!c.queueBtn) return;
  c.queueBtn.hidden = !c.busy || !chatHasDraft(c);
}
/** An Enter this soon after the one that queued a message is a double press, not a wish to stop the answer. */
const QUEUE_ENTER_MS = 500;
/** Enter in the empty box sends what waits, as "Send now" does. True when the key is dealt with: nothing
 * goes on a double press or a held key, nor over a question of the agent, which it would dismiss. */
function chatQueueEnter(c, e) {
  if (!c.queued.length || chatHasDraft(c)) return false;
  const early = e.repeat || Date.now() - c.queuedAt < QUEUE_ENTER_MS;
  if (!early && !c.waiting && !c.preparing && !c.sendNowPending) chatQueueSendSoon(c);
  return true;
}
function chatQueueAdd(c) {
  chatSlashClose(c);
  const text = c.input.value.trim();
  if (!text && !c.images.length && !c.files.length) return;
  if (chatHoldSecret(c)) return;
  // Local slash popovers (/usage, /model…) still run right away even while busy, not before the
  // agent is there: they wait for it, as the messages do.
  if (!c.preparing && !c.images.length && !c.files.length && text.startsWith("/")) {
    chatCmdUsed(c, text);
    const cmd = text.slice(1).split(/\s+/)[0]?.toLowerCase() || "";
    const alias = { quota: "usage", effort: "thinking" }[cmd] || cmd;
    const builtin = chatBuiltinCmds(c).find((x) => x.name === alias);
    if (builtin && !text.includes(" ")) {
      c.input.value = "";
      c.input.style.height = "";
      chatQueueSyncBtn(c);
      builtin.run();
      return;
    }
  }
  if (voice.c === c) voiceStop();
  c.queued.push({ text, images: c.images.splice(0), files: c.files.splice(0) });
  c.queuedAt = Date.now();
  chatThumbs(c);
  c.input.value = "";
  c.input.style.height = "";
  chatQueueSyncBtn(c);
  chatQueueDraw(c);
}
/** What goes in the next message: all that waits, so that the agent reads the conversation again once
 * and not for each. A command only works alone, and so goes one picked with "Send now". */
function chatQueueBatch(c) {
  const alone = (item) => item.alone || item.text.startsWith("/");
  if (!c.queued.length || alone(c.queued[0])) return c.queued.slice(0, 1);
  const end = c.queued.findIndex(alone);
  return end < 0 ? [...c.queued] : c.queued.slice(0, end);
}
/** Over several messages: says they go together, and sends them without waiting. */
function chatQueueHead(c) {
  const n = chatQueueBatch(c).length;
  if (n < 2) return [];
  const head = el("div", "cv-queue-head");
  head.append(el("span", "cv-queue-text", T("chat.queue_together", { n })));
  if (!c.preparing) {
    const all = el("button", "cv-btn", T("chat.queue_all_now"));
    all.type = "button";
    all.title = T("chat.queue_all_now_tip");
    all.append(el("kbd", "", T("chat.queue_key")));
    all.onclick = () => chatQueueSendSoon(c);
    head.append(all);
  }
  return [head];
}
function chatQueueDraw(c) {
  if (!c.queueBox) return;
  // The key is shown on the button that does the same: the first message's, or the one for them all.
  const together = chatQueueBatch(c).length > 1;
  c.queueBox.replaceChildren(
    ...chatQueueHead(c),
    ...c.queued.map((item, idx) => {
      const row = el("div", "cv-queue-item");
      const extra = item.images.length + item.files.length;
      const label = el("span", "cv-queue-text", item.text.replace(/\s+/g, " "));
      if (extra) label.append(item.text ? " · " : "", icon("paperclip"), ` ${extra}`);
      label.title = item.text || label.textContent;
      const actions = el("div", "cv-queue-actions");
      const now = el("button", "cv-btn primary", T("chat.queue_send_now"));
      now.type = "button";
      now.title = T("chat.queue_send_now_tip");
      if (!idx && !together) now.append(el("kbd", "", T("chat.queue_key")));
      now.onclick = () => chatQueueSendNow(c, idx);
      const edit = el("button", "cv-btn cv-queue-ic");
      edit.append(icon("pencil"));
      edit.type = "button";
      edit.title = T(idx === c.queued.length - 1 ? "chat.queue_edit_last" : "chat.queue_edit");
      edit.setAttribute("aria-label", T("chat.queue_edit"));
      edit.onclick = () => chatQueueEdit(c, idx);
      const rm = el("button", "cv-btn cv-queue-ic");
      rm.append(icon("close"));
      rm.type = "button";
      rm.title = T("chat.queue_remove");
      rm.setAttribute("aria-label", T("chat.queue_remove"));
      rm.onclick = () => {
        c.queued.splice(idx, 1);
        chatQueueDraw(c);
      };
      if (!c.preparing) actions.append(now);
      actions.append(edit, rm);
      row.append(icon("clock", "cv-queue-wait"), label, actions);
      return row;
    }),
  );
}
/** ↑ at the start of the box takes back the last waiting message, as in Claude Code: anywhere else
 * the arrow moves in the text. */
function chatQueueKey(c, e) {
  if (e.key !== "ArrowUp" || e.shiftKey || e.ctrlKey || e.altKey || e.metaKey || e.isComposing) return false;
  if (!c.queued.length || c.input.selectionStart || c.input.selectionEnd) return false;
  e.preventDefault();
  chatQueueEdit(c, c.queued.length - 1);
  return true;
}
function chatQueueEdit(c, idx) {
  const [item] = c.queued.splice(idx, 1);
  if (!item) return;
  c.input.value = c.input.value ? `${item.text}\n${c.input.value}` : item.text;
  c.images.unshift(...item.images);
  c.files.unshift(...item.files);
  chatThumbs(c);
  chatGrow(c.input);
  chatQueueSyncBtn(c);
  chatQueueDraw(c);
  c.input.focus();
  c.input.setSelectionRange(item.text.length, item.text.length);
}
function chatQueueSendNow(c, idx) {
  const [item] = c.queued.splice(idx, 1);
  if (!item) return;
  item.alone = true;
  c.queued.unshift(item);
  chatQueueDraw(c);
  chatQueueSendSoon(c);
}
/** The answer under way is stopped, if any, for what waits first in the queue. */
function chatQueueSendSoon(c) {
  if (!c.busy) return chatQueueFlush(c);
  c.sendNowPending = true;
  c.manualStop = false;
  c.proto.stop?.(c);
}
function chatQueueFlush(c) {
  if (c.busy || c.ended || c.preparing || !c.queued?.length) return false;
  const batch = chatQueueBatch(c);
  c.queued.splice(0, batch.length);
  chatQueueDraw(c);
  const [first] = batch;
  // One of Odesk's own (/model…) takes no turn: what waits after it goes on.
  if (batch.length === 1 && chatTrySlash(c, first.text, first.images, first.files)) return c.busy || chatQueueFlush(c);
  chatUser(
    c,
    batch
      .map((item) => item.text)
      .filter(Boolean)
      .join("\n\n"),
    batch.flatMap((item) => item.images),
    batch.flatMap((item) => item.files),
  );
  return true;
}
/* ---- Unified slash-command palette and dismissible info popovers (/usage, /context…) for all 4 LLMs. */
const CHAT_CMD_SKIP = new Set([
  "usage",
  "quota",
  "model",
  "thinking",
  "effort",
  "auto",
  "login",
  "logout",
  "clear",
  "new",
  "vim",
  "theme",
  "terminal-setup",
  "config",
  "statusline",
  "keybindings",
  "permissions",
  "exit",
  "quit",
  "mcp",
  "ide",
  "release-notes",
  "bug",
]);
const CHAT_INFO_CMDS = new Set(["context", "cost", "doctor", "status", "stats", "help"]);
function chatBuiltinCmds(c) {
  const list = [{ name: "usage", desc: T("chat.cmd_usage"), run: () => chatUsagePop(c) }];
  if (c.proto === claudeProto || c.acpUsage?.size)
    list.push({ name: "context", desc: T("chat.cmd_context"), run: () => void chatContextPop(c) });
  if (c.opts.model.list.length > 1) list.push({ name: "model", desc: T("chat.cmd_model"), run: () => c.model.click() });
  if (c.opts.effort.list.length)
    list.push({ name: "thinking", desc: T("chat.cmd_thinking"), run: () => c.effort.click() });
  if (chatModeList(c).length > 1) list.push({ name: "mode", desc: T("chat.cmd_mode"), run: () => c.autoChip.click() });
  if (c.proto === claudeProto) list.push({ name: "plan", desc: T("chat.cmd_plan"), run: () => chatSetMode(c, "plan") });
  if (chatAutoOffered(c)) list.push({ name: "auto", desc: T("chat.cmd_auto"), run: () => chatSetAuto(c, !c.autoMode) });
  if (chatRemoteOffered(c))
    list.push({ name: "remote-control", desc: T("chat.cmd_remote"), run: () => void chatRemoteControl(c) });
  if (chatTerminalOffered(c))
    list.push({ name: "terminal", desc: T("chat.cmd_terminal"), run: () => void chatOpenTerminal(c) });
  if (LOGIN_COMMAND[c.agent]) {
    list.push({
      name: "login",
      desc: T("chat.cmd_login", { agent: c.agentName }),
      run: () => openBpTerm(termDir(), LOGIN_COMMAND[c.agent]),
    });
  }
  if (c.agent === "agy")
    list.push({ name: "artifact", desc: T("chat.cmd_artifact"), run: () => void chatArtifacts(c) });
  list.push(
    { name: "clear", desc: T("chat.cmd_clear"), run: () => void chatClear(c) },
    { name: "new", desc: T("chat.cmd_new"), run: () => openWizard(c.cwd) },
  );
  return list;
}
/** The agents that can be started with their own remote control on (`odev ai --remote-control`). */
const REMOTE_AGENTS = new Set(["claude", "agy"]);
/** Whether this chat can hand its conversation to the agent's remote control: odev knows how, and
 * Claude is on Anthropic's own server (its remote control goes through the user's Claude account). */
function chatRemoteOffered(c) {
  const key = c.t.key || c.key;
  const cur = state.current?.key === key ? state.current : null;
  return (
    REMOTE_AGENTS.has(c.agent) &&
    !!state.aiOptions?.remote_control &&
    !otherAiServer(key) &&
    !!cur &&
    isDefaultLauncher(cur)
  );
}
/** The chat goes, its terminal underneath shows again: what the agent's own screen is drawn in. */
function chatToTerminal(key) {
  const c = chats.get(key);
  if (!c) return;
  // Before its agent is stopped: its end would be taken for the end of the terminal started next.
  c.unlisten?.forEach((un) => un());
  clearInterval(c.followTimer);
  chatBusy(c, false);
  c.root.remove();
  chats.delete(key);
  delete c.t.term.focus; // the terminal's own again
}
/** /remote-control: the agents only have it in their terminal screen. The conversation is started
 * again there with it on, once the user has agreed to open it to their other devices. */
async function chatRemoteControl(c) {
  const cur = state.current;
  if (!cur || cur.key !== (c.t.key || c.key)) return;
  if (c.busy) return toast(T("chat.remote_busy"), true);
  if (!cur.session) return toast(T("chat.remote_wait"), true);
  const yes = await askUser(T("chat.remote_text", { agent: c.agentName }), {
    title: T("chat.remote_title"),
    ok: T("chat.remote_ok"),
    cancel: T("chat.remote_cancel"),
  });
  if (!yes || state.current !== cur) return;
  cur.remote = true;
  await chatOpenTerminal(c);
}
/** Whether this chat's conversation can be shown in its terminal: it is the one in front, and no
 * other window has it (a chat that only follows it has nothing to start). */
function chatTerminalOffered(c) {
  return state.current?.key === (c.t.key || c.key) && !c.follow && !c.ended;
}
/** /terminal: the conversation is started again in the agent's own terminal screen, for what the
 * agent only has there (some of its commands). The start after that one is a chat again. */
async function chatOpenTerminal(c) {
  const cur = state.current;
  if (!cur || cur.key !== (c.t.key || c.key)) return;
  if (c.busy) return toast(T("chat.terminal_busy"), true);
  if (!cur.session) return toast(T("chat.terminal_wait"), true);
  chatToTerminal(cur.key);
  cur.asTerminal = true;
  await relaunch();
}
/** A command typed by hand that this agent does not offer to a chat: a slip, or one it keeps for
 * its terminal screen (/config, /resume…). Not a path nor a sentence that starts with a slash. */
function chatUnknownCmd(c, cmd, rest) {
  if (rest.length || !/^[a-z][\w:-]*$/.test(cmd) || !c.agentCmds || !chatTerminalOffered(c)) return false;
  return !chatAllCmds(c).some((x) => x.name.toLowerCase() === cmd || x.aliases?.includes(cmd));
}
/** Said in the thread rather than sent as if it were a message, with the two ways on. */
function chatUnknownCmdNote(c, text) {
  const note = el("div", "cv-end cv-unknown", T("chat.cmd_unknown", { cmd: text, agent: c.agentName }));
  const button = (label, run) => {
    const b = el("button", "cv-btn", T(label));
    b.type = "button";
    b.onclick = () => {
      note.remove();
      run();
    };
    note.append(" ", b);
  };
  button("chat.cmd_unknown_terminal", () => void chatOpenTerminal(c));
  button("chat.cmd_unknown_send", () => chatUser(c, text));
  chatAdd(c, c.col, note);
}
function chatAllCmds(c) {
  const builtins = chatBuiltinCmds(c);
  const seen = new Set(builtins.map((x) => x.name));
  const extra = [];
  for (const x of c.agentCmds || []) {
    const name = String(x.name || "").replace(/^\//, "");
    if (!name || seen.has(name) || CHAT_CMD_SKIP.has(name)) continue;
    seen.add(name);
    extra.push({ name, desc: x.desc || "", hint: x.hint || "", aliases: x.aliases || [] });
  }
  return [...builtins, ...extra];
}
/** The commands and skills Claude lists: at its start with what they do, then by name with each
 * message, when some may have been added. */
function claudeCommands(c, commands) {
  if (!Array.isArray(commands) || !commands.length) return;
  const known = new Map((c.agentCmds || []).map((x) => [x.name, x]));
  const listed = commands.map((x) => (typeof x === "string" ? { name: x } : x));
  // Claude Code's own plumbing, of no use typed by hand.
  c.agentCmds = listed
    .filter((x) => x.name && !x.name.startsWith("__"))
    .map((x) => ({
      name: x.name,
      desc: x.description || known.get(x.name)?.desc || "",
      hint: x.argumentHint || known.get(x.name)?.hint || "",
      aliases: x.aliases || known.get(x.name)?.aliases || [],
    }));
  // "/" typed before they were known: shown now.
  if (c.cmdMenu && !c.cmdMenu.hidden && c.input.value.startsWith("/")) chatSlashSync(c);
}
/** How well a command answers what was typed after "/": its name, another name of it, the start of
 * one, a part of one, then what it does; 0 for not at all. */
function chatCmdRank(x, q) {
  const names = [x.name, ...(x.aliases || [])].map((n) => n.toLowerCase());
  if (names.includes(q)) return 4;
  if (names.some((n) => n.startsWith(q))) return 3;
  if (names.some((n) => n.includes(q))) return 2;
  return x.desc.toLowerCase().includes(q) ? 1 : 0;
}
/** First in the "/" menu, and so run by a plain Enter: never those that drop the conversation from
 * view, sign in again or let the agent act alone. */
const CHAT_CMD_NOT_RECENT = new Set(["clear", "new", "login", "auto"]);
const CHAT_RECENT_MAX = 4;
const chatRecentCmds = (c) => state.prefs.chatRecentCmds?.[c.agent] || [];
/** The command `text` starts with, if this chat has it, becomes the latest used with this agent. */
function chatCmdUsed(c, text) {
  const typed = /^\/(\S+)/.exec(text)?.[1].toLowerCase();
  const name = typed && chatAllCmds(c).find((x) => x.name.toLowerCase() === typed || x.aliases?.includes(typed))?.name;
  if (!name || CHAT_CMD_NOT_RECENT.has(name)) return;
  const recent = [name, ...chatRecentCmds(c).filter((x) => x !== name)].slice(0, CHAT_RECENT_MAX);
  state.prefs.chatRecentCmds = { ...state.prefs.chatRecentCmds, [c.agent]: recent };
  savePrefs();
}
const cmdByName = (a, b) => a.name.localeCompare(b.name);
/** The whole menu, under its headings: the latest used, Odesk's own in their order, then the
 * agent's by name (it lists them in an order of its own, which may change with each message). */
function chatCmdGroups(c) {
  const all = chatAllCmds(c);
  const recent = chatRecentCmds(c).flatMap((name) => all.find((x) => x.name === name) || []);
  const rest = all.filter((x) => !recent.includes(x));
  const under = (group, list) => list.map((x) => ({ ...x, group }));
  return [
    ...under(T("chat.slash_recent"), recent),
    ...under(
      T("chat.slash_odesk"),
      rest.filter((x) => x.run),
    ),
    ...under(c.agentName, rest.filter((x) => !x.run).sort(cmdByName)),
  ];
}
/** The commands that answer `q`, best first; as good as each other, the latest used then by name. */
function chatCmdSearch(c, q) {
  const recent = chatRecentCmds(c);
  const age = (x) => (recent.includes(x.name) ? recent.indexOf(x.name) : recent.length);
  const found = chatAllCmds(c)
    .map((x) => ({ x, rank: chatCmdRank(x, q) }))
    .filter(({ rank }) => rank)
    .sort((a, b) => b.rank - a.rank || age(a.x) - age(b.x) || cmdByName(a.x, b.x));
  return { items: found.map(({ x }) => x), loose: !(found[0]?.rank > 1) };
}
function chatSlashClose(c) {
  if (!c.cmdMenu) return;
  c.cmdMenu.hidden = true;
  c.cmdItems = [];
  c.cmdIdx = 0;
  c.atSeq = (c.atSeq || 0) + 1; // a file search still under way no longer opens it
}
/** The mention being typed before the cursor: where its "@" is, and what follows; else null. */
function chatAtToken(input) {
  if (input.selectionStart !== input.selectionEnd) return null;
  const before = input.value.slice(0, input.selectionStart);
  const m = /(?:^|\s)@(?:"([^"\n]*)|([^\s"]*))$/.exec(before);
  return m && { start: before.lastIndexOf("@", before.length - (m[1] ?? m[2]).length), query: m[1] ?? m[2] };
}
/** "@" offers the files of the conversation's folders, as the agents do in a terminal. */
async function chatAtSync(c) {
  const at = chatAtToken(c.input);
  const leaf = at?.query.split("/").pop().toLowerCase();
  // At once, only what still matches: Enter never picks what an earlier search had found.
  const still = leaf && !c.cmdMenu.hidden ? c.cmdItems.filter((x) => x.label?.toLowerCase().includes(leaf)) : [];
  if (!still.length) chatSlashClose(c);
  if (!at) return;
  c.cmdIdx = 0;
  if (still.length) chatSlashDraw(c, still);
  const seq = (c.atSeq = (c.atSeq || 0) + 1);
  await new Promise((go) => setTimeout(go, 120)); // while typing goes on, no search
  if (seq !== c.atSeq) return;
  const { dir, dirs } = await handDirs(c);
  if (seq !== c.atSeq) return; // more was typed, or the message went
  const found = await invoke("find_files", { dirs, query: at.query }).catch(() => []);
  if (seq !== c.atSeq) return;
  if (!found.length) return chatSlashClose(c); // no such file: a plain "@" of the text
  c.cmdIdx = 0;
  chatSlashDraw(
    c,
    found.map((f) => {
      const ref = shortRef(f.path, dir) + (f.isDir ? "/" : "");
      return {
        label: baseName(f.path),
        icon: f.isDir ? "folder" : "file",
        desc: ref,
        run: () => chatAtPick(c, ref, f.isDir),
      };
    }),
  );
}
/** The mention typed becomes `ref`; a folder stays open, its files offered next. */
function chatAtPick(c, ref, isDir) {
  const at = chatAtToken(c.input);
  if (!at) return;
  const mention = fileMention(ref);
  const text = isDir ? mention.replace(/"$/, "") : `${mention} `;
  c.input.setRangeText(text, at.start, c.input.selectionStart, "end");
  chatGrow(c.input);
  c.input.focus();
  if (isDir) void chatAtSync(c);
}
/** A mention of a file in a message sent: `@"a path"`, or `@name` with a "." or a "/". */
const MENTION = /(^|\s)(@(?:"([^"\n]+)"|([\p{L}\p{N}_\-+/.]*[\p{L}\p{N}_\-+/])))/gu;
/** The text of a message of the user, its mentions as links to their files. */
function chatMentions(c, text) {
  const out = [];
  let end = 0;
  for (const m of text.matchAll(MENTION)) {
    const ref = m[3] ?? m[4];
    if (!m[3] && !/[./]/.test(ref)) continue;
    const start = m.index + m[1].length;
    out.push(text.slice(end, start), chatFileLink(c, "cv-ref", m[2], ref));
    end = start + m[2].length;
  }
  return [...out, text.slice(end)].filter((x) => x !== "");
}
function chatFileLink(c, cls, label, ref) {
  const a = el("a", cls, label);
  a.href = "#";
  a.title = ref;
  a.onclick = (e) => {
    e.preventDefault();
    void chatOpenPath(c, ref);
  };
  return a;
}
/** The parts of a message of the user: its text, its ``` blocks and its quoted lines ("> "). */
function meBlocks(text) {
  const out = [];
  let kind = "text";
  let lines = [];
  const flush = (next) => {
    const body = kind === "code" ? lines.join("\n") : lines.join("\n").replace(/^\n+|\n+$/g, "");
    if (body) out.push({ kind, text: body });
    lines = [];
    kind = next;
  };
  for (const line of text.split("\n")) {
    if (kind === "code") {
      if (/^\s*```\s*$/.test(line)) flush("text");
      else lines.push(line);
    } else if (/^\s*```[\w+-]*\s*$/.test(line)) {
      flush("code");
    } else {
      const quoted = /^>( |$)/.test(line);
      if ((quoted ? "quote" : "text") !== kind) flush(quoted ? "quote" : "text");
      lines.push(quoted ? line.slice(2) : line);
    }
  }
  flush("text");
  return out;
}
/** What is marked within a line of a message: `code`, [a link](https://…), **bold**, *italic*, a
 * bare address. Only stars, and only around whole words: a_b_c, 2 * 3 and *.py stay as typed. */
const ME_INLINE = new RegExp(
  [
    "(`+)(?!`)([^\\n]+?)\\1(?!`)",
    "\\[([^\\]\\n]+)\\]\\((https?:\\/\\/[^\\s)]+)\\)",
    "\\*\\*(?=\\S)([^\\n]*?\\S)\\*\\*(?!\\*)",
    "(^|[^\\p{L}\\p{N}*])\\*(?=[^\\s*])([^*\\n]*?[^\\s*])\\*(?![\\p{L}\\p{N}*])",
    "(https?:\\/\\/[^\\s<>\"')\\]]+[^\\s<>\"')\\].,;:!?])",
  ].join("|"),
  "gu",
);
function meLink(label, url) {
  const a = el("a", "cv-ref", label);
  a.href = url;
  a.title = url;
  return a;
}
/** What one match of ME_INLINE is drawn as. */
function meMark(c, m) {
  if (m[1]) return [el("code", "", m[2])];
  if (m[4]) return [meLink(m[3], m[4])];
  const marked = (tag, text) => {
    const node = el(tag);
    node.append(...meInline(c, text));
    return node;
  };
  if (m[5]) return [marked("strong", m[5])];
  if (m[7]) return [m[6], marked("em", m[7])].filter(Boolean);
  return [meLink(m[8], m[8])];
}
function meInline(c, text) {
  const out = [];
  let end = 0;
  for (const m of text.matchAll(ME_INLINE)) {
    out.push(...chatMentions(c, text.slice(end, m.index)), ...meMark(c, m));
    end = m.index + m[0].length;
  }
  return [...out, ...chatMentions(c, text.slice(end))];
}
/**
 * A message of the user, with the little it may be marked with: bold, italic, code, quotes, links,
 * the mentions of files. Nothing else of Markdown: a "#" or a "|" pasted from a log or from code
 * stays what it is, and so do the line breaks.
 */
function chatMeText(c, text) {
  return meBlocks(text).flatMap((b) => {
    if (b.kind === "code") {
      const pre = el("pre", "cv-me-code");
      pre.append(el("code", "", b.text));
      return [pre];
    }
    if (b.kind === "text") return meInline(c, b.text);
    const quote = el("blockquote", "cv-me-quote");
    quote.append(...meInline(c, b.text));
    return [quote];
  });
}
function chatMe(c, text) {
  const me = el("div", "cv-me");
  me.append(...chatMeText(c, text));
  return me;
}
/** When a message was written: the time, with the day when it is not today. */
function whenLabel(date) {
  const now = new Date();
  const time = { hour: "2-digit", minute: "2-digit" };
  if (date.toDateString() === now.toDateString()) return date.toLocaleTimeString(getLang(), time);
  const year = date.getFullYear() === now.getFullYear() ? {} : { year: "numeric" };
  return date.toLocaleString(getLang(), { day: "numeric", month: "short", ...year, ...time });
}
/** Says in `box` when it was written (`at`: a date or its text), in place of what it said before;
 * nothing when it is not known (some agents do not tell). */
function chatWhen(box, at) {
  const date = new Date(at || NaN);
  if (!box || isNaN(date)) return;
  box.querySelector(":scope > .cv-when")?.remove();
  const when = el("time", "cv-when", whenLabel(date));
  when.dateTime = date.toISOString();
  when.title = date.toLocaleString(getLang(), { dateStyle: "full", timeStyle: "short" });
  box.append(when);
}
const turnTime = (turn) => turn.querySelector(":scope > .cv-when, :scope > .cv-steps > .cv-steps-sum > .cv-when");
/** The time of an answer (`at`: see chatWhen), beside the avatar: see chatTurnHead. */
function chatTurnWhen(turn, at) {
  if (!turn || isNaN(new Date(at || NaN))) return;
  turnTime(turn)?.remove();
  chatWhen(turn, at);
  chatTurnHead(turn);
}
/** Puts the time of an answer on its first line: before "N steps" when it starts with them, else alone. */
function chatTurnHead(turn) {
  const when = turnTime(turn);
  if (!when) return;
  const first = turn.querySelector(":scope > :not(.cv-when)");
  (first?.classList.contains("cv-steps") ? first.querySelector(".cv-steps-sum") : turn).prepend(when);
}
// Past midnight, "14:32" is no longer today's: the day is added.
let whenDay = new Date().toDateString();
setInterval(() => {
  const day = new Date().toDateString();
  if (day === whenDay) return;
  whenDay = day;
  for (const when of $$(".cv-when")) when.textContent = whenLabel(new Date(when.dateTime));
}, 60 * 1000);
/** The line under a message of the user: "Go back here", "Copy" and when it was sent. */
function chatMeFoot(me) {
  return me.querySelector(":scope > .cv-me-foot") || me.appendChild(el("div", "cv-me-foot"));
}
/** "Go back here", on a message Claude can return to: all but the conversation's first. */
function chatBackButton(c, me, uuid) {
  const first = c.col.querySelector(".cv-me");
  if (!uuid || !c.proto.back || !first || first === me) return;
  const b = el("button", "cv-back");
  b.type = "button";
  b.append(svgIcon("undo"), T("chat.back"));
  b.title = T("chat.back_tip");
  b.onclick = () => chatGoBack(c, me, uuid);
  chatMeFoot(me).prepend(b);
}
/** "Copy", on a message of the user: `text` as it was typed. */
function chatCopyButton(me, text) {
  if (!text.trim()) return;
  const b = el("button", "cv-copy");
  b.type = "button";
  b.append(svgIcon("copy"), T("term.copy"));
  b.onclick = () => copyText(text, T("copy.done"));
  chatMeFoot(me).append(b);
}
/** Claude forgets the message `uuid` and all that follows, which goes back in the box to be changed.
 * The files it changed since are put back too when it kept them and the user says so. */
async function chatGoBack(c, me, uuid) {
  if (c.ended) return toast(T("chat.back_ended"), true);
  if (c.busy) return toast(T("chat.back_busy"), true);
  const files = (request) => claudeControl(c, { subtype: "rewind_files", user_message_id: uuid, ...request });
  const kept = await files({ dry_run: true }).catch(() => null);
  const changed = kept?.response?.canRewind ? kept.response.filesChanged || [] : [];
  const how = await askBack(changed);
  if (!how || c.busy || c.ended) return;
  try {
    if (how === "files") await files({});
    const text = await claudeForget(c, uuid);
    while (me.nextSibling) me.nextSibling.remove();
    me.remove();
    c.turn = c.steps = c.text = c.plan = null;
    c.lastAnswer = null;
    if (!c.input.value.trim()) chatType(c, text);
    c.input.focus();
    toast(T(how === "files" ? "chat.back_done_files" : "chat.back_done"));
  } catch (e) {
    toast(T("chat.back_failed", { error: e.message || e }), true);
  }
}
/** The text of the message forgotten. Claude may still be closing the last answer: asked again. */
async function claudeForget(c, uuid) {
  for (let tries = 0; ; tries++) {
    const { response } = await claudeControl(c, { subtype: "rewind_conversation", target_message_uuid: uuid });
    if (response?.rewound) return response.prefillText || "";
    if (response?.reason !== "turn_running" || tries >= 8) throw new Error(response?.error || "");
    await new Promise((r) => setTimeout(r, 400));
  }
}
/** "" to give up, "talk" for the conversation only, "files" to put the changed files back too. */
async function askBack(changed) {
  const n = changed.length;
  const files = changed.slice(0, 5).map(baseName).join(", ") + (n > 5 ? "…" : "");
  const note = n ? tn("chat.back_files", n, { n, files }) : "";
  const box = el("label", "ask-tick");
  const tick = el("input");
  tick.type = "checkbox";
  tick.checked = true;
  box.append(tick, el("span", "", note));
  const yes = await askUser(T("chat.back_ask"), {
    title: T("chat.back_title"),
    ok: T("chat.back_ok"),
    cancel: T("confirm.cancel"),
    note: n ? box : T("chat.back_files_kept"),
  });
  if (!yes) return "";
  return n && tick.checked ? "files" : "talk";
}
function chatSlashDraw(c, items) {
  c.cmdItems = items;
  c.cmdIdx = Math.min(c.cmdIdx || 0, Math.max(0, items.length - 1));
  if (!items.length) {
    c.cmdMenu.replaceChildren(el("div", "cv-slash-empty", T("chat.slash_empty")));
  } else {
    c.cmdMenu.replaceChildren(
      ...items.flatMap((item, i) => {
        const b = el("button", i === c.cmdIdx ? "cv-slash-item on" : "cv-slash-item");
        b.type = "button";
        const name = el("span", "cv-slash-name", item.label ?? `/${item.name}`);
        if (item.icon) name.prepend(icon(item.icon), " ");
        b.append(name);
        if (item.hint) b.append(el("span", "cv-slash-hint", item.hint));
        if (item.desc) b.append(el("span", "cv-slash-desc", item.desc));
        b.onmousedown = (e) => {
          e.preventDefault();
          chatSlashPick(c, item);
        };
        return item.group && item.group !== items[i - 1]?.group ? [el("div", "cv-slash-group", item.group), b] : [b];
      }),
    );
  }
  c.cmdMenu.hidden = false;
}
function chatSlashSync(c) {
  const m = /^\/([^\s]*)$/.exec(c.input.value);
  if (!m || c.preparing) return void chatAtSync(c);
  const q = m[1].toLowerCase();
  const { items, loose } = q ? chatCmdSearch(c, q) : { items: chatCmdGroups(c), loose: false };
  c.cmdIdx = 0;
  // Found by what it does only: Enter puts it in the box to be read, and does not run it.
  c.cmdLoose = loose;
  chatSlashDraw(c, items);
  if (c.proto === claudeProto && !c.agentCmds)
    c.cmdMenu.append(el("div", "cv-slash-empty", T("chat.slash_loading", { agent: c.agentName })));
}
/** Puts the command in the box, or runs it. With arguments it can do without ("[…]"), Enter runs it
 * and Tab or a click leaves room for them. */
function chatSlashPick(c, item, enter = false) {
  chatSlashClose(c);
  if (item.label) return item.run();
  if (item.run) {
    c.input.value = "";
    chatGrow(c.input);
    chatCmdUsed(c, `/${item.name}`);
    item.run();
    return;
  }
  // One that says it costs money (/ultrareview) is only put in the box too: sent by a second Enter.
  const wait = (enter && c.cmdLoose) || /\$\d/.test(item.desc) || (item.hint && !(enter && item.hint.startsWith("[")));
  c.input.value = wait ? `/${item.name} ` : `/${item.name}`;
  chatGrow(c.input);
  c.input.focus();
  if (wait) return;
  if (c.busy) chatQueueAdd(c);
  else c.input.form.requestSubmit();
}
function chatSlashKey(c, e) {
  if (!c.cmdMenu || c.cmdMenu.hidden) return false;
  if (e.key === "Escape") {
    e.preventDefault();
    chatSlashClose(c);
    return true;
  }
  if (!c.cmdItems?.length) return false;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const n = c.cmdItems.length;
    c.cmdIdx = (c.cmdIdx + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
    chatSlashDraw(c, c.cmdItems);
    c.cmdMenu.querySelector(".cv-slash-item.on")?.scrollIntoView({ block: "nearest" });
    return true;
  }
  if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
    e.preventDefault();
    chatSlashPick(c, c.cmdItems[c.cmdIdx], e.key === "Enter");
    return true;
  }
  return false;
}
/** Clear the current conversation in place: resets the thread and starts a fresh session on the running agent. */
async function chatClear(c) {
  chatInfoHide(c);
  chatSlashClose(c);
  const keep = c.logBox;
  c.col.replaceChildren(...(keep ? [keep] : []));
  c.turn = c.steps = c.text = c.thought = c.more = c.past = c.plan = null;
  c.tasks.clear();
  c.acpUsage = null;
  c.queued = [];
  c.lastAnswer = null;
  c.pendingQuestions = null;
  chatQuestionClear(c);
  chatQueueDraw(c);
  c.tools.clear();
  try {
    if (c.proto === acpProto && c.acp) {
      const cwd = (await call("chat_cwd", { id: c.id }).catch(() => null)) || c.cwd;
      const session = await acpRequest(c, "session/new", { cwd, mcpServers: [] });
      c.acp.sessionId = session.sessionId;
      acpOptions(c, session?.configOptions, session?.models, session?.modes);
    } else if (c.proto === claudeProto) {
      await claudeProto.send(c, "/clear", []);
    }
    chatAdd(c, c.col, el("div", "cv-resumed", T("chat.cleared")));
  } catch (e) {
    toast(T("chat.choose_failed", { error: e.message || e }));
  }
}
function chatInfoHide(c) {
  if (!c.infoPop) return;
  c.infoPop.hidden = true;
  c.infoPop.replaceChildren();
  c.ephemeralCmd = null;
  c.ephemeralBuf = "";
  c.ephemeralMd = null;
}
function chatInfoShow(c, title, bodyNode, onRefresh = null) {
  if (!c.infoPop) return;
  const head = el("div", "cv-info-head");
  head.append(el("span", "", title));
  if (onRefresh) {
    const ref = el("button", "cv-btn", T("chat.cmd_refresh"));
    ref.type = "button";
    ref.onclick = () => onRefresh();
    head.append(ref);
  }
  const close = el("button", "cv-info-close", "×");
  close.type = "button";
  close.title = T("chat.cmd_close");
  close.setAttribute("aria-label", T("chat.cmd_close"));
  close.onclick = () => chatInfoHide(c);
  head.append(close);
  const body = el("div", "cv-info-body");
  body.append(bodyNode);
  c.infoPop.replaceChildren(head, body);
  c.infoPop.hidden = false;
}
function chatUsageBody(c, limits, failed = false) {
  const wrap = el("div", "cv-usage-groups");
  const ctx = chatContextOf(c);
  if (ctx) wrap.append(ctxUsageBlock(ctx));
  if (!limits.length) {
    if (wrap.childElementCount) return wrap;
    return el("p", "hint", T(failed ? "quota.failed" : "chat.usage_none", { agent: c.agentName }));
  }
  const groups = [...new Set(limits.map((l) => l.group || ""))];
  for (const g of groups) {
    const block = el("div", "cv-usage-group");
    if (g) block.append(el("div", "cv-usage-gname", g));
    const rows = limits
      .filter((l) => (l.group || "") === g)
      .sort((a, b) => QUOTA_ORDER.indexOf(a.window) - QUOTA_ORDER.indexOf(b.window));
    for (const l of rows) {
      const line = el("div", "cv-usage-line");
      line.append(quotaRow(T(`quota.${l.window}`), l));
      const when = l.resets_at ? quotaWhen(l.resets_at) : "";
      // Always there, even empty: the popup is one grid, a missing cell would shift the next row.
      line.append(el("span", "cv-usage-reset", when ? T("chat.usage_reset", { when }) : ""));
      block.append(line);
    }
    wrap.append(block);
  }
  return wrap;
}
async function chatUsagePop(c, force = false) {
  const title = T("chat.usage_title", { agent: c.agentName });
  const refresh = () => void chatUsagePop(c, true);
  // Anthropic's quota says nothing of a conversation sent to another server.
  if (otherAiServer(c.t?.key || c.key)) return chatInfoShow(c, title, chatUsageBody(c, []), refresh);
  const cached = quota.cache.get(c.agent);
  if (cached?.limits?.length) chatInfoShow(c, title, chatUsageBody(c, cached.limits), refresh);
  else chatInfoShow(c, title, el("p", "hint", T("chat.usage_loading")), refresh);
  if (!force && quotaFresh(cached)) return;
  const { limits, failed } = await askQuota(c.agent);
  if (!c.infoPop.hidden) chatInfoShow(c, title, chatUsageBody(c, limits, failed), refresh);
}
/* ---- How full the conversation's context is: what the agent still keeps in mind of it. Claude
   says it on request (no turn, so even while it works), ACP agents after each answer. */
function chatContextOf(c) {
  if (c.ctxUsage) return c.ctxUsage;
  if (c.acpUsage?.size) return { used: c.acpUsage.used || 0, max: c.acpUsage.size, categories: [] };
  return null;
}
const ctxPercent = (u) => Math.min(100, (u.used / u.max) * 100);
async function claudeContextRefresh(c) {
  if (c.proto !== claudeProto || c.ended) return null;
  const r = await claudeControl(c, { subtype: "get_context_usage" }).catch(() => null);
  const u = r?.response;
  if (!u?.maxTokens) return null;
  c.ctxUsage = { used: u.totalTokens || 0, max: u.maxTokens, categories: u.categories || [] };
  if (state.current && chats.get(state.current.key) === c) refreshQuota();
  return c.ctxUsage;
}
/** The context's line of the usage grid: its bar and "25k / 400k". */
function ctxUsageBlock(u) {
  const block = el("div", "cv-usage-group");
  const line = el("div", "cv-usage-line");
  line.append(quotaRow(T("chat.usage_context"), { percent: ctxPercent(u) }));
  line.append(el("span", "cv-usage-reset", `${compactNum(u.used)} / ${compactNum(u.max)}`));
  block.append(line);
  return block;
}
/** Claude's own names of what fills the context, in plain words. */
const CTX_PARTS = new Set([
  "system_prompt",
  "system_tools",
  "mcp_tools",
  "custom_agents",
  "memory_files",
  "skills",
  "messages",
  "autocompact_buffer",
  "free_space",
]);
const ctxPartName = (p) => (CTX_PARTS.has(p.id) ? T(`ctx.${p.id}`) : p.name || p.id);
/** What fills the context, part by part: one coloured bar, then each part with its share. Tools
 * loaded only when needed ("deferred") take no room yet: left out. */
function chatContextBody(u) {
  const wrap = el("div", "cv-ctx");
  const total = el("div", "cv-usage-groups");
  total.append(ctxUsageBlock(u));
  wrap.append(total);
  const parts = u.categories.filter((p) => p.kind !== "deferred" && p.tokens > 0);
  if (!parts.length) return wrap;
  const stack = el("div", "cv-ctx-stack");
  const list = el("div", "cv-ctx-list");
  parts.forEach((p, i) => {
    const cls = p.kind === "free" ? "free" : p.kind === "buffer" ? "buffer" : `c${i % 6}`;
    const share = (p.tokens / u.max) * 100;
    const seg = el("span", `cv-ctx-seg ${cls}`);
    seg.style.width = `${share}%`;
    seg.title = ctxPartName(p);
    stack.append(seg);
    const name = el("span", "cv-ctx-name");
    name.append(el("span", `cv-ctx-dot ${cls}`), el("span", "", ctxPartName(p)));
    list.append(name, el("span", "cv-ctx-tok", compactNum(p.tokens)), el("span", "cv-ctx-pct", quotaPercent(share)));
  });
  wrap.append(stack, list, el("p", "hint", T("chat.context_hint")));
  return wrap;
}
/** /context: what is known at once, asked again of Claude. */
async function chatContextPop(c) {
  const title = T("chat.context_title");
  const draw = (u) =>
    chatInfoShow(
      c,
      title,
      u ? chatContextBody(u) : el("p", "hint", T("chat.context_none", { agent: c.agentName })),
      () => void chatContextPop(c),
    );
  const known = chatContextOf(c);
  if (known || c.proto !== claudeProto) draw(known);
  else chatInfoShow(c, title, el("p", "hint", T("chat.cmd_loading", { cmd: "context" })));
  if (c.proto !== claudeProto) return;
  const fresh = await claudeContextRefresh(c);
  const still = !c.infoPop.hidden && c.infoPop.querySelector(".cv-info-head span")?.textContent === title;
  if (still) draw(fresh || known);
}
function chatTrySlash(c, text, images, files) {
  if (!text.startsWith("/") || images.length || files.length) return false;
  const [raw, ...rest] = text.slice(1).split(/\s+/);
  const cmd = (raw || "").toLowerCase();
  if (!cmd) return false;
  chatCmdUsed(c, text);
  const alias = { quota: "usage", effort: "thinking" }[cmd] || cmd;
  const builtin = chatBuiltinCmds(c).find((x) => x.name === alias);
  if (builtin && !rest.length) {
    builtin.run();
    return true;
  }
  if (CHAT_INFO_CMDS.has(cmd)) {
    c.ephemeralCmd = cmd;
    c.ephemeralBuf = "";
    c.ephemeralMd = null;
    chatInfoShow(c, `/${cmd}`, el("p", "hint", T("chat.cmd_loading", { cmd })));
    chatBusy(c, true);
    c.proto.send(c, text, []).catch((e) => {
      chatBusy(c, false);
      chatInfoShow(c, `/${cmd}`, el("p", "hint", String(e.message || e)));
    });
    return true;
  }
  if (chatUnknownCmd(c, cmd, rest)) {
    chatUnknownCmdNote(c, text);
    return true;
  }
  return false;
}
/** 📎: files of the computer, handed over as a paste does. */
async function chatPickFiles(c) {
  const picked = await dialog.open({ multiple: true, directory: false }).catch(() => null);
  const paths = (Array.isArray(picked) ? picked : picked ? [picked] : []).map((p) => p?.path || p);
  if (paths.length) chatPasteFiles(c, paths, "");
}
/** How long the model thinks, in plain words (the agents say low … max). */
const EFFORT_LABEL = {
  low: "chat.effort_low",
  medium: "chat.effort_medium",
  high: "chat.effort_high",
  xhigh: "chat.effort_xhigh",
  max: "chat.effort_max",
};
const effortName = (v) => (EFFORT_LABEL[v] ? T(EFFORT_LABEL[v]) : v);
/** A chip of the composer: the model, or how long it thinks; a menu of the agent's choices. */
function chatChip(c, kind) {
  const chip = el("button", "cv-pill cv-chip");
  chip.type = "button";
  chip.append(icon(kind === "model" ? "sparkles" : "clock"), el("span", "cv-chip-n"), icon("chevron", "ic cv-chip-v"));
  chip.onclick = (e) => {
    // Else the page's click, which closes the open menus, takes this one away at once.
    e.stopPropagation();
    const o = c.opts[kind];
    if (!o.list.length || !c.proto?.choose) return;
    showMenu(
      o.list.map((x) => [
        x.label,
        x.hint || "",
        () => chatChoose(c, kind, x.value),
        x.value === o.current ? "tick" : "",
      ]),
      chip,
    );
  };
  return chip;
}
/** The chips say what the agent uses; one with nothing to choose is shown, not offered. */
function chatChips(c) {
  const { model, effort } = c.opts;
  const name = model.list.find((x) => x.value === model.current)?.label || model.current;
  $(".cv-chip-n", c.model).textContent = name || T("chat.model_default");
  c.model.disabled = model.list.length < 2 || !c.proto?.choose || !!model.waiting;
  c.model.title = T(c.model.disabled && !model.waiting ? "chat.model_tip_fixed" : "chat.model_tip");
  c.effort.hidden = !effort.list.length;
  $(".cv-chip-n", c.effort).textContent = effort.current ? effortName(effort.current) : T("chat.effort_default");
  c.effort.title = T("chat.effort_tip");
  chatAutoChip(c);
  // The usage card shows the quota of the model in use.
  if (state.current && chats.get(state.current.key) === c) refreshQuota();
}
const ACP_YOLO_MODES = new Set(["auto", "autopilot", "yolo", "allow_all"]);
const ACP_SAFE_MODES = new Set([
  "default",
  "ask",
  "plan",
  "code",
  "architect",
  "edit",
  "acceptedits",
  "accept_edits",
  "normal",
  "build",
  "agent",
  "read-only",
  "readonly",
]);
function acpModeAllowed(id) {
  const low = String(id || "").toLowerCase();
  return ACP_SAFE_MODES.has(low) || (state.yoloOk && ACP_YOLO_MODES.has(low));
}
/** Claude's own auto mode is always offered: Claude judges each action and still asks when in doubt.
 * With the other agents, Auto means Odesk says yes to every request: only once yolo is authorized. */
const chatAutoOffered = (c) => c.proto === claudeProto || state.yoloOk;
/** Available permission modes for this conversation: Claude supports Ask / Auto-edit / Plan / Auto,
 * ACP agents expose their own safe modes (e.g. Plan, Code, Ask) plus Auto when yolo is authorized. */
function chatModeList(c) {
  if (c.proto === acpProto && c.acp?.modes?.length) {
    const list = c.acp.modes
      .filter((m) => acpModeAllowed(m.value))
      .map((m) => ({ value: m.value, label: m.label || m.value, hint: m.hint || "" }));
    if (state.yoloOk && !list.some((m) => ACP_YOLO_MODES.has(m.value.toLowerCase()))) {
      list.push({ value: "auto", label: T("chat.mode_auto"), hint: T("chat.mode_auto_hint") });
    }
    return list;
  }
  const list = [{ value: "default", label: T("chat.mode_ask"), hint: T("chat.mode_ask_hint") }];
  if (c.proto === claudeProto) {
    list.push(
      { value: "acceptEdits", label: T("chat.mode_edit"), hint: T("chat.mode_edit_hint") },
      { value: "plan", label: T("chat.mode_plan"), hint: T("chat.mode_plan_hint") },
      { value: "auto", label: T("chat.mode_auto"), hint: T("chat.mode_auto_claude_hint") },
    );
  } else if (state.yoloOk) list.push({ value: "auto", label: T("chat.mode_auto"), hint: T("chat.mode_auto_hint") });
  return list;
}
/** Composer chip for permission mode (Ask, Auto-edit, Plan, Auto); dropdown menu like Model / Thinking. */
function chatAutoButton(c) {
  const chip = el("button", "cv-pill cv-chip");
  chip.type = "button";
  chip.append(icon("zap"), el("span", "cv-chip-n"), icon("chevron", "ic cv-chip-v"));
  chip.onclick = (e) => {
    e.stopPropagation();
    const modes = chatModeList(c);
    if (modes.length < 2) return;
    showMenu(
      modes.map((m) => [m.label, m.hint, () => chatSetMode(c, m.value), m.value === c.mode ? "tick" : ""]),
      chip,
    );
  };
  return chip;
}
function chatAutoChip(c) {
  if (!c.autoChip) return;
  const modes = chatModeList(c);
  c.autoChip.hidden = modes.length < 2;
  // Yolo: Claude asks nothing at all, which is not its auto mode.
  const cur =
    c.mode === "yolo"
      ? { label: "Yolo", hint: T("head.yolo_tip") }
      : modes.find((m) => m.value === c.mode) || (c.proto === claudeProto ? { label: c.mode, hint: "" } : modes[0]);
  c.autoChip.classList.toggle("auto-on", ACP_YOLO_MODES.has(String(c.mode || "").toLowerCase()));
  c.autoChip.classList.toggle("plan-on", String(c.mode || "").toLowerCase() === "plan");
  $(".cv-chip-n", c.autoChip).textContent = cur.label;
  c.autoChip.title = `${T("chat.mode_tip")} — ${cur.hint}\n${T("chat.mode_tip_keys")}`;
}
/** `remember`: a choice of the user's, kept for the next Claude chat (chatRestoreMode). */
async function chatSetMode(c, mode, remember = true) {
  const isAuto = ACP_YOLO_MODES.has(String(mode || "").toLowerCase());
  if (isAuto && !chatAutoOffered(c)) return;
  try {
    if (c.proto === claudeProto) {
      await claudeControl(c, { subtype: "set_permission_mode", mode });
    } else if (c.proto === acpProto && c.acp?.sessionId && c.acp.modes?.some((m) => m.value === mode)) {
      if (c.acp.modeConfigId) {
        const r = await acpRequest(c, "session/set_config_option", {
          sessionId: c.acp.sessionId,
          configId: c.acp.modeConfigId,
          value: mode,
        });
        if (r?.configOptions) acpOptions(c, r.configOptions);
      } else {
        await acpRequest(c, "session/set_mode", { sessionId: c.acp.sessionId, modeId: mode });
      }
    }
    c.mode = mode;
    c.autoMode = isAuto;
    chatAutoChip(c);
    if (remember) chatKeepChoice(c, "mode", mode);
    if (remember && c.proto === claudeProto) {
      state.prefs.chatMode = mode;
      savePrefs();
    }
    if (c.autoMode && c.toolAsks?.size) {
      for (const allow of [...c.toolAsks]) allow();
    }
  } catch (e) {
    toast(T("chat.choose_failed", { error: e.message || e }));
  }
}
/** The mode a Claude chat starts in: the one last chosen in a chat, else Claude's own default
 * (`current`, as it says itself). Odesk sets none of its own. A task written by others keeps the
 * mode odev chose for it: the plan first, or asking before every command. */
async function chatRestoreMode(c, current) {
  chatSyncMode(c, current);
  if (c.taskMode) return;
  const want = state.prefs.chatMode;
  if (c.mode === "yolo" || want === c.mode || !chatModeList(c).some((m) => m.value === want)) return;
  await chatSetMode(c, want, false);
}
/** The mode Claude says it runs in. */
function chatSyncMode(c, said) {
  if (!said) return;
  // Asks nothing at all: started with -y, or the default of the user's own Claude settings.
  c.mode = said === "bypassPermissions" ? "yolo" : said;
  c.autoMode = ACP_YOLO_MODES.has(c.mode.toLowerCase());
  chatAutoChip(c);
}
function chatCycleMode(c) {
  const modes = chatModeList(c);
  if (modes.length < 2) return;
  const i = modes.findIndex((m) => m.value === c.mode);
  void chatSetMode(c, modes[(i + 1) % modes.length].value);
}
function chatSetAuto(c, on) {
  return chatSetMode(c, on ? "auto" : "default");
}
/** A choice made in the chat takes over the one New conversation asked for: a restart follows it. */
function chatKeepChoice(c, kind, value) {
  const key = c.t.key || c.key;
  const cur = state.current?.key === key ? state.current : state.pendingNew.find((p) => p.key === key);
  // Claude's "default" is no choice: odev is then given no model.
  const kept = c.agent === "claude" && value === "default" ? "" : value;
  if (cur?.draft) cur.draft[kind] = kept;
  const s = cur?.session || sessionOf(key);
  if (!s) return; // saved with the rest once the new conversation is known
  state.settings[s.id] = cur?.session ? keptSettings(cur.draft) : { ...settingsFor(s.id), [kind]: kept };
  invoke("set_conv_settings", { id: s.id, settings: state.settings[s.id] }).catch(() => {});
}
async function chatChoose(c, kind, value) {
  try {
    await c.proto.choose(c, kind, value);
    c.opts[kind].current = value;
    if (kind === "effort") c.runEffort = value;
    chatKeepChoice(c, kind, value);
  } catch (e) {
    toast(T("chat.choose_failed", { error: e.message || e }));
  }
  chatChips(c);
}
function chatGrow(input) {
  // Measured folded to one line, in a box that keeps its height: the thread above would get the
  // room for an instant, scroll, and take that for its reader going up.
  const box = input.parentElement;
  if (box) box.style.minHeight = `${box.offsetHeight}px`;
  input.style.height = "";
  input.style.height = `${Math.min(input.scrollHeight, 200)}px`;
  if (box) box.style.minHeight = "";
}
// What Claude reads inline; its API refuses an image over 5 MB.
const CHAT_IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const CHAT_IMAGE_MAX = 5 * 1024 * 1024;
/** Pasted images join the message, shown as thumbnails above the text; text pastes as usual. */
function chatPaste(c, e, elsewhere = false) {
  clearTimeout(c.pasteWait);
  const data = e.clipboardData;
  const images = [...(data?.files || [])].filter((f) => f.type.startsWith("image/"));
  const paths = images.length ? [] : pastedPaths(data);
  // Files from the file manager: WebKitGTK names the type text/uri-list but hands it over empty
  // (or as nameless Files), and would type the bare path instead. Odesk reads the paths itself.
  const text = data?.getData("text/plain") || "";
  notePasted(text);
  const hidden =
    data?.types?.includes("Files") || (data?.types?.includes("text/uri-list") && !data.getData("text/uri-list"));
  if (!images.length && !paths.length && hidden) {
    e.preventDefault();
    c.input.focus();
    return invoke("pasted_files").then((found) => {
      if (found.length) return chatPasteFiles(c, found, text, true);
      if (text) return chatType(c, text);
      return chatPasteUnseen(c, data.getData("text/html"), "chat.paste_none");
    });
  }
  const html = data?.getData("text/html") || "";
  if (!images.length && !paths.length && (!text || (!text.trim() && /<img\b/i.test(html)))) {
    e.preventDefault();
    c.input.focus();
    return chatPasteUnseen(c, html);
  }
  if (!images.length && !paths.length && !elsewhere) return; // plain text: the box takes it
  e.preventDefault();
  c.input.focus();
  if (images.length) for (const f of images) chatAddImage(c, f, () => chatPasteUnseen(c, ""));
  else if (paths.length) chatPasteFiles(c, paths, data.getData("text/plain"), copiedFiles(data));
  else chatType(c, data?.getData("text/plain") || "");
}
/** A paste the webview shows nothing of: WebKitGTK may hide a copied picture (seen on X11, Ubuntu
 * 24.04), which Odesk then reads itself. A selection copied from a web page holds its pictures
 * embedded, or only their links: never fetched, the user is told how to copy the picture. */
async function chatPasteUnseen(c, html, none = "chat.paste_empty") {
  const srcs = [...new DOMParser().parseFromString(html || "", "text/html").images].map((i) => i.src);
  const embedded = srcs.filter((s) => CHAT_IMAGE_TYPES.some((t) => s.startsWith(`data:${t};base64,`)));
  const found = embedded.length ? embedded : [await invoke("clip_image").catch(() => null)].filter(Boolean);
  for (const url of found) {
    if ((url.length - url.indexOf(",")) * 0.75 > CHAT_IMAGE_MAX) toast(T("chat.image_big"), true);
    else chatImageUrl(c, url);
  }
  if (!found.length) toast(T(srcs.length ? "chat.paste_link" : none), true);
}
/** Ctrl+V the webview answers with no paste event at all: read as a paste it shows nothing of. */
function chatPasteKey(c, e) {
  if (!(e.ctrlKey || e.metaKey) || e.shiftKey || e.altKey || e.repeat || e.key.toLowerCase() !== "v") return;
  clearTimeout(c.pasteWait);
  c.pasteWait = setTimeout(() => chatPasteUnseen(c, ""), 500); // stopped by chatPaste
}
function chatType(c, text) {
  if (!text) return;
  const i = c.input;
  i.setRangeText(text, i.selectionStart, i.selectionEnd, "end");
  chatGrow(i);
}
/** Whether the paste is files copied in the file manager, not the path of one copied as text. */
const copiedFiles = (data) =>
  ["text/uri-list", "x-special/gnome-copied-files"].some((type) => /^file:/m.test(data?.getData(type) || ""));
/** Files copied in the file manager come as their paths, handed to the agent (handPaths). A path
 * that is no file, or whose copy is declined, stays text. `chosen`: the user copied the files
 * themselves, so they are given without a question; a path pasted as text still asks. */
async function chatPasteFiles(c, paths, text, chosen) {
  const { given } = await handPaths(paths, c, chosen);
  if (!given) chatType(c, text);
}
/** Paths of copied files: file:// URIs, absolute paths (spaces allowed), one per line, or GNOME's
 * "copy" list; else none. */
function pastedPaths(data) {
  const raw =
    data?.getData("text/uri-list") || data?.getData("x-special/gnome-copied-files") || data?.getData("text/plain");
  const lines = (raw || "")
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith("#") && l !== "copy" && l !== "cut");
  const isPath = (l) => /^file:\/\/\/\S+$/.test(l) || /^\/[^\n]*[^/\s]$/.test(l);
  if (!lines.length || !lines.every(isPath)) return [];
  return lines.map((l) => (l.startsWith("file://") ? decodeURIComponent(l.slice(7)) : l));
}
/** Ctrl+V with the chat on screen but its box not focused (its own terminal, hidden under it, had the
 * focus): the paste goes to the box. Any other field or terminal keeps its own: what is pasted in a
 * shell may be a password, and must never land in a message to the AI. */
document.addEventListener(
  "paste",
  (e) => {
    const c = chats.get(state.current?.key);
    const field = e.target.closest?.("input, textarea, [contenteditable]");
    if (field && !(field.closest(".xterm") && c?.t.el.contains(field))) return;
    const shell = !field && bpInUse();
    if (shell) {
      e.preventDefault();
      e.stopPropagation();
      shell.term.paste(e.clipboardData?.getData("text/plain") || "");
      return shell.term.focus();
    }
    if (!c || c.ended || !c.root.isConnected || overlayOpen()) return;
    e.stopPropagation(); // before xterm's own handler, which would send it to a terminal not running
    chatPaste(c, e, true);
  },
  true,
);
/** Files the next message mentions, shown in the box until it goes. */
function chatAttach(c, names) {
  for (const n of names) if (!c.files.includes(n)) c.files.push(n);
  chatThumbs(c);
  c.input.focus();
}
function chatAddImage(c, file, unread = () => toast(T("chat.paste_empty"), true)) {
  if (!file.size) return unread(); // announced by the webview, but handed over empty
  if (!CHAT_IMAGE_TYPES.includes(file.type)) return toast(T("chat.image_type"), true);
  if (file.size > CHAT_IMAGE_MAX) return toast(T("chat.image_big"), true);
  const reader = new FileReader();
  reader.onload = () => {
    chatImageUrl(c, String(reader.result));
  };
  reader.onerror = () => unread();
  reader.readAsDataURL(file);
}
/** A picture (`data:` URL) joins the next message. */
function chatImageUrl(c, url) {
  c.images.push({ type: url.slice(5, url.indexOf(";")), url, data: url.slice(url.indexOf(",") + 1) });
  chatThumbs(c);
}
function chatThumbs(c) {
  const chips = c.files.map((name, i) => {
    const chip = el("span", "cv-file");
    chip.append(icon("file"), chatFileLink(c, "cv-file-open", baseName(name), name));
    const x = el("button", "cv-file-x", "×");
    x.type = "button";
    x.title = T("chat.file_remove");
    x.onclick = () => {
      c.files.splice(i, 1);
      chatThumbs(c);
    };
    chip.append(x);
    return chip;
  });
  c.thumbs.replaceChildren(
    ...chips,
    ...c.images.map((img, i) => {
      const box = el("span", "cv-thumb");
      const x = el("button", "cv-thumb-x", "×");
      x.type = "button";
      x.title = T("chat.image_remove");
      x.onclick = () => {
        c.images.splice(i, 1);
        chatThumbs(c);
      };
      box.append(picButton(img.url), x);
      return box;
    }),
  );
  chatQueueSyncBtn(c);
}
/** The message as Claude reads it: plain text, or text and inline images. */
function chatContent(text, images) {
  if (!images.length) return text;
  const blocks = images.map((img) => ({
    type: "image",
    source: { type: "base64", media_type: img.type, data: img.data },
  }));
  return text ? [...blocks, { type: "text", text }] : blocks;
}
function chatPanel(key, t, cwd) {
  t.el.querySelector(".cv")?.remove();
  const root = el("div", "cv");
  const log = el("div", "cv-log");
  const c = { key, id: safeKey(key), t, cwd, root, log, turn: null, steps: null, text: null, tools: new Map() };
  Object.assign(c, { tasks: new Map(), taskCalls: new Map() });
  c.col = el("div", "cv-col");
  log.append(c.col);
  log.addEventListener("contextmenu", (e) => chatContextMenu(c, e));
  chatKeepEnd(c);
  const foot = el("div", "cv-foot");
  c.cmdMenu = el("div", "cv-slash-pop");
  c.cmdMenu.hidden = true;
  c.infoPop = el("div", "cv-info-pop");
  c.infoPop.hidden = true;
  c.qBox = el("div", "cv-qbox");
  c.agentsBar = agentsBar();
  c.note = chatNote(c);
  modsFrame(c);
  foot.append(c.infoPop, c.cmdMenu, c.qBox, c.mods.band, c.mods.statusRow, c.agentsBar, chatComposer(c), c.note);
  const main = el("div", "cv-main");
  main.append(log, foot);
  root.append(main, c.mods.side);
  root.addEventListener("click", () => chatSlashClose(c));
  log.addEventListener("click", (e) => chatClickFocus(c, e));
  chatDoubleClick(log);
  copyOnSelect(log, () => window.getSelection()?.toString() || "");
  t.el.append(root);
  return c;
}
/**
 * The box under the thread grows (an approval docked on it, a longer message): the thread loses
 * that height at its end, which hid the last lines, and its scroll stayed where it was, so what came
 * after the answer no longer followed. A reader at the end stays there whatever the thread's height.
 */
function chatKeepEnd(c) {
  c.atEnd = true;
  // Hidden (another tab), the log has no height and WebKit resets its scroll: not the reader's doing.
  c.log.addEventListener("scroll", () => c.log.clientHeight && (c.atEnd = chatNearBottom(c)), { passive: true });
  // Follow viewport resizes (composer growing) and <details> expanding, without layout thrash per token.
  const stick = () => c.atEnd && c.log.clientHeight && chatStick(c);
  let height = 0;
  c.sizes = new ResizeObserver(() => {
    const before = height;
    height = c.log.clientHeight;
    // The answer is over and its end was in view: it stays so, nothing holds the thread at its start.
    if (!c.busy && before && height !== before && c.log.scrollHeight - c.log.scrollTop - before < 80) c.hold = null;
    stick();
  });
  c.sizes.observe(c.log);
  // What grows in place, under no chatAdd: a line shown again, a title over a thought.
  c.sizes.observe(c.col);
  c.log.addEventListener("toggle", () => c.atEnd && requestAnimationFrame(stick), true);
}
/** Under the box: where the assistant works (its folders, a click away) and what to keep in mind. */
function chatNote(c, key = "chat.disclaimer_in", profile = "") {
  const note = el("div", "cv-disclaimer");
  const text = T(key, { profile: profile || "—" });
  const [before, after = ""] = (key === "chat.sandbox" ? `🛡 ${text}` : text).split("{folder}");
  const folder = el("button", "cv-folder", baseName(c.cwd || "") || "~");
  folder.type = "button";
  folder.title = `${c.cwd || ""}\n${T("chat.folders_tip")}`;
  folder.onclick = () => currentSession() && openDirsPop();
  note.append(before, folder, after);
  const server = otherAiServer(c.t.key || c.key);
  if (server) note.append(` · ${T("aisrv.now", { server: aiServerText(server) })}`);
  return note;
}
function chatBusy(c, busy) {
  c.busy = busy;
  c.command = "";
  c.go.textContent = busy ? "■" : "↑";
  c.go.title = T(busy ? "chat.stop_esc" : "chat.send");
  c.go.classList.toggle("stop", busy);
  setWorking(c.t.key || c.key, c.t, busy);
  chatQueueSyncBtn(c);
  clearInterval(c.timer);
  c.working?.remove();
  c.working = null;
  if (!busy) {
    // Stopped or gone as well as done: no thought or time left running.
    chatThoughtEnd(c);
    chatStepsEnd(c);
    return;
  }
  c.busySince = Date.now();
  c.progress = "";
  c.doing = null;
  c.working = el("div", "cv-working");
  c.timer = setInterval(() => chatWorkingLine(c), 1000);
  chatWorkingLine(c);
  chatAdd(c, c.col, c.working);
}
/** The same thing for that long: said to be still going on, as the agent itself says nothing then. */
const STILL_MS = 60 * 1000;
/** What the agent is doing right now, from its last running step, its thoughts or its text. */
function chatDoing(c) {
  if (c.waiting) return T("chat.waiting");
  const step = [...(c.steps?.querySelectorAll(".cv-step.run") || [])].at(-1);
  const what = step
    ? step.querySelector("summary").textContent.replace(/\s+/g, " ").trim()
    : c.command
      ? T("chat.cmd_loading", { cmd: c.command })
      : T(c.thought ? "chat.thought_now" : c.text ? "chat.writing" : "chat.thinking");
  // The step itself, not its words alone: the same command run again starts a new wait.
  const on = step || what;
  if (c.doing?.on !== on) c.doing = { on, at: Date.now() };
  const short = what.length > 70 ? `${what.slice(0, 70).trimEnd()}…` : what;
  return Date.now() - c.doing.at < STILL_MS ? short : T("chat.still", { what: short });
}
/** "52 s", "3 min 05 s": the seconds stay, seen moving they say it goes on. */
function chatTime(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return T("chat.seconds", { s });
  return T("chat.minutes", { m: Math.floor(s / 60), s: String(s % 60).padStart(2, "0") });
}
/** The one line that says the agent is at work: on the list of its steps while there is one, folded;
 * else last in the thread. */
function chatWorkingLine(c) {
  if (!c.working) return;
  const steps = c.steps?.since && !c.steps.until ? c.steps : null;
  const now = `${chatDoing(c)} · ${chatTime(Date.now() - c.busySince)}`;
  const onSteps = !!steps && !steps.open;
  c.working.hidden = onSteps;
  c.working.textContent = `✶ ${now}`;
  if (!steps) return;
  steps.now = onSteps ? now : "";
  // Opened or folded by hand: the line moves at once, not at the next second.
  steps.ontoggle ||= () => c.steps === steps && chatWorkingLine(c);
  chatStepsCount(steps);
}
/** Keeps the "working…" line last in the thread. */
function chatTail(c) {
  if (c.working) c.col.append(c.working);
}
/** A picture of the chat, shown large on a click. */
function picButton(url) {
  const b = el("button", "pic-btn");
  b.type = "button";
  b.title = T("chat.picture_zoom");
  b.setAttribute("aria-label", b.title);
  const pic = el("img");
  pic.src = url;
  pic.alt = "";
  b.append(pic);
  b.onclick = () => picZoom(url);
  return b;
}
/** A picture over the whole window, fitted to it; a click on it shows it at its real size. */
function picZoom(url) {
  $("#picZoom").classList.remove("real");
  $("#picZoomImg").src = url;
  $("#picZoom").hidden = false;
}
$("#picZoomSize").onclick = () => $("#picZoom").classList.toggle("real");
/** The pictures of a message, above its text; "" for one too heavy to be shown again. */
function chatMePics(me, urls) {
  if (!urls.length) return;
  const pics = el("div", "cv-me-pics");
  for (const url of urls) {
    if (!url) {
      pics.append(el("span", "cv-me-nopic", `🖼 ${T("chat.picture")}`));
      continue;
    }
    pics.append(picButton(url));
  }
  me.prepend(pics);
}
function chatUser(c, text, images = [], files = []) {
  if (c.ended) return;
  if (images.length && !c.proto.images(c)) {
    toast(T("chat.no_images", { agent: c.agentName }), true);
    images = [];
    if (!text && !files.length) return;
  }
  c.turn = c.steps = c.text = null;
  chatTasksTurn(c);
  c.lastAnswer = null;
  c.pendingQuestions = null;
  chatQuestionClear(c);
  const me = chatMe(c, text);
  const typed = text;
  if (files.length) {
    const row = el("div", "cv-me-files");
    for (const name of files) {
      const link = chatFileLink(c, "cv-file", baseName(name), name);
      link.prepend(icon("file"));
      row.append(link);
    }
    me.append(row);
    // The agent reads them where they are, by their @ mention.
    text = [text, files.map(fileMention).join(" ")].filter(Boolean).join("\n\n");
  }
  chatMePics(
    me,
    images.map((img) => img.url),
  );
  chatAdd(c, c.col, me);
  c.log.scrollTop = c.log.scrollHeight;
  c.hold = me;
  chatBusy(c, true);
  const uuid = crypto.randomUUID();
  chatBackButton(c, me, uuid);
  chatCopyButton(me, typed);
  chatWhen(chatMeFoot(me), Date.now());
  Promise.resolve(c.proto.send(c, text, images, uuid)).catch((e) => chatAdd(c, c.col, el("div", "cv-err", String(e))));
}
/** The assistant's block of the current answer: avatar, steps and text. */
function chatTurn(c) {
  if (c.turn) return (c.spoke = c.turn);
  const turn = el("div", "cv-turn");
  const avatar = el("img", "cv-avatar");
  avatar.src = "icon.svg";
  avatar.alt = "";
  c.turn = c.spoke = el("div", "cv-body");
  turn.append(avatar, c.turn);
  chatAdd(c, c.col, turn);
  // From the start, or the text would move down when the answer ends, which sets the final time.
  if (c.busy && c.col.isConnected && !c.acp?.replaying) chatTurnWhen(c.turn, Date.now());
  chatTail(c);
  return c.turn;
}
/** The folded list of what the agent did and thought before the text; a new one after each piece
 * of text. Timed while it is live (not when drawn from the record), so a long think shows it goes on. */
function chatStepsEl(c) {
  const d = el("details", "cv-steps");
  d.append(el("summary", "cv-steps-sum"), el("div", "cv-steps-list"));
  d.since = c.busy && c.col.isConnected && !c.acp?.replaying ? Date.now() : 0;
  return d;
}
function chatSteps(c) {
  if (c.steps) return c.steps;
  const d = chatStepsEl(c);
  c.steps = d;
  c.text = null;
  if (d.since && state.prefs.chatThinking === "active") chatStepsFollow(d);
  chatAdd(c, chatTurn(c), d);
  chatTurnHead(c.turn);
  chatTail(c);
  return d;
}
/** Shown while the agent works, in a few lines that follow it; a click in it keeps it open. */
function chatStepsFollow(steps) {
  steps.open = true;
  steps.classList.add("follow");
  const list = steps.querySelector(".cv-steps-list");
  list.addEventListener("click", () => steps.classList.remove("follow"), { once: true });
  const toEnd = () => {
    if (steps.classList.contains("follow")) list.scrollTop = list.scrollHeight;
  };
  steps.watch = new MutationObserver(toEnd);
  steps.watch.observe(list, { childList: true, subtree: true, characterData: true });
  // In a hidden tab the list cannot scroll: to its end once shown, not at the next step.
  steps.shown = new ResizeObserver(toEnd);
  steps.shown.observe(list);
}
/** The answer comes: the steps followed fold back, unless the user reads them or must answer one. */
function chatStepsUnfollow(steps) {
  steps?.watch?.disconnect();
  steps?.shown?.disconnect();
  if (!steps?.classList.contains("follow")) return;
  steps.classList.remove("follow");
  if (!steps.querySelector(".cv-step.ask")) steps.open = false;
}
/** The current list of steps is over: its time stops. */
function chatStepsEnd(c) {
  const steps = c.steps;
  c.steps = null;
  chatStepsUnfollow(steps);
  if (!steps?.since || steps.until) return;
  steps.until = Date.now();
  chatStepsCount(steps);
}
function chatStepsCount(steps) {
  // An agent's card stands in the thread, in no list of steps.
  if (!steps) return;
  const n = steps.querySelectorAll(".cv-step").length;
  const pending = steps.querySelector(".cv-step.ask");
  const running = !!steps.querySelector(".cv-step.run");
  const label = pending ? "chat.steps_ask" : running ? "chat.steps_running" : "chat.steps";
  // Only thoughts so far: the line says the model is thinking, not "0 steps".
  const live = steps.since && !steps.until;
  const count = n && tn(live && !pending ? "chat.steps" : label, n, { n });
  const time = steps.until - steps.since >= 500 ? chatTime(steps.until - steps.since) : "";
  const text =
    live && steps.now
      ? [`✶ ${steps.now}`, count]
      : [n ? `✶ ${count}` : `💭 ${T(live ? "chat.thought_now" : "chat.thought")}`, time];
  const sum = steps.querySelector("summary");
  const when = sum.querySelector(".cv-when");
  sum.replaceChildren(...(when ? [when] : []), text.filter(Boolean).join(" · "));
  chatThoughtAlone(steps, !n);
  steps.classList.toggle("ask", !!pending);
  if (pending) steps.open = true;
}
/** Only a thought in the list: opening the list shows it, not a second "Thought" to open. */
function chatThoughtAlone(steps, alone) {
  if (steps.classList.contains("thought-only") === alone) return;
  steps.classList.toggle("thought-only", alone);
  // Being read as a first step comes: left open. Not when the list is only open while it works.
  const read = steps.open && !steps.classList.contains("follow");
  const open = alone || read || state.prefs.chatThinking === "open";
  for (const box of steps.querySelectorAll(".cv-thought")) box.open = open;
}
function chatStep(c, cls, label, detail, steps = chatSteps(c)) {
  const step = chatStepNode(cls, label, detail);
  chatAdd(c, steps.querySelector(".cv-steps-list"), step);
  chatStepsCount(steps);
  return step;
}
function chatStepNode(cls, label, detail) {
  const step = el("details", `cv-step ${cls}`);
  const sum = el("summary", "", label);
  // Toggled here: WebKitGTK also closed the "N steps" around it on a click on a step.
  sum.onclick = (e) => {
    e.preventDefault();
    e.stopPropagation();
    step.open = !step.open;
  };
  step.append(sum);
  if (detail) step.append(typeof detail === "string" ? el("pre", "", detail) : detail);
  return step;
}
/** Tools whose step shows the change made, not what the tool said back ("file updated"). */
const EDIT_TOOLS = new Set(["Edit", "MultiEdit", "Write"]);
/** The changes of an Edit, MultiEdit or Write call, as pairs of old and new text. */
function stepEdits(name, input) {
  if (name === "Write") return [["", input.content || ""]];
  const edits = name === "MultiEdit" ? input.edits || [] : [input];
  return edits.map((e) => [e.old_string || "", e.new_string || ""]);
}
const textLines = (text) => (text ? text.replace(/\n$/, "").split("\n") : []);
/** "+3 −1": how many lines a change adds and removes. */
function stepCount(edits) {
  let added = 0;
  let removed = 0;
  for (const [before, after] of edits) {
    added += textLines(after).length;
    removed += textLines(before).length;
  }
  return removed ? `+${added} −${removed}` : `+${added}`;
}
/** The change as Claude Code shows it: removed lines in red, added ones in green. */
function stepDiff(name, input) {
  const box = el("div", "cv-diff");
  box.append(el("div", "cv-diff-file", input.file_path || ""));
  for (const [before, after] of stepEdits(name, input)) {
    const hunk = el("div", "cv-diff-hunk");
    for (const line of textLines(before)) hunk.append(el("div", "del", `− ${line}`));
    for (const line of textLines(after)) hunk.append(el("div", "add", `+ ${line}`));
    box.append(hunk);
  }
  return box;
}
function stepLabel(name, input) {
  const file = input.file_path ? baseName(input.file_path) : "";
  if (name === "Bash") return input.description || input.command;
  if (name === "Read") return T("chat.step_read", { file });
  if (name === "Write") return `${T("chat.step_write", { file })} · ${stepCount(stepEdits(name, input))}`;
  if (name === "Edit" || name === "MultiEdit")
    return `${T("chat.step_edit", { file })} · ${stepCount(stepEdits(name, input))}`;
  if (name === "Glob" || name === "Grep") return T("chat.step_search", { what: input.pattern || "" });
  if (name === "WebFetch" || name === "WebSearch") return T("chat.step_web", { what: input.url || input.query || "" });
  if (name === "AskUserQuestion") return T("chat.step_question");
  return name;
}
function stepDetail(name, input) {
  if (name === "Bash") return input.command;
  if (EDIT_TOOLS.has(name)) return stepDiff(name, input);
  return JSON.stringify(input, null, 2);
}
/** A short change is shown open in its list of steps: it is what the user wants to see. */
const DIFF_OPEN_MAX = 30;
/** Whether a tool call launches a subagent (Claude Agent/Task, Antigravity invoke_subagent, Copilot/OpenCode task). */
const SUBAGENT_TOOLS = new Set(["Agent", "Task", "Subagent", "invoke_subagent", "subagent", "task"]);
function isSubagentTool(name, input) {
  const n = String(name || "");
  // A tool's name, one word: Antigravity titles its other calls with their file or command, which may say "subagent".
  if (SUBAGENT_TOOLS.has(n) || /^[\w-]*subagent$/i.test(n)) return true;
  return !!(
    input &&
    typeof input === "object" &&
    (input.subagent_type || input.Role || input.TypeName || (input.agent_type && input.prompt))
  );
}
function subagentTitle(name, input) {
  const obj = input && typeof input === "object" ? input : {};
  const role = obj.Role || obj.subagent_type || obj.agent_type || obj.TypeName || "";
  const rawDesc = obj.description || (obj.Prompt || obj.prompt || "").split("\n")[0] || "";
  const desc = rawDesc.length > 72 ? `${rawDesc.slice(0, 72)}…` : rawDesc;
  return role && desc ? `${role} · ${desc}` : role || desc || name;
}
function subagentStep(c, cls, id, name, input) {
  const obj = input && typeof input === "object" ? input : {};
  const body = el("div", "cv-sub-body");
  const promptText = obj.Prompt || obj.prompt || "";
  if (promptText) {
    const pd = el("details", "cv-sub-prompt");
    const ps = el("summary", "", T("chat.subagent_prompt"));
    ps.onclick = (e) => {
      e.preventDefault();
      e.stopPropagation();
      pd.open = !pd.open;
    };
    pd.append(ps, el("pre", "", promptText));
    body.append(pd);
  }
  const subSteps = el("div", "cv-sub-steps");
  const subOut = el("div", "cv-sub-out");
  body.append(subSteps, subOut);
  const baseLabel = subagentTitle(name, obj);
  // In the thread itself, not folded among the steps: it works on its own, often for long, and
  // the steps after it start a new list below it.
  chatStepsEnd(c);
  const step = chatStepNode(`${cls} cv-subagent`, baseLabel, body);
  const label = el("span", "cv-sub-label", baseLabel);
  const open = el("button", "cv-sub-open", T("agents.open"));
  open.type = "button";
  open.hidden = true;
  open.title = T("agents.open_tip");
  open.onclick = (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (step.agentId) agentOpen(step.agentId);
  };
  step.subState = el("span", "cv-sub-state");
  step.querySelector(":scope > summary").replaceChildren(icon("bot"), label, step.subState, open);
  step.subLabel = label;
  step.openBtn = open;
  chatAdd(c, chatTurn(c), step);
  chatTail(c);
  agentsSoon();
  step.tool = name;
  step.isSubagent = true;
  step.subBase = baseLabel;
  step.subPrompt = promptText.trim().split(/\s+/).join(" ");
  step.subSteps = subSteps;
  step.subOut = subOut;
  if (id) c.tools.set(id, step);
  return step;
}
function subagentUpdateCount(parent) {
  if (!parent?.isSubagent) return;
  const live = parent.subSteps.querySelectorAll(":scope > .cv-step").length;
  const n = Math.max(live, parent.diskSteps || 0);
  parent.subLabel.textContent = n ? `${parent.subBase} (${tn("chat.subagent_steps", n, { n })})` : parent.subBase;
}
function subagentSetOut(c, parent, text) {
  if (!parent?.subOut || !text) return;
  if (!parent.subMd) {
    parent.subMd = chatMarkdown(c);
    parent.subOut.replaceChildren(parent.subMd.box);
  }
  chatDrawMd(parent.subMd, text);
}
const REPORT_FRAME = /^\[Subagent hand-back\].*The report follows:\n/m;
const REPORT_TRAILER = /^agentId: \S+ \(use SendMessage[\s\S]*/m;
const REPORT_ELSEWHERE = /^\s*This agent's report was delivered to you as a message/;
/** What the agent answered, out of the notes Claude Code puts around it for the model: a frame, the
 * report indented under it, then the agent's id and usage. Empty when it only says the report was
 * given elsewhere: the card has it already. */
function subagentReport(output) {
  if (REPORT_ELSEWHERE.test(output)) return "";
  const text = output.replace(REPORT_TRAILER, "");
  const frame = REPORT_FRAME.exec(text);
  if (!frame) return text.trim();
  return text
    .slice(frame.index + frame[0].length)
    .replace(/^ {2}/gm, "")
    .trim();
}
function claudeSubEvent(c, pid, ev) {
  const parent = c.tools.get(pid);
  if (!parent?.isSubagent) return;
  if (ev.type === "assistant") {
    for (const b of ev.message?.content || []) {
      if (b.name === "SubagentHandback") {
        // How Claude Code's agents give their answer: no step, and it replaces what they said on the way.
        subagentSetOut(c, parent, b.input?.message);
      } else if (b.type === "tool_use") {
        const child = el("details", "cv-step run");
        const sum = el("summary", "", stepLabel(b.name, b.input || {}));
        sum.onclick = (e) => {
          e.preventDefault();
          e.stopPropagation();
          child.open = !child.open;
        };
        child.append(sum);
        const det = stepDetail(b.name, b.input || {});
        if (det) child.append(typeof det === "string" ? el("pre", "", det) : det);
        child.tool = b.name;
        if (b.id) c.tools.set(b.id, child);
        parent.subSteps.append(child);
        subagentUpdateCount(parent);
      } else if (b.type === "text" && b.text?.trim()) {
        parent.subText = parent.subText ? `${parent.subText}\n\n${b.text}` : b.text;
        subagentSetOut(c, parent, parent.subText);
      }
    }
  } else if (ev.type === "user") {
    for (const b of ev.message?.content || []) b.type === "tool_result" && chatToolResult(c, b);
  }
}
/** A step for call `id` of tool `name`, its change open when short. */
function stepFor(c, cls, id, name, input) {
  if (isSubagentTool(name, input)) return subagentStep(c, cls, id, name, input);
  const step = chatStep(c, cls, stepLabel(name, input), stepDetail(name, input));
  step.tool = name;
  if (id) c.tools.set(id, step);
  if (EDIT_TOOLS.has(name) && step.querySelectorAll(".cv-diff-hunk > div").length <= DIFF_OPEN_MAX) step.open = true;
  return step;
}
/** Claude keeps its list of tasks with tools of its own: shown as the plan of the other agents, not as
 * steps. A task is numbered by the answer to its call, so each call is applied once answered. */
const TASK_TOOLS = new Set(["TaskCreate", "TaskUpdate", "TaskList", "TaskGet", "TodoWrite"]);
function chatTaskCall(c, id, name, input) {
  if (!TASK_TOOLS.has(name) || !id || !input) return false;
  c.taskCalls.set(id, { name, input });
  return true;
}
function chatTaskDone(c, id, ok, output) {
  const call = c.taskCalls.get(id);
  if (!call) return false;
  c.taskCalls.delete(id);
  if (ok && chatTaskApply(c, call, output || "")) chatTasksDraw(c);
  return true;
}
/** Whether the call changed the list. */
function chatTaskApply(c, { name, input }, output) {
  if (name === "TodoWrite" && Array.isArray(input.todos)) {
    c.tasks = new Map(input.todos.map((t, i) => [String(i), { content: t.content, status: t.status }]));
    return true;
  }
  if (name === "TaskCreate") {
    const made = /#(\S+) created/.exec(output);
    if (made) c.tasks.set(made[1], { content: input.subject, status: "pending" });
    return !!made;
  }
  const key = String(input.taskId);
  const task = c.tasks.get(key);
  if (name !== "TaskUpdate" || !task) return false;
  if (input.status === "deleted") return c.tasks.delete(key);
  task.status = input.status || task.status;
  task.content = input.subject || task.content;
  return true;
}
/** The tasks of this message: those done before it are no progress of its own. */
function chatTasksDraw(c) {
  const entries = [...c.tasks.values()].filter((t) => !t.before);
  if (entries.length) return acpPlan(c, entries);
  c.plan?.remove();
  c.plan = null;
  c.progress = "";
}
/** A new message: its list starts without what is already done. */
function chatTasksTurn(c) {
  c.plan = null;
  for (const task of c.tasks.values()) task.before = task.status === "completed";
}
function chatTool(c, block) {
  chatTextEnd(c);
  if (chatTaskCall(c, block.id, block.name, block.input)) return;
  stepFor(c, "run", block.id, block.name, block.input);
}
/** The text of a tool's result: a string, or text blocks (pictures and the like left out, as in the record). */
function resultText(content) {
  if (!Array.isArray(content)) return content || "";
  return content
    .map((part) => part.text)
    .filter(Boolean)
    .join("\n");
}
function chatToolResult(c, block) {
  const text = resultText(block.content);
  chatToolDone(c, block.tool_use_id, !block.is_error, text);
}
/** A yes/no docked in the composer for `step`; the step itself only shows it is waiting, then
 * the answer. */
function stepButtons(c, step, title, detail, choices, onPick) {
  step.classList.add("ask");
  const card = el("div", "cv-approval");
  const text = el("div", "cv-approval-text");
  const head = el("span", "cv-approval-title", title);
  head.title = T("chat.approval_more");
  head.onclick = () => card.classList.toggle("open");
  text.append(head);
  if (detail) {
    // One line, cut; a click shows it whole.
    const code = el("code", "cv-approval-code", detail);
    code.title = T("chat.approval_more");
    code.onclick = () => card.classList.toggle("open");
    text.append(code);
  }
  const row = el("div", "cv-approval-actions");
  for (const [label, value, primary, tip, refuses] of [...choices].reverse()) {
    const b = el("button", primary ? "cv-btn primary" : "cv-btn", label);
    b.type = "button";
    markAnswer(b, primary, refuses || value === "deny");
    if (tip) b.title = tip;
    b.onclick = () => {
      onPick(value);
      chatAnswered(c, step);
    };
    row.append(b);
  }
  card.append(el("span", "cv-approval-dot"), text, row);
  step.card = card;
  c.approvals.append(card);
  askKeysSoon();
  chatStepsCount(step.closest(".cv-steps"));
  c.waiting = true;
  attention(c.t.key || c.key, c.t);
}
function chatAnswered(c, step) {
  if (step.autoAllow) {
    c.toolAsks?.delete(step.autoAllow);
    step.autoAllow = null;
  }
  step.card?.remove();
  step.card = null;
  askKeysSoon();
  step.classList.remove("ask");
  delete step.querySelector("summary").dataset.ask;
  c.waiting = !!(c.approvals.childElementCount || c.qBox?.childElementCount);
  if (!c.waiting) setWaiting(c.t, false);
  const group = step.closest(".cv-steps");
  if (group) chatStepsCount(group);
}
/* ---- Interactive multiple-choice questions (Claude AskUserQuestion & ACP ask_question). */
const Q_REC_RE = /^\((?:Recommended|Recommand[eé])\)\s*|\s*\((?:Recommended|Recommand[eé])\)\s*$/i;
const Q_OPT_RE = /^\s*[-*]\s+\[(\d+)\]\s+(.+)$/;
const Q_MULTI_RE = /\b(select all|multiple|plusieurs|quelles options|which options|check all)\b/i;
function parseQuestionOption(opt) {
  const raw = typeof opt === "string" ? opt : String(opt?.label || opt?.text || "");
  const recommended = Q_REC_RE.test(raw);
  const label = raw.replace(Q_REC_RE, "").trim() || raw.trim();
  const description = typeof opt === "object" && opt?.description ? String(opt.description).trim() : "";
  return { rawLabel: raw.trim(), label, description, recommended };
}
function normalizeQuestions(list) {
  if (!Array.isArray(list)) return [];
  return list
    .filter((q) => q && typeof q.question === "string" && Array.isArray(q.options) && q.options.length >= 2)
    .map((q) => ({
      header: String(q.header || "").trim(),
      question: q.question.trim(),
      multi: !!(q.multiSelect ?? q.is_multi_select),
      options: q.options.map(parseQuestionOption),
    }));
}
function collectBracketOptions(lines, start) {
  const opts = [];
  let i = start;
  while (i < lines.length) {
    const line = lines[i];
    const m = Q_OPT_RE.exec(line);
    if (m) {
      opts.push(m[2].trim());
      i++;
    } else if (!line.trim()) {
      if (i + 1 < lines.length && Q_OPT_RE.test(lines[i + 1])) i++;
      else break;
    } else if (/^\s{2,}\S/.test(line) && opts.length) {
      opts[opts.length - 1] += ` ${line.trim()}`;
      i++;
    } else {
      break;
    }
  }
  return { opts, next: i };
}
function cleanQuestionPrompt(line) {
  return line
    .trim()
    .replace(/^#+\s+/, "")
    .replace(/^\d+[.)]\s+/, "")
    .replace(/^\*\*(.+)\*\*$/, "$1")
    .replace(/^__(.+)__$/, "$1")
    .trim();
}
function parseMarkdownQuestions(src) {
  if (!src || !/\[\s*1\s*\]/.test(src)) return [];
  const lines = src.split(/\r?\n/);
  const out = [];
  let inFence = false;
  let prompt = "";
  let from = 0;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      prompt = "";
      continue;
    }
    if (inFence) continue;
    const m = Q_OPT_RE.exec(line);
    if (m && m[1] === "1" && prompt) {
      const { opts, next } = collectBracketOptions(lines, i);
      if (opts.length >= 2) {
        const parsed = opts.map(parseQuestionOption);
        const recCount = parsed.filter((o) => o.recommended).length;
        const multi = recCount > 1 || Q_MULTI_RE.test(prompt);
        out.push({ header: "", question: prompt, multi, options: parsed, lines: [from, next] });
      }
      prompt = "";
      i = next - 1;
      continue;
    }
    if (line.trim() && !/^\s*[-*]\s+/.test(line)) {
      prompt = cleanQuestionPrompt(line);
      from = i;
    }
  }
  return out;
}
function chatInlineNode(text) {
  const frag = document.createDocumentFragment();
  const parts = String(text || "").split(/`([^`]+)`/);
  for (let i = 0; i < parts.length; i++) {
    if (!parts[i]) continue;
    frag.append(i % 2 === 1 ? el("code", "cv-q-code", parts[i]) : document.createTextNode(parts[i]));
  }
  return frag;
}
function chatQuestionClear(c) {
  if (c.qBox) c.qBox.replaceChildren();
  c.qCancel = null;
  const piece = c.qAsked;
  c.qAsked = null;
  if (!piece) return;
  piece.box.hidden = false;
  chatRender(c, piece, true);
}
/** An agent that writes its questions in its answer (Antigravity): those of the card leave the text
 * while it is open, not to be read twice; chatQuestionClear puts them back, as the record has them. */
function chatQuestionHide(c, piece, written, shown) {
  const asked = new Set(shown.map((q) => cleanQuestionPrompt(q.question)));
  const twice = written.filter((q) => asked.has(q.question));
  if (!twice.length) return;
  const lines = piece.src.split(/\r?\n/);
  const rest = lines.filter((_, i) => !twice.some(({ lines: [from, to] }) => i >= from && i < to)).join("\n");
  const stick = chatNearBottom(c);
  c.qAsked = piece;
  piece.box.hidden = !rest.trim();
  chatDrawMd(piece, rest);
  if (stick) chatStick(c);
}
const chatQuestionAnswered = (st) => st.picked.size > 0 || !!st.other.trim();
function chatQuestionAnswer(q, st, raw) {
  const vals = [...st.picked]
    .sort((a, b) => a - b)
    .map((idx) => (raw ? q.options[idx].rawLabel : q.options[idx].label));
  if (st.other.trim()) vals.push(st.other.trim());
  return vals.join(", ");
}
/** The question the main button leads to: the next one with no answer, back to the first ones if
 * they were passed over; -1 when only `active` is left, or none: the answers can then be sent. */
function chatQuestionNext(states, active) {
  const open = (st, i) => i !== active && !chatQuestionAnswered(st);
  const after = states.findIndex((st, i) => i > active && open(st, i));
  return after >= 0 ? after : states.findIndex(open);
}
function chatQuestionOptEl(q, opt, oi, st, onPick) {
  const sel = st.picked.has(oi);
  const btn = el("button", sel ? "cv-q-opt sel" : "cv-q-opt");
  btn.type = "button";
  btn.dataset.oi = String(oi);
  const mark = el("span", "cv-q-mark", q.multi ? (sel ? "☑" : "☐") : sel ? "●" : "○");
  const body = el("span", "cv-q-opt-body");
  const main = el("span", "cv-q-opt-main");
  main.append(chatInlineNode(opt.label));
  if (opt.recommended) main.append(el("span", "cv-q-rec", T("chat.q_recommended")));
  body.append(main);
  if (opt.description) body.append(el("span", "cv-q-opt-desc", opt.description));
  btn.append(mark, body);
  btn.onclick = () => onPick(oi);
  return btn;
}
function chatQuestionShow(c, questions, { onSubmit, onCancel } = {}) {
  if (!c.qBox || !questions.length) return;
  const states = questions.map(() => ({ picked: new Set(), other: "" }));
  let active = 0;
  const hasRec = questions.some((q) => q.options.some((o) => o.recommended));
  const cancel = () => {
    chatQuestionClear(c);
    onCancel?.();
  };
  c.qCancel = cancel;
  const submit = () => {
    const map = {};
    const list = [];
    questions.forEach((q, i) => {
      map[q.question] = chatQuestionAnswer(q, states[i], true);
      list.push({ index: i, question: q.question, answer: chatQuestionAnswer(q, states[i], false) });
    });
    chatQuestionClear(c);
    onSubmit?.({ map, list });
  };
  // "Next" until every question has its answer: sending from the first one would skip the others.
  const advance = () => {
    if (!chatQuestionAnswered(states[active])) return;
    const next = chatQuestionNext(states, active);
    if (next < 0) return submit();
    active = next;
    draw();
  };
  const applyRec = () => {
    questions.forEach((q, i) => {
      const rec = q.options.map((o, idx) => (o.recommended ? idx : -1)).filter((idx) => idx >= 0);
      if (!rec.length) return;
      states[i].picked = new Set(q.multi ? rec : [rec[0]]);
      states[i].other = "";
    });
    draw();
  };
  const syncLive = (card) => {
    const q = questions[active];
    const st = states[active];
    for (const btn of card.querySelectorAll(".cv-q-opt")) {
      const sel = st.picked.has(Number(btn.dataset.oi));
      btn.classList.toggle("sel", sel);
      btn.querySelector(".cv-q-mark").textContent = q.multi ? (sel ? "☑" : "☐") : sel ? "●" : "○";
    }
    card
      .querySelectorAll(".cv-q-tab")
      .forEach((tab, i) => tab.classList.toggle("done", chatQuestionAnswered(states[i])));
    const send = card.querySelector(".cv-q-send");
    send.disabled = !chatQuestionAnswered(st);
    send.textContent =
      chatQuestionNext(states, active) >= 0
        ? `${T("chat.q_next")} →`
        : T(questions.length > 1 ? "chat.q_send_many" : "chat.q_send_one");
  };
  const draw = () => {
    const q = questions[active];
    const st = states[active];
    const card = el("div", "cv-qcard");
    const head = el("div", "cv-q-head");
    const title = questions.length > 1 ? T("chat.q_title_many", { n: questions.length }) : T("chat.q_title_one");
    head.append(el("span", "cv-q-title", `❓ ${title}`));
    if (hasRec) {
      const recBtn = el("button", "cv-btn cv-q-rec-all", T("chat.q_use_rec"));
      recBtn.type = "button";
      recBtn.onclick = applyRec;
      head.append(recBtn);
    }
    const close = el("button", "cv-info-close", "×");
    close.type = "button";
    close.title = T("chat.q_dismiss");
    close.setAttribute("aria-label", T("chat.q_dismiss"));
    close.onclick = cancel;
    head.append(close);
    card.append(head);
    if (questions.length > 1) {
      const tabs = el("div", "cv-q-tabs");
      questions.forEach((item, i) => {
        const lbl = item.header ? `${i + 1} · ${item.header}` : `${i + 1}`;
        const tab = el(
          "button",
          `cv-q-tab${i === active ? " on" : ""}${chatQuestionAnswered(states[i]) ? " done" : ""}`,
          lbl,
        );
        tab.type = "button";
        tab.onclick = () => {
          active = i;
          draw();
        };
        tabs.append(tab);
      });
      card.append(tabs);
    }
    const body = el("div", "cv-q-body");
    const prompt = el("div", "cv-q-prompt");
    prompt.append(
      chatInlineNode(q.question),
      el("span", "cv-q-mode", T(q.multi ? "chat.q_pick_many" : "chat.q_pick_one")),
    );
    const opts = el("div", "cv-q-opts");
    const onPick = (oi) => {
      if (q.multi) {
        if (st.picked.has(oi)) st.picked.delete(oi);
        else st.picked.add(oi);
      } else {
        const had = st.picked.has(oi);
        st.picked.clear();
        if (!had) {
          st.picked.add(oi);
          st.other = "";
          other.value = "";
        }
      }
      syncLive(card);
    };
    q.options.forEach((opt, oi) => opts.append(chatQuestionOptEl(q, opt, oi, st, onPick)));
    const other = el("input", "cv-q-other");
    other.type = "text";
    other.value = st.other;
    other.placeholder = T("chat.q_other_ph");
    other.oninput = () => {
      st.other = other.value;
      if (!q.multi && st.other.trim()) st.picked.clear();
      syncLive(card);
    };
    other.onkeydown = (e) => {
      if (e.key !== "Enter") return;
      e.preventDefault();
      advance();
    };
    body.append(prompt, opts, other);
    const foot = el("div", "cv-q-foot");
    if (questions.length > 1) {
      const nav = el("div", "cv-q-nav");
      const prev = el("button", "cv-btn", `← ${T("chat.q_prev")}`);
      prev.type = "button";
      prev.disabled = active === 0;
      prev.onclick = () => {
        active--;
        draw();
      };
      nav.append(prev);
      foot.append(nav);
    }
    const actions = el("div", "cv-q-actions");
    const dismiss = el("button", "cv-btn", T("chat.q_dismiss"));
    dismiss.type = "button";
    dismiss.onclick = cancel;
    const send = el("button", "cv-btn primary cv-q-send", "");
    send.type = "button";
    send.onclick = advance;
    actions.append(dismiss, send);
    foot.append(actions);
    card.append(body, foot);
    syncLive(card);
    c.qBox.replaceChildren(card);
  };
  draw();
}
function chatClaudeQuestion(c, id, step, input) {
  const questions = normalizeQuestions(input.questions);
  if (!questions.length) return false;
  step.classList.add("ask");
  step.querySelector("summary").dataset.ask = T("chat.waiting_short");
  const group = step.closest(".cv-steps");
  if (group) chatStepsCount(group);
  c.waiting = true;
  attention(c.t.key || c.key, c.t);
  const finish = (response, denied) => {
    chatSend(c, { type: "control_response", response: { subtype: "success", request_id: id, response } });
    if (denied) step.classList.add("no");
    chatAnswered(c, step);
  };
  chatQuestionShow(c, questions, {
    onSubmit: ({ map }) => finish({ behavior: "allow", updatedInput: { ...input, answers: map } }, false),
    onCancel: () => finish({ behavior: "deny", message: "The user dismissed these questions." }, true),
  });
  return true;
}
function chatFormatAnswers(questions, list) {
  if (questions.length === 1) return list[0]?.answer || "";
  return list.map((x) => `${x.index + 1}. ${x.question}\n→ ${x.answer}`).join("\n\n");
}
const chatQuestionKey = (qs) => JSON.stringify(qs.map((q) => [q.question, q.options.map((o) => o.rawLabel)]));
function chatMaybeQuestions(c) {
  const written = parseMarkdownQuestions(c.lastAnswer?.src);
  const qs = c.pendingQuestions?.length ? c.pendingQuestions : written;
  c.pendingQuestions = null;
  if (!qs.length) return;
  chatQuestionShow(c, qs, {
    onSubmit: ({ list }) => {
      (c.qDone ||= new Set()).add(chatQuestionKey(qs));
      const text = chatFormatAnswers(qs, list);
      if (text) chatUser(c, text);
    },
  });
  if (c.lastAnswer) chatQuestionHide(c, c.lastAnswer, written, qs);
}
function chatPermission(c, id, name, input) {
  const tool = [...c.tools.entries()].reverse().find(([, s]) => s.classList.contains("run"))?.[1];
  const step = tool || chatStep(c, "run", stepLabel(name, input), stepDetail(name, input));
  if (name === "AskUserQuestion" && chatClaudeQuestion(c, id, step, input || {})) return;
  const respond = (allow) => {
    const response = allow
      ? { behavior: "allow", updatedInput: input }
      : { behavior: "deny", message: "The user refused this action." };
    chatSend(c, { type: "control_response", response: { subtype: "success", request_id: id, response } });
    if (!allow) step.classList.add("no");
  };
  step.querySelector("summary").dataset.ask = T("chat.waiting_short");
  const file = baseName(input.file_path || "");
  const title =
    name === "Bash"
      ? T("chat.approve_cmd")
      : file
        ? T("chat.approve_file", { file })
        : T("chat.approve_tool", { tool: name });
  const choices = [
    [T("chat.allow"), "allow", true],
    ...(c.autoMode ? [] : [[T("chat.auto_btn"), "auto", false, T("chat.auto_btn_claude_tip")]]),
    [T("chat.deny"), "deny", false],
  ];
  stepButtons(c, step, title, stepDetail(name, input), choices, (pick) => {
    respond(pick !== "deny");
    if (pick === "auto") void chatSetAuto(c, true);
  });
}
/** What the HTML of an answer may hold: what markdown itself draws, and a few text tags. Nothing that draws
 * (svg, math), plays, asks, or hides a part of the text from who reads it. */
const ANSWER_HTML = {
  ALLOWED_TAGS: (
    "a abbr b blockquote br code dd del details div dl dt em h1 h2 h3 h4 h5 h6 hr i img ins kbd li mark ol p pre " +
    "q s samp small span strong sub summary sup table tbody td tfoot th thead tr u ul var"
  ).split(" "),
  // The data-* ones are Toast UI's own; any other could pass for Odesk's.
  ALLOWED_ATTR: (
    "alt class colspan href open rowspan src start title align " +
    "data-nodeid data-task data-task-checked data-backticks data-language"
  ).split(" "),
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
};
/** A piece of the answer, as markdown: Toast UI's viewer (its HTML cleaned: ANSWER_HTML), redrawn at most
 * every 250 ms while the text streams in. */
function chatMarkdown(c) {
  const box = el("div", "cv-text");
  const viewer = toastui.Editor.factory({
    el: box,
    viewer: true,
    usageStatistics: false,
    theme: isDark() ? "dark" : "light",
    initialValue: "",
    customHTMLSanitizer: (html) => DOMPurify.sanitize(html, ANSWER_HTML),
    customHTMLRenderer: {
      link(node, { entering }) {
        if (!entering) return { type: "closeTag", tagName: "a" };
        // DOMPurify drops `file://` hrefs; stripping the scheme keeps local paths safe and clickable.
        const href = (node.destination || "").replace(/^file:\/\//i, "");
        return { type: "openTag", tagName: "a", attributes: { href } };
      },
    },
  });
  // A link opens in the browser, a file in its usual app: followed in place, it would replace
  // Odesk's own page.
  box.addEventListener("click", (e) => {
    const a = e.target.closest("a[href]");
    if (!a) return;
    e.preventDefault();
    chatOpenLink(c, a.getAttribute("href") || "");
  });
  for (const type of ["mouseover", "focusin"]) box.addEventListener(type, (e) => linkTip(e.target.closest("a[href]")));
  return { box, viewer, src: "", timer: 0 };
}
/** Where a link of an answer really goes, shown over it: its words may say something else, and so
 * may a title the answer gave it or what is in it. */
function linkTip(a) {
  if (!a) return;
  for (const inner of $$("[title]", a)) inner.removeAttribute("title");
  a.title = linkTarget(a.getAttribute("href") || "");
}
/** A link's target in full: a site as the browser will read it (a look-alike letter shows as
 * "xn--…"), a file as its path; without the invisible characters that could reorder it. */
function linkTarget(href) {
  let target = /^(?!file:)[a-z][a-z0-9+-]*:(?!\d)/i.test(href) ? href : linkPath(href);
  try {
    if (/^https?:/i.test(href)) target = new URL(href).href;
  } catch {
    /* kept as written */
  }
  return target.replace(/[\p{Cc}\p{Cf}]/gu, "\uFFFD");
}
/** A file a link of an answer points to, as a path: "file:///x", "/x", "x" (in the conversation's
 * folder), without the line it may name ("app.js:12", "app.js#L12"). */
function linkPath(href) {
  let path = href.replace(/^file:\/\//i, "");
  try {
    path = decodeURI(path);
  } catch {
    /* kept as written */
  }
  return path.replace(/#.*$/, "").replace(/:\d+(:\d+)?$/, "");
}
/** A link of an answer: a site in the browser; a file of the conversation's folders opened as
 * from the Files panel (an image in Odesk, a script shown in its folder); nothing outside them. */
async function chatOpenLink(c, href) {
  if (/^https?:/i.test(href)) return openUrl(href, c.cwd).catch(() => {});
  // Another scheme (mailto:, vscode:…) is not followed; "app.js:12" is a file and its line.
  if (!href || href.startsWith("#") || /^(?!file:)[a-z][a-z0-9+-]*:(?!\d)/i.test(href)) return;
  return chatOpenPath(c, linkPath(href));
}
/** The folders of the conversation, the one its agent really works in first: files are named from
 * it (shortRef), not always from the conversation's. */
async function openRoots(c) {
  const { dir } = await handDirs(c);
  const { main, roots } = await filesRoots();
  return [...new Set([dir, c?.cwd, main, ...roots].filter(Boolean))].map((r) => r.replace(/\/+$/, ""));
}
/** The folder Antigravity writes this conversation's documents in, out of the conversation's own:
 * { dir, files }, or null (another agent, nothing written yet). */
async function agentDocuments(c) {
  const id = c.acp?.sessionId || c.sessionId;
  return c.agent === "agy" && id ? invoke("agent_documents", { agent: c.agent, id }).catch(() => null) : null;
}
/** /artifact: the documents Antigravity wrote, as its terminal screen lists them; the only one is opened. */
async function chatArtifacts(c) {
  const docs = await agentDocuments(c);
  if (!docs?.files.length) return toast(T("chat.artifact_none"));
  const open = (name) => chatOpenPath(c, `${docs.dir}/${name}`);
  if (docs.files.length === 1) return open(docs.files[0]);
  c.cmdIdx = 0;
  chatSlashDraw(
    c,
    docs.files.map((name) => ({ label: name, run: () => void open(name) })),
  );
}
async function chatOpenPath(c, path) {
  const all = await openRoots(c);
  const within = (r) => r && path.startsWith(`${r}/`);
  let root = path.startsWith("/") ? all.find(within) : all[0];
  if (!root) root = [(await agentDocuments(c))?.dir].find(within);
  // The agent often works in a copy of the repository beside it (a git worktree).
  if (!root) root = [await invoke("worktree_holding", { path, dirs: all }).catch(() => null)].find(within);
  if (!root) return toast(T("chat.link_outside", { path: linkTarget(path) }), true);
  const relPath = path.startsWith("/") ? path.slice(root.length + 1) : path.replace(/^\.\//, "");
  const name = baseName(relPath);
  if (/\.(png|jpe?g|gif|webp|svg)$/i.test(name)) {
    return invoke("read_file_preview", { dir: root, relPath }).then(picZoom, toastError);
  }
  openWorkspaceFileExternally({ root, relPath });
}
/** The classes markdown itself gives: a code block's language, a list of tasks. */
const MD_CLASS = /^(lang-[\w+#.-]+|task-list-item|checked)$/;
/** HTML written in an answer keeps its tags, not what would let it pass for a part of Odesk or cover
 * one: names, styles, Odesk's own classes. */
function chatPlainHtml(box) {
  for (const e of $$(".toastui-editor-contents *", box)) {
    for (const name of ["id", "name", "style"]) e.removeAttribute(name);
    for (const cls of [...e.classList]) if (!MD_CLASS.test(cls)) e.classList.remove(cls);
  }
}
/** GitHub's callouts, which the agents write a lot: a quote that starts with "[!NOTE]" (or TIP,
 * IMPORTANT, WARNING, CAUTION). The viewer showed the mark as text, in a quote's pale grey: what
 * was flagged as important read as the least of the answer. Here a titled, coloured box. */
const MD_ALERT = /^\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*/i;
const MD_ALERT_ICON = { note: "ℹ️", tip: "💡", important: "❗", warning: "⚠️", caution: "⛔" };
function chatAlerts(box) {
  for (const quote of $$(".toastui-editor-contents blockquote", box)) {
    const first = quote.firstElementChild;
    const mark = first?.firstChild;
    const kind = mark?.nodeType === Node.TEXT_NODE && MD_ALERT.exec(mark.data)?.[1].toLowerCase();
    if (!kind) continue;
    mark.data = mark.data.replace(MD_ALERT, "");
    // The mark stood on its own line: neither that line break nor an empty paragraph is kept.
    if (!mark.data && mark.nextSibling?.nodeName === "BR") mark.nextSibling.remove();
    if (!first.textContent.trim() && !first.children.length) first.remove();
    quote.classList.add("cv-alert", `cv-alert-${kind}`);
    quote.prepend(el("div", "cv-alert-title", `${MD_ALERT_ICON[kind]} ${T(`chat.alert_${kind}`)}`));
  }
}
/** Markdown on screen, live or read back from the record: its code blocks with their buttons. */
function chatDrawMd(md, text) {
  md.viewer.setMarkdown(text);
  chatPlainHtml(md.box);
  chatAlerts(md.box);
  chatCodeTools(md.box);
}
function chatRender(c, piece, now) {
  clearTimeout(piece.timer);
  const draw = () => {
    const stick = chatNearBottom(c);
    chatDrawMd(piece, piece.src);
    if (stick) chatStick(c);
  };
  if (now) draw();
  else if (c.log.clientHeight) piece.timer = setTimeout(draw, 250);
}
/** Code blocks that read as commands: a shell's, or with no language said. */
const SHELL_LANGS = new Set(["", "bash", "sh", "shell", "zsh", "console", "shellsession"]);
/** A block of a diff: said so, or unnamed but made of hunks ("@@ -1,3 +1,4 @@"). */
const isDiffBlock = (lang, text) => lang === "diff" || lang === "patch" || (!lang && /^@@ .* @@/m.test(text));
const DIFF_LINE = [
  [/^(\+\+\+|---) /, "cv-dl-file"],
  [/^@@/, "cv-dl-hunk"],
  [/^\+/, "cv-dl-add"],
  [/^-/, "cv-dl-del"],
];
/** Each line of a diff coloured as in a terminal; the text stays the same (Copy gives it whole). */
function colorDiff(code) {
  const lines = code.textContent.split("\n");
  code.replaceChildren(
    ...lines.map((line, i) => {
      const cls = DIFF_LINE.find(([re]) => re.test(line))?.[1];
      const text = i < lines.length - 1 ? `${line}\n` : line;
      return cls ? el("span", cls, text) : document.createTextNode(text);
    }),
  );
}
/** Copy and, for a command, Run in a terminal (asked first, as from the terminal's menu) on each
 * code block of an answer; added again after each redraw of the markdown. */
function chatCodeTools(box) {
  for (const pre of $$("pre", box)) {
    if (pre.querySelector(".cv-code-tools")) continue;
    const code = () => (pre.querySelector("code") || pre).textContent;
    const lang = (pre.className.match(/lang-([\w-]+)/)?.[1] || "").toLowerCase();
    const codeEl = pre.querySelector("code") || pre;
    if (isDiffBlock(lang, codeEl.textContent)) {
      colorDiff(codeEl);
      pre.classList.add("cv-diff-block");
    }
    const tools = el("div", "cv-code-tools");
    const copy = el("button", "", T("term.copy"));
    copy.type = "button";
    copy.onclick = () => copyText(code(), T("copy.done"));
    tools.append(copy);
    if (SHELL_LANGS.has(lang) && !pre.classList.contains("cv-diff-block")) {
      const run = el("button", "", `▶ ${T("term.run")}`);
      run.type = "button";
      run.onclick = () => runSelection(code());
      tools.append(run);
    }
    pre.append(tools);
  }
}
/* ---- A selection of the chat, back to the Markdown it was drawn from. */
const mdInline = (node) => [...node.childNodes].map(mdNode).join("");
/** `text` between two marks, its outer spaces left outside: `** a**` is not bold. */
function mdMarked(text, mark) {
  const inner = text.trim();
  return inner ? text.replace(inner, () => mark + inner + mark) : text;
}
/** Inline code or a block's fence, longer than any run of backquotes inside. */
function mdFence(text, least) {
  const runs = (text.match(/`+/g) || []).map((r) => r.length);
  let n = least;
  while (least === 1 ? runs.includes(n) : runs.some((r) => r >= n)) n++;
  return "`".repeat(n);
}
function mdCode(node) {
  const text = node.textContent;
  const fence = mdFence(text, 1);
  const pad = /^`|`$/.test(text) ? " " : "";
  return text && fence + pad + text + pad + fence;
}
function mdPre(node) {
  const text = node.textContent.replace(/\n$/, "");
  const fence = mdFence(text, 3);
  return `\n\n${fence}${node.className.match(/lang-([\w-]+)/)?.[1] || ""}\n${text}\n${fence}\n\n`;
}
function mdLink(node) {
  const href = node.getAttribute("href");
  const text = mdInline(node);
  return href && text.trim() ? `[${text}](${href})` : text;
}
function mdList(node) {
  let n = node.start || 1;
  const items = [...node.children].map((li) => {
    const mark = node.tagName === "OL" ? `${n++}. ` : "- ";
    const box = li.classList.contains("task-list-item") ? `[${li.classList.contains("checked") ? "x" : " "}] ` : "";
    const body = mdTidy(mdInline(li))
      .replace(/\n{2,}(?=(?:- |\d+\. ))/g, "\n")
      .replace(/\n(?=[^\n])/g, `\n${" ".repeat(mark.length)}`);
    return mark + box + body;
  });
  // Inside an item, its list follows its text with no blank line.
  const gap = node.parentElement?.tagName === "LI" ? "\n" : "\n\n";
  return gap + items.join("\n") + gap;
}
function mdTable(node) {
  const rows = [...node.querySelectorAll("tr")].map((tr) =>
    [...tr.children].map((td) => mdTidy(mdInline(td)).replace(/\n+/g, " ").replace(/\|/g, "\\|")),
  );
  if (!rows.length) return "";
  const line = (cells) => `| ${cells.join(" | ")} |`;
  return `\n\n${[line(rows[0]), line(rows[0].map(() => "---")), ...rows.slice(1).map(line)].join("\n")}\n\n`;
}
const mdQuote = (node) => `\n\n${mdTidy(mdInline(node)).replace(/^/gm, "> ").replace(/^> $/gm, ">")}\n\n`;
const mdHeading = (node) => `\n\n${"#".repeat(+node.tagName[1])} ${mdInline(node).trim()}\n\n`;
const MD_TAGS = {
  STRONG: (n) => mdMarked(mdInline(n), "**"),
  B: (n) => mdMarked(mdInline(n), "**"),
  EM: (n) => mdMarked(mdInline(n), "*"),
  I: (n) => mdMarked(mdInline(n), "*"),
  DEL: (n) => mdMarked(mdInline(n), "~~"),
  CODE: mdCode,
  PRE: mdPre,
  A: mdLink,
  UL: mdList,
  OL: mdList,
  TABLE: mdTable,
  BLOCKQUOTE: mdQuote,
  BR: () => "\n",
  HR: () => "\n\n---\n\n",
  ...Object.fromEntries(["H1", "H2", "H3", "H4", "H5", "H6"].map((h) => [h, mdHeading])),
};
const MD_BLOCKS = new Set(["P", "DIV", "SECTION", "DETAILS", "SUMMARY"]);
function mdNode(node) {
  // What the user wrote is shown as typed, line breaks included.
  if (node.nodeType === Node.TEXT_NODE) return node.data;
  const draw = MD_TAGS[node.tagName];
  if (draw) return draw(node);
  const text = mdInline(node);
  return MD_BLOCKS.has(node.tagName) ? `\n\n${text}\n\n` : text;
}
const mdTidy = (text) =>
  text
    .replace(/^[ \t]+$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
/** The page's selection as Markdown. Rows or items picked without their table or list get it
 * back; the buttons of code blocks and the folded steps, not selected to the eye, are left out. */
function selectionMarkdown() {
  const sel = window.getSelection();
  const parts = Array.from({ length: sel?.rangeCount || 0 }, (_, i) => {
    const range = sel.getRangeAt(i);
    const root = el("div");
    root.append(range.cloneContents());
    $$(".cv-code-tools, button, svg, [hidden], details:not([open])", root).forEach((x) => x.remove());
    const at = range.commonAncestorContainer;
    const around = (at.nodeType === Node.ELEMENT_NODE ? at : at.parentElement)?.closest(
      "ul, ol, table, li, td, th, pre",
    );
    if (around?.tagName === "PRE") return root.textContent;
    if (!/^(UL|OL|TABLE)$/.test(around?.tagName)) return mdInline(root);
    const wrap = around.cloneNode(false);
    wrap.append(...root.childNodes);
    return mdNode(wrap);
  });
  return mdTidy(parts.join("\n\n"));
}
/** What reads as one thing and the browser cuts in pieces: a web address, an e-mail, a compound word. */
const ONE_PIECE = [
  /(?:https?:\/\/|www\.)[^\s<>"`]*[^\s<>"'`.,;:!?…)\]}»”’*]/gi,
  /[\p{L}\p{N}._%+-]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+/gu,
  /[\p{L}\p{N}_]+(?:-[\p{L}\p{N}_]+)+/gu,
];
/** The piece of `text` around the character at `at`, as [start, end]. */
function pieceAt(text, at) {
  for (const re of ONE_PIECE)
    for (const m of text.matchAll(re)) {
      const end = m.index + m[0].length;
      if (m.index <= at && at < end) return [m.index, end];
    }
  return null;
}
/** A double-click in the thread: all of a code block or of a piece of code, a whole address or e-mail;
 * elsewhere the word, as the browser picked it. */
function chatSelectPiece(target) {
  const sel = window.getSelection();
  const code = target.closest("pre, code");
  if (code) {
    const block = code.closest("pre");
    // Not the block itself: its Copy and Run buttons are in it.
    return sel.selectAllChildren(block?.querySelector("code") || block || code);
  }
  if (!sel.rangeCount) return;
  const { startContainer: node, startOffset } = sel.getRangeAt(0);
  const piece = node.nodeType === Node.TEXT_NODE && pieceAt(node.data, startOffset);
  if (piece) sel.setBaseAndExtent(node, piece[0], node, piece[1]);
}
function chatDoubleClick(log) {
  let from = null;
  log.addEventListener("mousedown", (e) => (from = e));
  log.addEventListener("dblclick", (e) => {
    if (e.button !== 0 || e.target.closest("button, input, textarea, select, summary")) return;
    // Held and dragged, the second click picks word by word: that selection is the user's.
    if (from && Math.hypot(e.clientX - from.clientX, e.clientY - from.clientY) > 4) return;
    chatSelectPiece(e.target);
  });
}
/** Text that may be a command: one line, or picked inside a code block. Sentences are not. */
function mayBeCommand(sel, target) {
  return !!target.closest("pre") || !sel.trim().includes("\n");
}
/** What a selection names, out of the quotes, brackets or full stop around it: { url }, { mail } or
 * { path } (which may not exist); null for any other text. */
function pickedTarget(sel) {
  const text = sel
    .trim()
    .replace(/^[<("'`[]+|[>)"'`\],;.!?:]+$/g, "")
    .replace(/^mailto:/i, "");
  if (!text || text.length > 2000 || text.includes("\n")) return null;
  if (/^https?:\/\/\S+$/i.test(text)) return { url: text };
  if (/^www\.\S+\.\S+$/i.test(text)) return { url: `https://${text}` };
  if (/^[\w.%+-]+@[a-z\d-]+(\.[a-z\d-]+)+$/i.test(text)) return { mail: text };
  // A name with spaces only when it is a full path; else one word with a folder or an extension.
  return /^(~?\/|file:\/\/)/i.test(text) || /^\S*[./]\S*$/.test(text) ? { path: linkPath(text) } : null;
}
/** A slow disk must not keep the menu from opening. */
const PATH_LOOK_MS = 500;
/** The menu's first entries for a selection that is a link, an address or a file there is. `c`: the
 * chat it is in, if any; `cwd`: the folder of the terminal it is in. */
async function pickedEntries(sel, c = null, cwd = "") {
  const target = pickedTarget(sel);
  if (!target) return [];
  if (target.url) return [...linkOpens(target.url), "-"];
  if (target.mail) {
    const write = () => invoke("open_mail", { address: target.mail }).catch((err) => toastError(err));
    return [[T("mail.write"), "", write, "external"], "-"];
  }
  const late = new Promise((done) => setTimeout(done, PATH_LOOK_MS, []));
  return Promise.race([pathEntries(target.path, c, cwd).catch(() => []), late]);
}
async function pathEntries(path, c, cwd) {
  const roots = await openRoots(c);
  const found = await invoke("locate_path", { path, dirs: [cwd, ...roots].filter(Boolean) });
  if (!found) return [];
  if (found.folder) return [[T("reveal.folder"), "", () => openFolder(found.path), "folder"], "-"];
  // As for a link of an answer: a file is opened in the conversation's folders only.
  const inside = roots.some((r) => found.path.startsWith(`${r}/`));
  return [
    inside && [T("files.open"), "", () => chatOpenPath(c, found.path), "file"],
    [T("reveal.file"), "", () => revealPath(found.path), "folder"],
    "-",
  ];
}
/** Right-click on the chat: what the terminal's menu offers for a selection. */
async function chatContextMenu(c, e) {
  const sel = window.getSelection()?.toString() || "";
  if (!sel.trim() || e.target.closest("textarea, input")) return;
  const md = selectionMarkdown();
  const command = mayBeCommand(sel, e.target);
  e.preventDefault();
  e.stopPropagation();
  const picked = await pickedEntries(sel, c);
  showMenu(
    [
      ...picked,
      [T("term.copy"), "", () => copyText(sel, T("copy.done")), "copy"],
      md && [T("chat.copy_md"), "", () => copyText(md, T("chat.copied_md")), "hash"],
      command && [T("term.run"), "", () => runSelection(sel), "play"],
    ],
    null,
    e.clientX,
    e.clientY,
  );
}
/* ---- What every agent's answer is drawn with, whatever its protocol (CHAT_PROTOCOLS). */
/** What the model thought before answering (a summary of it, as the agent gives it): an entry of
 * the steps around it, open or left out as Settings → Chat says. Thoughts in a row are one entry. */
function chatThought(c, delta) {
  const how = state.prefs.chatThinking || "folded";
  if (how === "off" || !delta) return;
  if (!c.thought) {
    chatTextEnd(c);
    // Open while it works: not in the past the agent replays, which nothing would fold again.
    c.thought = chatThoughtBox(c, how === "open" || (how === "active" && !c.acp?.replaying));
    c.thought.passing ??= how === "active";
    c.thought.firstChild.textContent = `💭 ${T("chat.thought_now")}`;
    chatStepsCount(c.steps);
  }
  c.thought.lastChild.textContent += delta;
  chatStickSoon(c);
}
/** A thought grows a word at a time, under no chatAdd: the reader at the end is kept there, once
 * a frame. Without it the latest lines went under the message box. Whether they are at the end is
 * read now: by the frame, the text that came may have put the end out of reach. */
function chatStickSoon(c) {
  if (!c.atEnd || c.sticking) return;
  c.sticking = true;
  requestAnimationFrame(() => {
    c.sticking = false;
    if (c.log.clientHeight) chatStick(c);
  });
}
/** The thought entry at the end of the current steps, in the order things happened: the one
 * before it when nothing came in between, else a new one. */
function chatThoughtBox(c, open) {
  const steps = chatSteps(c);
  const list = steps.querySelector(".cv-steps-list");
  const last = list.lastElementChild;
  if (last?.classList.contains("cv-thought")) {
    last.lastChild.textContent += "\n\n";
    return last;
  }
  const box = el("details", "cv-thought");
  box.open = open;
  if (open) steps.open = true;
  const sum = el("summary", "", `💭 ${T("chat.thought")}`);
  // Toggled here, as a step's: WebKitGTK also closed the list around it.
  sum.onclick = (e) => {
    e.preventDefault();
    e.stopPropagation();
    box.open = !box.open;
  };
  box.append(sum, el("div", "cv-thought-text"));
  box.addEventListener("click", () => (box.passing = false), true);
  return chatAdd(c, list, box);
}
function chatThoughtEnd(c) {
  if (!c.thought) return;
  c.thought.firstChild.textContent = `💭 ${T("chat.thought")}`;
  // Shown while it was written, it folds back; not one clicked, nor one alone in a list kept open.
  const kept = c.steps?.classList.contains("thought-only") && !c.steps.classList.contains("follow");
  if (c.thought.passing && !kept) c.thought.open = false;
  c.thought = null;
}
/** A piece of the answer's text: a new markdown block after steps, else the current one. */
function chatText(c, delta) {
  chatThoughtEnd(c);
  if (!c.text) {
    chatStepsEnd(c);
    c.text = chatMarkdown(c);
    chatAdd(c, chatTurn(c), c.text.box);
    chatTail(c);
  }
  c.text.src += delta;
  chatRender(c, c.text, false);
}
function chatTextEnd(c) {
  if (!c.text) return;
  c.lastAnswer = c.text;
  chatRender(c, c.text, true);
  c.text = null;
}
/** A step of the agent (a tool it uses), known by `id` for its result and its permission. */
function chatToolStep(c, id, label, detail) {
  chatTextEnd(c);
  const step = chatStep(c, "run", label, detail);
  c.tools.set(id, step);
  return step;
}
/** The step `id` is over: `ok` or failed, with what it gave back (cut). */
function chatToolDone(c, id, ok, output) {
  if (chatTaskDone(c, id, ok, output)) return;
  const step = c.tools.get(id);
  if (!step) return;
  if (step.isSubagent && /Async agent launched/i.test(output || "")) {
    // Sent to work in the background: "launched" is no answer, it goes on (agentsSyncChat ends it).
    step.classList.remove("run", "ask");
    step.classList.add("bgrun");
    return agentsSoon();
  }
  if (step.isSubagent) {
    if (output) subagentSetOut(c, step, subagentReport(output));
    for (const child of step.subSteps.querySelectorAll(".cv-step.run")) child.classList.replace("run", "ok");
  } else if (output && !(ok && (EDIT_TOOLS.has(step.tool) || step.hasDiff))) {
    // A change that went through: its diff says it all, "The file was updated" adds nothing.
    let pre = step.querySelector(":scope > pre");
    if (!pre) pre = step.appendChild(el("pre", ""));
    const text = output.length > 4000 ? `${output.slice(0, 4000)}…` : output;
    pre.textContent += pre.textContent ? `\n\n→ ${text}` : `→ ${text}`;
  }
  step.classList.remove("run", "ask");
  step.classList.add(ok ? "ok" : "err");
  const group = step.closest(".cv-steps");
  if (group) chatStepsCount(group);
}
/** Mark any running steps finished and refresh their group headers so none stay "in progress". */
function chatFinishSteps(c) {
  const groups = new Set();
  for (const s of c.col.querySelectorAll(".cv-step.run")) {
    s.classList.replace("run", "ok");
    const g = s.closest(".cv-steps");
    if (g) groups.add(g);
  }
  for (const g of groups) {
    if (g.since && !g.until) g.until = Date.now();
    chatStepsCount(g);
  }
}
/** The answer is over: the box is free again, its steps done; rings when not on screen. */
function chatTurnDone(c, title = "") {
  chatThoughtEnd(c);
  chatTextEnd(c);
  chatFinishSteps(c);
  chatBusy(c, false);
  // Only what was just said: a command answered in a card (/context) adds nothing to the thread.
  if (c.spoke === c.turn) chatTurnWhen(c.turn, Date.now());
  c.spoke = null;
  if (title) c.turn?.setAttribute("title", title);
  const autoSend = c.sendNowPending || !c.manualStop;
  c.sendNowPending = false;
  c.manualStop = false;
  if (autoSend && c.queued?.length && !c.ended) {
    setTimeout(() => chatQueueFlush(c), 0);
    return;
  }
  if (!c.ended) chatMaybeQuestions(c);
  c.doneAt = Date.now();
  void helpersRefresh(c.t.key || c.key, c.t);
  if (inBackground(c.t.key || c.key)) attention(c.t.key || c.key, c.t);
}
function chatStream(c, e) {
  // Claude goes on by itself after its answer (a background task ended): at work again, until its result.
  if (e.type === "message_start" && !c.busy) chatBusy(c, true);
  if (e.type === "content_block_delta" && e.delta.type === "text_delta") chatText(c, e.delta.text);
  else if (e.type === "content_block_delta" && e.delta.type === "thinking_delta") chatThought(c, e.delta.thinking);
  else if (e.type === "content_block_stop") {
    chatThoughtEnd(c);
    chatTextEnd(c);
  }
}
function chatLine(c, line) {
  let ev;
  try {
    ev = JSON.parse(line);
  } catch {
    // odev's own words, when they reach stdout anyway (an option it does not know, say)
    if (line.trim()) chatLog(c, line);
    return;
  }
  c.started = true;
  if (ev?.type === "odev_prompt" && typeof ev.text === "string") return chatOdevPrompt(c, ev.text);
  c.proto.line(c, ev);
}
/** The prompt odev composed (an analysis, a scaffold: its instructions and the file of the task),
 * sent as the first message once the agent's protocol is started (chatStart). */
function chatOdevPrompt(c, text) {
  if (c.odevPrompt !== undefined) return;
  c.odevPrompt = text;
  if (c.protoStarted) chatUser(c, text);
}
/** Claude Code's stream-json: its stream of events, its tools, its permission requests. */
/** The entry of Claude's list for a model's name, short ("opus") or full, with or without its "[1m]". */
function claudeModelOf(models, name) {
  const bare = (x) => String(x || "").replace(/\[[^\]]*\]$/, "");
  const full = (m) => bare(m.resolvedModel || m.value) === bare(name);
  const list = models || [];
  return (
    list.find((m) => m.value === name) || list.find((m) => m.value !== "default" && full(m)) || list.find(full) || null
  );
}
/** The list Claude gave last time, until this one answers: the model asked shows by its name. */
function claudeModelsKnown(c) {
  if (c.agent !== "claude" || otherAiServer(c.t.key || c.key)) return;
  c.opts.model.list = state.prefs.agentChoices?.claude?.models || [];
  c.opts.model.waiting = true;
}
/** Claude's models, from its answer to the handshake: each with the thinking levels it has. */
function claudeModels(c, models) {
  if (!Array.isArray(models) || !models.length) return;
  // Another server with one model: Claude would list Anthropic's names, all for that same one.
  const only = otherAiServer(c.t.key || c.key)?.model;
  if (only) {
    c.claudeModels = [];
    c.opts.model = { ...c.opts.model, current: only, list: [{ value: only, label: only }] };
    return claudeEfforts(c);
  }
  c.claudeModels = models;
  if (!otherAiServer(c.t.key || c.key)) rememberChoices("claude", { models: models.map(claudeChoice) });
  c.opts.model.list = models.map((m) => ({ value: m.value, label: m.displayName || m.value, hint: m.description }));
  c.opts.model.waiting = false;
  c.opts.model.current ||= c.runModel || "default";
  c.opts.model.current = claudeModelOf(models, c.opts.model.current)?.value || c.opts.model.current;
  claudeEfforts(c);
}
function claudeEfforts(c) {
  const { current } = c.opts.model;
  const m = (c.claudeModels || []).find((x) => x.value === current || x.resolvedModel === current);
  c.opts.effort.list = (m?.supportedEffortLevels || []).map((v) => ({ value: v, label: effortName(v) }));
  const offered = (v) => c.opts.effort.list.some((x) => x.value === v);
  if (!offered(c.opts.effort.current)) c.opts.effort.current = offered(c.runEffort) ? c.runEffort : "";
  chatChips(c);
}
/** What New conversation asked for, sent ahead of the first message so that it already applies to
 * it: a plan must not start by changing files. The model is on odev's command line. */
function claudeStartWith(c) {
  if (c.runEffort) {
    const settings = { effortLevel: c.runEffort };
    claudeControl(c, { subtype: "apply_flag_settings", settings }).catch((e) =>
      toast(T("chat.choose_failed", { error: e.message || e })),
    );
  }
  if (c.runMode && c.mode !== "yolo") void chatSetMode(c, c.runMode, false);
}
/** A request of the page's own to Claude, answered by a control_response of the same id. */
function claudeControl(c, request) {
  const id = `ctl-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
  return new Promise((resolve, reject) => {
    (c.claudeAsks ||= new Map()).set(id, (r) => (r.subtype === "error" ? reject(new Error(r.error)) : resolve(r)));
    chatSend(c, { type: "control_request", request_id: id, request }).catch((e) => {
      c.claudeAsks.delete(id);
      reject(e);
    });
  });
}
function claudeAnswer(c, r) {
  if (r.request_id === "init") {
    chatReady(c);
    void modsAttach(c);
    void claudeContextRefresh(c);
    void chatRestoreMode(c, r.response?.current_permission_mode);
    claudeCommands(c, r.response?.commands);
    return claudeModels(c, r.response?.models);
  }
  const done = c.claudeAsks?.get(r.request_id);
  c.claudeAsks?.delete(r.request_id);
  done?.(r);
}
/** A whole message of Claude's: its tools; and the text of a slash command (/context, /cost…),
 * shown in a dismissible popover above the box instead of cluttering the conversation. */
function claudeMessage(c, message) {
  for (const b of message.content || []) {
    if (b.type === "tool_use") chatTool(c, b);
    else if (b.type === "text" && message.model === "<synthetic>" && b.text) claudeOwnText(c, b.text);
  }
}
/** Not the model's words but Claude Code's: figures asked for (/cost), shown apart; else the answer
 * of a command that worked on its own (/code-review) or an error, both part of the conversation. */
function claudeOwnText(c, text) {
  // Said of an interrupted turn: nothing to read.
  if (text === "No response requested.") return;
  if (c.ephemeralCmd) {
    const md = chatMarkdown(c);
    chatDrawMd(md, text);
    chatInfoShow(c, `/${c.ephemeralCmd}`, md.box);
    c.ephemeralCmd = null;
  } else {
    chatTextEnd(c);
    chatText(c, text);
    chatTextEnd(c);
  }
  // A long answer may well speak of a login: only a short message is about this one.
  if (text.length < 300) chatLoginLost(c, text);
}
/** A command that works on its own does so in an agent without a card, whose steps all come at its
 * end. It cannot ask the user: what needed a yes was refused, which is said. */
const FORKED = "forked-command-";
const FORK_REFUSED = /requires? approval|needs? approval/i;
function claudeForked(c, ev) {
  if (ev.type === "assistant") {
    for (const b of ev.message?.content || []) b.type === "tool_use" && chatTool(c, b);
    return;
  }
  for (const b of ev.message?.content || []) {
    if (b.type !== "tool_result") continue;
    chatToolResult(c, b);
    if (b.is_error && FORK_REFUSED.test(JSON.stringify(b.content))) c.forkRefused = true;
  }
}
/** Claude is ready: its conversation, mode, commands and model. */
function claudeInit(c, ev) {
  chatReady(c);
  if (ev.session_id) c.sessionId = ev.session_id;
  chatSyncMode(c, ev.permissionMode);
  claudeCommands(c, [...(ev.slash_commands || []), ...(ev.skills || [])]);
  // The model in use: its name in the list when Claude gave one, else as it says it.
  const inUse = claudeModelOf(c.claudeModels, ev.model);
  const known = (c.claudeModels || []).find((m) => m.value === c.opts.model.current);
  const same = known && (!known.resolvedModel || claudeModelOf([known], ev.model));
  if (!same) c.opts.model.current = inUse?.value || ev.model;
  claudeEfforts(c);
}
function claudeLine(c, ev) {
  if (String(ev.parent_tool_use_id || "").startsWith(FORKED)) return claudeForked(c, ev);
  if (ev.parent_tool_use_id) return claudeSubEvent(c, ev.parent_tool_use_id, ev);
  if (ev.type === "system" && ev.subtype === "init") claudeInit(c, ev);
  else if (ev.type === "system" && String(ev.subtype).startsWith("ui_")) modsEvent(c, ev);
  else if (ev.type === "system" && ev.subtype === "task_started" && !ev.tool_use_id && /^\/\S/.test(ev.description))
    c.command = ev.description.slice(1);
  else if (ev.type === "control_response") claudeAnswer(c, ev.response || {});
  else if (ev.type === "stream_event") chatStream(c, ev.event);
  else if (ev.type === "assistant") claudeMessage(c, ev.message);
  else if (ev.type === "user")
    for (const b of ev.message.content || []) b.type === "tool_result" && chatToolResult(c, b);
  else if (ev.type === "control_request" && ev.request.subtype === "can_use_tool")
    chatPermission(c, ev.request_id, ev.request.tool_name, ev.request.input);
  else if (ev.type === "result") {
    c.ephemeralCmd = null;
    if (c.forkRefused) chatAdd(c, chatTurn(c), el("p", "hint", T("chat.fork_refused", { agent: c.agentName })));
    c.forkRefused = false;
    chatTurnDone(c, T("chat.done", { turns: ev.num_turns, cost: (ev.total_cost_usd || 0).toFixed(3) }));
    void claudeContextRefresh(c);
    if (ev.is_error) chatLoginLost(c, ev.result);
  }
}
/* ---- The agent's login lost (expired, revoked, never made): the chat cannot log in (Claude's
   /login needs its own screen, ACP's authenticate is not let through), a terminal on this
   machine can. Odesk only types the agent's own sign-in command there, in sight. */
const LOGIN_LOST =
  /failed to authenticate|oauth (session|token) (has )?expired|please run \/login|not logged in|log ?in again|invalid api key|authentication required|unauthori[sz]ed/i;
/** Each agent's own sign-in, run on this machine (its login then reaches the sessions). */
const LOGIN_COMMAND = {
  claude: "claude auth login",
  copilot: "copilot login",
  agy: "agy login",
  opencode: "opencode auth login",
};
/** `error` (a text or an Error) says the agent is not logged in: a card offers to sign in again,
 * then to restart; once per chat until it restarts. Said in words: ACP's -32000 is any error. */
function chatLoginLost(c, error) {
  const text = typeof error === "string" ? error : error?.message || "";
  if (!LOGIN_LOST.test(text) || c.loginCard?.isConnected) return false;
  const cmd = LOGIN_COMMAND[c.agent];
  const card = el("div", "cv-login");
  card.append(el("span", "", T(cmd ? "chat.login_lost" : "chat.login_lost_manual", { agent: c.agentName })));
  const row = el("div", "cv-login-actions");
  if (cmd) {
    const login = el("button", "cv-btn primary", T("chat.login_again"));
    login.type = "button";
    login.title = cmd;
    login.onclick = () => {
      openBpTerm(termDir(), cmd);
      login.classList.remove("primary");
      again.classList.add("primary");
    };
    row.append(login);
  }
  const again = el("button", "cv-btn", T("chat.restart"));
  again.type = "button";
  again.onclick = () => relaunch();
  row.append(again);
  card.append(row);
  c.loginCard = chatAdd(c, c.col, card);
  return true;
}
/* ---- Each agent's JSON lines (odev ai --structured, chat.rs filters what the page sends). */
const claudeProto = {
  images: () => true,
  back: true,
  start: (c) => {
    chatSend(c, { type: "control_request", request_id: "init", request: { subtype: "initialize", hooks: null } });
    claudeStartWith(c);
    // Claude leaves its thinking out unless asked: a summary of it, for the chat to show.
    const display = state.prefs.chatThinking === "off" ? "omitted" : "summarized";
    return chatSend(c, {
      type: "control_request",
      request_id: "thinking",
      request: { subtype: "set_max_thinking_tokens", thinking_display: display },
    });
  },
  replay: (c, session) => chatReplay(c, session),
  send: (c, text, images, uuid) =>
    chatSend(c, { type: "user", uuid, message: { role: "user", content: chatContent(text, images) } }),
  line: claudeLine,
  stop: (c) => {
    c.qCancel?.();
    return chatSend(c, {
      type: "control_request",
      request_id: `stop-${Date.now()}`,
      request: { subtype: "interrupt" },
    });
  },
  // chat.rs lets through a model's name and a thinking level, no other setting.
  choose: async (c, kind, value) => {
    if (kind === "model") {
      await claudeControl(c, { subtype: "set_model", model: value });
      c.opts.model.current = value;
      claudeEfforts(c);
    } else await claudeControl(c, { subtype: "apply_flag_settings", settings: { effortLevel: value } });
  },
};

/* ---- Claude Code's mods (plugins that draw): Odesk attaches as Claude's desktop app does, draws
   their panels beside the conversation and their row above the box, and passes on clicks, typing
   and picks. chat_mods.rs says what may reach Claude; a mod's own code (Client) never runs here. */
const MOD_ID = { surface: "desktop", client_id: "odesk" };
const MOD_CELL = 8; // px of one cell of spacing
const MOD_STEPS = { xs: 4, sm: 8, md: 12, lg: 16, xl: 24 };
const MOD_TONES = { accent: "var(--accent)", danger: "var(--danger)", success: "var(--ok)", warning: "var(--warn)" };
/** Claude Code's theme keys (terminal) and design tokens (desktop), in Odesk's colours. */
const MOD_COLORS = {
  text: "var(--fg)",
  inverseText: "var(--bg)",
  inactive: "var(--faint)",
  subtle: "var(--muted)",
  suggestion: "var(--action)",
  remember: "var(--action)",
  success: "var(--ok)",
  error: "var(--danger)",
  warning: "var(--warn)",
  merged: "#a371f7",
  claude: "var(--ai-claude)",
  permission: "var(--action)",
  planMode: "var(--action)",
  autoAccept: "var(--accent-text)",
  promptBorder: "var(--line-strong)",
  bashBorder: "var(--accent)",
  ide: "var(--action)",
  diffAdded: "var(--ok)",
  diffRemoved: "var(--danger)",
  diffAddedDimmed: "var(--ok)",
  diffRemovedDimmed: "var(--danger)",
  diffAddedWord: "var(--ok)",
  diffRemovedWord: "var(--danger)",
  "surface-0": "var(--bg)",
  "surface-1": "var(--surface)",
  "surface-2": "var(--side)",
  "surface-3": "var(--line)",
  "text-primary": "var(--fg)",
  "text-secondary": "var(--muted)",
  "text-muted": "var(--muted)",
  "text-disabled": "var(--faint)",
  "fill-primary": "var(--fg)",
  "on-primary": "var(--bg)",
  border: "var(--line)",
  "border-strong": "var(--line-strong)",
  "border-stronger": "var(--faint)",
  ...Object.fromEntries(
    Object.entries({ ...MOD_TONES, pro: "#a371f7" }).flatMap(([tone, v]) => [
      [`fill-${tone}`, v],
      [`text-${tone}`, v],
      [`border-${tone}`, v],
      [`bg-${tone}`, `color-mix(in srgb, ${v} 14%, var(--bg))`],
      [`on-${tone}`, "#ffffff"],
    ]),
  ),
};
const MOD_RAW_COLOR = /^(#[0-9a-f]{3,8}|(rgb|hsl)a?\([\d\s.,%/-]+\)|transparent)$/i;
const modColor = (v) => MOD_COLORS[v] || (MOD_RAW_COLOR.test(String(v)) ? v : "");
/** Spacing in cells (the site's, or the monospaced one inside a `mono` Box), or a step name. */
const modSpace = (v) =>
  typeof v === "number" ? `calc(var(--md-cell, ${MOD_CELL}px) * ${v})` : MOD_STEPS[v] ? `${MOD_STEPS[v]}px` : "";
/** A width in cells (characters), a height in lines, or a percentage. */
const modSize = (v, unit) => {
  if (typeof v === "number") return unit === 1 ? `calc(var(--md-cell, 1ch) * ${v})` : `${v * unit}em`;
  return /^\d+(\.\d+)?%$/.test(v) ? v : "";
};
const MOD_SIDES = { "": ["Top", "Right", "Bottom", "Left"], X: ["Left", "Right"], Y: ["Top", "Bottom"] };
const MOD_FLEX = ["flexDirection", "flexGrow", "flexShrink", "flexWrap", "alignItems", "alignSelf", "justifyContent"];

/** Spacing (gap, margins, paddings) and size, in cells or as a percentage. */
function modBoxRoom(s, p) {
  for (const k of ["gap", "columnGap", "rowGap"]) if (p[k] != null) s[k] = modSpace(p[k]);
  for (const [k, v] of Object.entries(p)) {
    const m = /^(margin|padding)(X|Y|Top|Bottom|Left|Right)?$/.exec(k);
    if (m) for (const side of MOD_SIDES[m[2] || ""] || [m[2]]) s[`${m[1]}${side}`] = modSpace(v);
  }
  for (const [k, unit] of [
    ["width", 1],
    ["height", 1.4],
    ["minWidth", 1],
    ["minHeight", 1.4],
  ])
    if (p[k] != null) s[k] = modSize(p[k], unit);
}
function modBoxStyle(s, p) {
  for (const k of MOD_FLEX) if (p[k] != null) s[k] = String(p[k]);
  modBoxRoom(s, p);
  if (p.borderStyle && p.borderStyle !== "none") {
    s.border = `1px solid ${modColor(p.borderColor) || "var(--line-strong)"}`;
    s.borderRadius = p.borderStyle === "round" ? "8px" : "2px";
  }
  if (p.backgroundColor) s.background = modColor(p.backgroundColor);
  if (p.overflow === "hidden") s.overflow = "hidden";
  if (p.overflowX === "scroll") s.overflowX = "auto";
  if (p.overflowY === "scroll") s.overflowY = "auto";
  if (p.display === "none") s.display = "none";
  // The monospaced cell: its text, and the sizes and spacing it and its children count in cells.
  if (p.mono) {
    s.fontFamily = "var(--f-mono)";
    s.setProperty("--md-cell", "1ch");
  }
}
const MOD_SIZES = { caption: "0.8em", footnote: "0.88em", heading: "1.15em", title: "1.35em" };
const MOD_WEIGHTS = { regular: "400", medium: "500", semibold: "600", bold: "700" };
const MOD_TEXT = [
  ["color", (s, v) => (s.color = modColor(v))],
  ["backgroundColor", (s, v) => (s.background = modColor(v))],
  ["dimColor", (s) => (s.opacity = "0.65")],
  ["size", (s, v) => (s.fontSize = MOD_SIZES[v] || "")],
  ["bold", (s) => (s.fontWeight = "600")],
  ["weight", (s, v) => (s.fontWeight = MOD_WEIGHTS[v] || "")],
  ["italic", (s) => (s.fontStyle = "italic")],
  ["underline", (s) => (s.textDecoration += " underline")],
  ["strikethrough", (s) => (s.textDecoration += " line-through")],
  ["mono", (s) => (s.fontFamily = "var(--f-mono)")],
  ["tabular", (s) => (s.fontVariantNumeric = "tabular-nums")],
  ["inverse", (s) => ((s.color = "var(--bg)"), (s.background = "var(--fg)"))],
  [
    "maxLines",
    (s, v) => ((s.webkitLineClamp = String(v)), (s.display = "-webkit-box"), (s.webkitBoxOrient = "vertical")),
  ],
  [
    "wrap",
    (s, v) => /^truncate|^clip|^end|^middle/.test(v) && ((s.whiteSpace = "nowrap"), (s.textOverflow = "ellipsis")),
  ],
];
function modTextStyle(s, p) {
  s.textDecoration = "";
  for (const [k, set] of MOD_TEXT) if (p[k] != null && p[k] !== false) set(s, p[k]);
  if (s.whiteSpace === "nowrap" || s.display === "-webkit-box") s.overflow = "hidden";
}

/** A node of a mod's drawing as the page shows it; `at` is the site it is drawn in. */
function modNode(c, n, at) {
  if (typeof n === "string" || typeof n === "number") return document.createTextNode(String(n));
  if (!n || typeof n !== "object") return null;
  const draw = MOD_DRAW[n.type];
  return draw ? draw(c, n, n.props || {}, at) : modKids(c, el("span"), n, at);
}
function modKids(c, box, n, at) {
  for (const k of [n.children].flat(Infinity)) {
    const d = modNode(c, k, at);
    if (d) box.append(d);
  }
  return box;
}
/** What a click, an edit or a pick names: the element's mod, its handle, its key. */
function modEl(n, p) {
  return { plugin: n.press?.plugin, handle: n.press?.handle, ...(p.key != null && { key: String(p.key) }), ...MOD_ID };
}
const modLabel = (c, n, at, box, fallback) =>
  [n.children].flat(Infinity).some((k) => k != null) ? modKids(c, box, n, at) : ((box.textContent = fallback), box);
const MOD_DRAW = {
  engine: () => null,
  Shader: () => null,
  Client: () => null,
  Box: (c, n, p, at) => {
    const box = el("div", "md-box");
    modBoxStyle(box.style, p);
    return modKids(c, box, n, at);
  },
  Text: (c, n, p, at) => {
    const span = el("span", "md-text");
    modTextStyle(span.style, p);
    return modKids(c, span, n, at);
  },
  Button: (c, n, p, at) => modButton(c, n, p, at),

  Link: (c, n, p, at) => {
    const a = modLabel(c, n, at, el("a", "md-link"), p.label || p.href || "");
    a.href = p.href || "#";
    a.title = p.href || "";
    a.onclick = (e) => {
      e.preventDefault();
      if (/^https?:\/\//i.test(p.href || "")) void openUrl(p.href, c.cwd).catch(() => {});
    };
    return a;
  },
  Markdown: (c, n, p, at) => modMarkdown(c, n, p, at),
  Code: (c, n, p) => {
    const pre = el("pre", "md-code");
    pre.append(el("code", "", p.source || ""));
    if (p.wrap === "wrap") pre.style.whiteSpace = "pre-wrap";
    return pre;
  },
  Progress: (c, n, p) => modProgress(p),
  Input: (c, n, p, at) => modInput(c, n, p, at),
  Select: (c, n, p, at) => modSelect(c, n, p, at),
  Svg: (c, n, p) => modPicture(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(p.source || "")}`, p.alt, p),
  Image: (c, n, p) =>
    p.source?.png ? modPicture(`data:image/png;base64,${p.source.png}`, p.alt, p) : el("span", "md-dim", p.alt || ""),
};
/** A mod's button: a label, or children (a card when they hold a box or a picture); its hotkey
 * shown beside the label, pressed from its panel or row (modHotkey). */
function modButton(c, n, p, at) {
  const card = JSON.stringify(n.children || "").match(/"type":"(Box|Image|Svg)"/);
  const cls = `cv-btn md-btn${p.variant === "primary" ? " primary" : ""}${p.plain ? " plain" : ""}${card ? " card" : ""}`;
  const b = modLabel(c, n, at, el("button", cls), p.label || "");
  b.type = "button";
  if (p.dimColor) b.style.opacity = "0.65";
  if (/^[0-9a-z!-/:-@[-`{-~]$/.test(p.hotkey || "")) {
    b.dataset.hotkey = p.hotkey;
    b.append(el("kbd", "md-key", p.hotkey.toUpperCase()));
  }
  if (n.press) b.onclick = () => modCall(c, { subtype: "ui_press", ...modEl(n, p) });
  return b;
}
/** A key typed while a mod's panel or row has the focus presses its button of that hotkey; never
 * while typing in one of its fields. */
function modHotkey(site, e) {
  if (e.ctrlKey || e.metaKey || e.altKey || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)) return;
  const key = e.key.length === 1 ? e.key.toLowerCase() : "";
  const b = key && [...site.querySelectorAll("[data-hotkey]")].findLast((x) => x.dataset.hotkey === key);
  if (!b) return;
  e.preventDefault();
  b.click();
}
/** A click in a panel or the row gives it the keyboard (a WebKit button takes no focus), so its
 * hotkeys answer. */
function modFocusable(site) {
  site.tabIndex = -1;
  site.addEventListener("keydown", (e) => modHotkey(site, e));
  site.addEventListener("pointerdown", (e) => {
    if (!/^(INPUT|TEXTAREA|SELECT|A)$/.test(e.target.tagName))
      requestAnimationFrame(() => site.focus({ preventScroll: true }));
  });
}
function modPicture(src, alt, p) {
  const img = el("img", "md-img");
  img.src = src;
  img.alt = alt || "";
  const w = p.width ?? p.columns;
  const h = p.height ?? p.rows;
  if (w) img.style.width = `${w}ch`;
  if (h) img.style.height = `${h * 1.4}em`;
  return img;
}
function modProgress(p) {
  const box = el("div", "md-progress");
  const head = el("div", "md-progress-head");
  head.append(el("span", "", p.label || ""), el("span", "md-dim", p.valueText || ""));
  const bar = el("div", "md-bar");
  const fill = el("div", "md-fill");
  if (p.value == null) bar.classList.add("busy");
  else fill.style.width = `${Math.max(0, Math.min(1, p.value / (p.max || 1))) * 100}%`;
  if (p.color) fill.style.background = modColor(p.color);
  bar.append(fill);
  box.append(head, bar);
  return box;
}
/** A mod's text, drawn as Claude's answers are; a viewer is kept while its text stays the same
 * (a panel redraws often). Links it asked to answer itself go back to it. */
function modMarkdown(c, n, p, at) {
  const key = `${at.site}:${at.id}:${p.text}`;
  let md = c.mods.md.get(key);
  if (!md) {
    md = chatMarkdown(c);
    chatDrawMd(md, p.text || "");
    md.box.classList.add("md-markdown");
    c.mods.md.set(key, md);
  }
  at.used.add(key);
  md.box.style.opacity = p.dimColor ? "0.65" : "";
  md.press = n.press && { n, p };
  if (!md.hooked) {
    md.hooked = true;
    md.box.addEventListener("click", (e) => modLinkPress(c, md, e), true);
  }
  return md.box;
}
function modLinkPress(c, md, e) {
  const href = e.target.closest("a[href]")?.getAttribute("href");
  const { n, p } = md.press || {};
  if (!href || !n || (p.pressableLinks && !p.pressableLinks.includes(href))) return;
  e.preventDefault();
  e.stopPropagation();
  void modCall(c, { subtype: "ui_press", ...modEl(n, p), href });
}
function modInput(c, n, p, at) {
  const form = el("form", "md-input");
  const field = el(p.rows > 1 ? "textarea" : "input", "md-field");
  if (p.rows > 1) field.rows = p.rows;
  field.placeholder = p.placeholder || "";
  field.value = p.value ?? "";
  field.dataset.modKey = `${n.press?.plugin}:${p.key}`;
  const send = (kind) =>
    modCall(c, {
      subtype: "ui_input",
      ...modEl(n, p),
      kind,
      value: field.value,
      component: at.site,
      instance_id: at.id,
    });
  let timer = 0;
  field.oninput = () => {
    clearTimeout(timer);
    timer = setTimeout(() => send("change"), 400);
  };
  field.onkeydown = (e) => e.key === "Enter" && !e.shiftKey && (e.preventDefault(), form.requestSubmit());
  form.onsubmit = (e) => {
    e.preventDefault();
    clearTimeout(timer);
    void send("submit");
  };
  const go = el("button", "cv-btn", p.submitLabel || T("mods.send"));
  go.type = "submit";
  if (p.label) form.append(el("label", "md-label", p.label));
  form.append(field, go);
  return form;
}
function modSelect(c, n, p, at) {
  const box = el("label", "md-pick");
  const pick = el("select", "md-select");
  for (const o of p.options || []) {
    const opt = el("option", "", o.label ?? o.value);
    opt.value = o.value;
    pick.append(opt);
  }
  pick.value = p.value ?? "";
  pick.dataset.modKey = `${n.press?.plugin}:${p.key}`;
  pick.onchange = () =>
    modCall(c, { subtype: "ui_select", ...modEl(n, p), value: pick.value, component: at.site, instance_id: at.id });
  if (p.label) box.append(el("span", "md-label", p.label));
  box.append(pick);
  return box;
}
/** A request to Claude about its mods; a refusal is said, the drawing stays as it was. */
function modCall(c, request) {
  return claudeControl(c, request)
    .then((r) => r.response)
    .catch((e) => (toast(T("mods.failed", { error: e.message }), true), null));
}

/** The field being typed in survives a redraw: same value, same caret. */
function modKeep(box) {
  const f = document.activeElement;
  if (!f?.dataset?.modKey || !box.contains(f)) return null;
  return { key: f.dataset.modKey, value: f.value, start: f.selectionStart, end: f.selectionEnd };
}
function modRestore(box, kept) {
  const f = kept && [...box.querySelectorAll("[data-mod-key]")].find((x) => x.dataset.modKey === kept.key);
  if (!f) return;
  if (f.tagName !== "SELECT") {
    f.value = kept.value;
    f.setSelectionRange?.(kept.start, kept.end);
  }
  f.focus();
}
/** One cell, in px: the monospaced grid a mod counts `bodyColumns` in, as wide as a digit of the
 * site's face at least, so a row sized in cells fits in a `mono` Box and out of one. What a mod
 * draws in characters belongs in a `mono` Box: the proportional face has no grid. */
function modCellWidth(box) {
  const probes = ["", "var(--f-mono)"].map((face) => {
    const span = el("span", "md-text", "0000000000");
    span.style.cssText = "position:absolute;visibility:hidden;white-space:pre";
    span.style.fontFamily = face;
    return span;
  });
  box.append(...probes);
  const width = Math.max(...probes.map((x) => x.getBoundingClientRect().width)) / 10;
  probes.forEach((x) => x.remove());
  return width || MOD_CELL;
}
/** The room `box` gives, in cells and lines, as Claude's mods read it to fit their drawing. */
function modRoom(box) {
  const cs = getComputedStyle(box);
  const inner = box.clientWidth - parseFloat(cs.paddingLeft || 0) - parseFloat(cs.paddingRight || 0);
  const clamp = (n, low) => Math.min(2000, Math.max(low, Math.floor(n) || low));
  const cell = modCellWidth(box);
  // A Box's width in cells is drawn in the same cells the mod counted.
  box.style.setProperty("--md-cell", `${cell}px`);
  return { columns: clamp(inner / cell, 20), rows: clamp((box.clientHeight || 400) / 20, 1) };
}
/** What Claude's desktop app tells a mod of the site it draws in (chat_mods.rs `site_prop`). */
function modSiteProps(c, site, id, room) {
  const m = c.mods;
  const box = site === "Pane" ? m.body : m.band;
  const common = { bodyColumns: room.columns, isFocused: box.contains(document.activeElement), view: {} };
  if (site !== "Pane") {
    const band = { maxRows: 8, isWorking: !!c.busy, hasSurvey: false, isCollapsed: false };
    return { ...common, ...band, scroll: { offset: 0, bodyRows: 8 } };
  }
  const title = String(m.panes.find((p) => p.id === id)?.title || id).slice(0, 256);
  return { ...common, title, placement: "dock", scroll: { offset: 0, bodyRows: room.rows } };
}
/** Asks Claude to draw one site and shows the answer in `box`; one request per site at a time,
 * a change during it draws again once it is in. */
async function modDraw(c, site, id, box) {
  const m = c.mods;
  const k = `${site}:${id}`;
  if (m.busy.has(k)) return void m.again.add(k);
  m.busy.add(k);
  const at = { site, id, used: new Set() };
  const room = modRoom(site === "Pane" ? m.body : m.band);
  if (site === "Pane") m.columns = room.columns;
  const r = await modCall(c, {
    subtype: "ui_render",
    component: site,
    instance_id: id,
    props: modSiteProps(c, site, id, room),
    viewport: { ...room, isFullscreen: true },
    ...MOD_ID,
  });
  m.busy.delete(k);
  if (r) modPut(c, box, r.tree, at);
  for (const key of m.md.keys()) if (key.startsWith(`${k}:`) && !at.used.has(key)) m.md.delete(key);
  if (m.again.delete(k)) void modDraw(c, site, id, box);
}
function modPut(c, box, tree, at) {
  const kept = modKeep(box);
  const node = modNode(c, tree, at);
  box.replaceChildren(...(node ? [node] : []));
  box.hidden = !node && box === c.mods.band;
  modRestore(box, kept);
}

/** The panels' frame (tabs over the shown one) and the row above the box, empty until a mod
 * opens one. */
function modsFrame(c) {
  const m = { panes: [], shown: null, attached: false, busy: new Set(), again: new Set(), md: new Map() };
  applyModsWidth();
  m.side = el("aside", "cv-mods");
  m.side.setAttribute("aria-label", T("mods.panels"));
  m.side.hidden = true;
  m.tabs = el("div", "cv-mods-tabs");
  m.body = el("div", "cv-mods-body");
  m.side.append(modGrip(), m.tabs, m.body);
  m.band = el("div", "cv-mods-band");
  m.band.hidden = true;
  modFocusable(m.body);
  modFocusable(m.band);
  // A wider or narrower panel: its mod lays its drawing out again for the new room.
  new ResizeObserver(() => {
    clearTimeout(m.resizeTimer);
    m.resizeTimer = setTimeout(() => m.attached && modRoom(m.body).columns !== m.columns && modsDrawPane(c), 200);
  }).observe(m.side);
  m.status = new Map();
  m.statusRow = el("div", "cv-mods-status");
  m.statusRow.hidden = true;
  c.mods = m;
}
/** The panels' width: dragged from their left edge (arrows too), kept for every conversation;
 * a double click gives back the default. */
const MODS_MIN = 260;
function applyModsWidth() {
  const w = state.prefs.modsWidth;
  if (w) document.documentElement.style.setProperty("--mods-w", `${Math.max(MODS_MIN, w)}px`);
  else document.documentElement.style.removeProperty("--mods-w");
}
function modGrip() {
  const grip = el("div", "resizer cv-mods-grip");
  grip.setAttribute("role", "separator");
  grip.setAttribute("aria-orientation", "vertical");
  grip.tabIndex = 0;
  grip.title = T("mods.resize_tip");
  grip.setAttribute("aria-label", T("mods.resize"));
  const set = (w) => {
    state.prefs.modsWidth = Math.round(Math.max(MODS_MIN, Math.min(w, innerWidth * 0.75)));
    applyModsWidth();
  };
  grip.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    grip.setPointerCapture(e.pointerId);
    document.body.classList.add("resizing");
    const right = grip.parentElement.getBoundingClientRect().right;
    const move = perFrame((ev) => set(right - ev.clientX));
    grip.addEventListener("pointermove", move);
    grip.addEventListener(
      "pointerup",
      () => {
        grip.removeEventListener("pointermove", move);
        document.body.classList.remove("resizing");
        requestAnimationFrame(() => savePrefs());
      },
      { once: true },
    );
  });
  grip.ondblclick = () => (delete state.prefs.modsWidth, applyModsWidth(), savePrefs());
  grip.onkeydown = (e) => {
    const step = e.key === "ArrowLeft" ? 20 : e.key === "ArrowRight" ? -20 : 0;
    if (!step) return;
    set(grip.parentElement.offsetWidth + step);
    savePrefs();
  };
  return grip;
}
function modsTabs(c) {
  const m = c.mods;
  m.side.hidden = !m.attached || !m.panes.length;
  m.tabs.replaceChildren(...m.panes.map((p) => modTab(c, p)));
}
function modTab(c, p) {
  const tab = el("div", `cv-mods-tab${p.id === c.mods.shown ? " on" : ""}`);
  const name = el("button", "cv-mods-name", p.title || p.id);
  name.type = "button";
  name.title = T("mods.from", { plugin: p.plugin || "" });
  name.onclick = () => modsShow(c, p.id);
  const close = el("button", "cv-mods-x", "×");
  close.type = "button";
  close.title = T("mods.close");
  close.setAttribute("aria-label", T("mods.close"));
  close.onclick = () => modCall(c, { subtype: "ui_close", id: p.id });
  tab.append(name, close);
  return tab;
}
function modsShow(c, id) {
  c.mods.shown = id;
  modsTabs(c);
  modsDrawPane(c);
  void modCall(c, { subtype: "ui_pane_show", id });
}
function modsDrawPane(c) {
  const { shown, body } = c.mods;
  if (shown) void modDraw(c, "Pane", shown, body);
  else body.replaceChildren();
}
const modsDrawBand = (c) => modDraw(c, "AbovePrompt", "band", c.mods.band);
/** The panels the mods hold open, as Claude pushes or answers them. */
function modsPanes(c, roster) {
  const m = c.mods;
  m.panes = Array.isArray(roster.panes) ? roster.panes : [];
  const keep = m.panes.some((p) => p.id === m.shown);
  m.shown = roster.shown_id || (keep ? m.shown : m.panes[0]?.id) || null;
  modsTabs(c);
  if (m.attached) modsDrawPane(c);
}
/** A mod's state changed: what it draws on screen is asked again. */
function modsInvalidate(c, ev) {
  const m = c.mods;
  if (!m.attached) return;
  const list = Array.isArray(ev.instances) ? ev.instances : null;
  const hit = (site, id) =>
    !list ||
    list.some((i) => (i.surface || "desktop") === "desktop" && i.component === site && (!id || i.instance_id === id));
  if (m.shown && hit("Pane", m.shown)) modsDrawPane(c);
  if (hit("AbovePrompt")) void modsDrawBand(c);
}
/** One line per mod under the row above the box (a mod's `status`); an empty text clears it. */
function modsStatus(c, ev) {
  const m = c.mods;
  if (ev.text) m.status.set(ev.plugin, String(ev.text));
  else m.status.delete(ev.plugin);
  m.statusRow.replaceChildren(...[...m.status.values()].map((t) => el("span", "", t)));
  m.statusRow.hidden = !m.status.size;
}
const modSays = (ev) => ev.text && toast(ev.plugin ? `${ev.plugin} · ${ev.text}` : String(ev.text));
const MOD_EVENTS = {
  ui_panes: modsPanes,
  ui_invalidate: modsInvalidate,
  ui_status: modsStatus,
  ui_toast: (c, ev) => modSays(ev),
  ui_notify: (c, ev) => modSays(ev),
};
function modsEvent(c, ev) {
  if (c.mods) MOD_EVENTS[ev.subtype]?.(c, ev);
}
/** Claude has stopped: its mods' panels and rows, which no longer answer, go with it. */
function modsGone(c) {
  const m = c.mods;
  if (!m) return;
  m.attached = false;
  m.side.hidden = m.band.hidden = m.statusRow.hidden = true;
}
/** Once Claude is up: Odesk says it draws, reads the panels already open, draws them. A Claude
 * Code without mods refuses the attach: nothing is shown. */
async function modsAttach(c) {
  const m = c.mods;
  if (!m || m.attached) return;
  try {
    await claudeControl(c, {
      subtype: "ui_attach",
      viewport: { ...modRoom(m.body), isFullscreen: true },
      draws: ["Input", "Select"],
      ...MOD_ID,
    });
  } catch {
    return;
  }
  m.attached = true;
  const roster = await claudeControl(c, { subtype: "ui_panes", client_id: MOD_ID.client_id }).catch(() => null);
  if (roster?.response) modsPanes(c, roster.response);
  else modsTabs(c);
  void modsDrawBand(c);
}

/** The Agent Client Protocol (Copilot, OpenCode): JSON-RPC. Odesk offers the agent no file nor
 * terminal of its own: the agent works with its tools, in its sandbox; Odesk shows and asks. */
function acpRequest(c, method, params) {
  const id = c.acp.next++;
  return new Promise((resolve, reject) => {
    c.acp.pending.set(id, (msg) => (msg.error ? reject(new Error(msg.error.message || "error")) : resolve(msg.result)));
    chatSend(c, { jsonrpc: "2.0", id, method, params }).catch((e) => {
      c.acp.pending.delete(id);
      reject(e);
    });
  });
}
const acpReply = (c, id, body) => chatSend(c, { jsonrpc: "2.0", id, ...body });
async function acpStart(c, run) {
  c.acp = { next: 1, pending: new Map(), sessionId: null, queue: [], caps: {}, asks: new Map() };
  try {
    const init = await acpRequest(c, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false },
    });
    c.acp.caps = init?.agentCapabilities || {};
    // Where odev put the agent, which may not be the conversation's folder (its playground…).
    const cwd = (await call("chat_cwd", { id: c.id }).catch(() => null)) || c.cwd;
    let session;
    if (run.session && c.acp.caps.loadSession) {
      // The agent replays the conversation as updates before it answers.
      chatBootDetail(c, T("chat.boot_loading_history"));
      c.acp.replaying = true;
      session = await acpRequest(c, "session/load", { sessionId: run.session.id, cwd, mcpServers: [] });
      c.acp.replaying = false;
      c.acp.sessionId = run.session.id;
      chatTextEnd(c);
      c.turn = c.steps = c.text = null;
      chatAdd(c, c.col, el("div", "cv-resumed", T("chat.resumed")));
      chatToEnd(c);
    } else {
      chatBootDetail(c, T("chat.boot_opening_session", { agent: c.agentName }));
      session = await acpRequest(c, "session/new", { cwd, mcpServers: [] });
      c.acp.sessionId = session.sessionId;
    }
    acpOptions(c, session?.configOptions, session?.models, session?.modes);
    if (!run.session) rememberDefaultModel(c);
    // The model asked in New conversation: ACP agents take it from the app, not at their start.
    const asked = c.runModel && c.opts.model.list.find((x) => x.value === c.runModel || x.label === c.runModel);
    if (asked && asked.value !== c.opts.model.current) await chatChoose(c, "model", asked.value);
    await acpStartWith(c);
    chatReady(c);
  } catch (e) {
    c.acp.replaying = false;
    chatStartGone(c);
    chatBusy(c, false);
    if (!c.ended && !chatLoginLost(c, e))
      chatAdd(c, c.col, el("div", "cv-err", T("chat.acp_failed", { agent: c.agentName, error: e.message || e })));
    return;
  }
  for (const send of c.acp.queue.splice(0)) send();
}
/** The thinking level and the mode asked in New conversation, among those the agent has. */
async function acpStartWith(c) {
  const { runEffort: effort, runMode: mode } = c;
  if (effort && effort !== c.opts.effort.current && c.opts.effort.list.some((x) => x.value === effort))
    await chatChoose(c, "effort", effort);
  if (mode && mode !== c.mode && !c.autoMode && chatModeList(c).some((m) => m.value === mode))
    await chatSetMode(c, mode, false);
}
/** The session's model, thinking level and modes, from config options or session.modes. */
function acpOptions(c, options, models, modes) {
  const opt = (cat) => (options || []).find((o) => o.category === cat && Array.isArray(o.options));
  const seen = new Set();
  const list = (o) =>
    o.options
      .filter((x) => !seen.has(`${o.id}:${x.value}`) && seen.add(`${o.id}:${x.value}`))
      .map((x) => ({ value: x.value, label: x.name || x.value, hint: x.description || "" }));
  const model = opt("model");
  const effort = opt("thought_level");
  const modeOpt = opt("mode");
  c.acp.optionIds = { model: model?.id, effort: effort?.id };
  if (model) c.opts.model = { current: model.currentValue, list: list(model) };
  else if (models?.currentModelId) c.opts.model.current = models.currentModelId;
  c.opts.effort = effort
    ? { current: effort.currentValue, list: list(effort).map((x) => ({ ...x, label: effortName(x.value) })) }
    : { current: "", list: [] };
  if (modeOpt) {
    c.acp.modeConfigId = modeOpt.id;
    c.acp.modes = list(modeOpt);
    if (!c.autoMode && modeOpt.currentValue) c.mode = modeOpt.currentValue;
  } else if (Array.isArray(modes?.availableModes) && modes.availableModes.length) {
    c.acp.modeConfigId = null;
    c.acp.modes = modes.availableModes.map((m) => ({ value: m.id, label: m.name || m.id, hint: m.description || "" }));
    if (!c.autoMode && modes.currentModeId) c.mode = modes.currentModeId;
  }
  const efforts = c.opts.effort.list.map((x) => x.value);
  rememberChoices(c.agent, { models: c.opts.model.list, efforts, modes: c.acp.modes || [] });
  chatChips(c);
}
async function acpChoose(c, kind, value) {
  const configId = c.acp?.optionIds?.[kind];
  if (!configId || !c.acp.sessionId) throw new Error(T("chat.not_ready"));
  const r = await acpRequest(c, "session/set_config_option", { sessionId: c.acp.sessionId, configId, value });
  if (r?.configOptions) acpOptions(c, r.configOptions);
}
function acpSend(c, text, images) {
  const go = () =>
    acpRequest(c, "session/prompt", {
      sessionId: c.acp.sessionId,
      prompt: [
        ...(text ? [{ type: "text", text }] : []),
        ...images.map((img) => ({ type: "image", mimeType: img.type, data: img.data })),
      ],
    })
      .then((r) => {
        c.ephemeralCmd = null;
        chatTurnDone(c, r?.stopReason === "cancelled" ? T("chat.stopped") : "");
      })
      .catch((e) => {
        c.ephemeralCmd = null;
        chatTurnDone(c);
        if (!c.ended && !chatLoginLost(c, e)) chatAdd(c, c.col, el("div", "cv-err", String(e.message || e)));
      });
  if (c.acp.sessionId) return go();
  c.acp.queue.push(go);
}
/** A step's text in ACP: its title, else its kind; its input as detail. */
function acpTool(c, call) {
  if (c.tools.has(call.toolCallId)) return c.tools.get(call.toolCallId);
  const name = call.title || call.kind || "…";
  if (isSubagentTool(name, call.rawInput)) return subagentStep(c, "run", call.toolCallId, name, call.rawInput);
  const where = (call.locations || []).map((l) => l.path).join("\n");
  const detail = call.rawInput ? JSON.stringify(call.rawInput, null, 2) : where;
  return chatToolStep(c, call.toolCallId, name, detail);
}
const acpDiffs = (content) =>
  (Array.isArray(content) ? content : [content]).filter((b) => b?.type === "diff" && (b.oldText || b.newText));
const acpText = (content) =>
  (Array.isArray(content) ? content : [content])
    .filter((b) => b?.type !== "diff")
    .map((b) => b?.content?.text ?? b?.text ?? "")
    .filter(Boolean)
    .join("\n");
/** Render ACP diff blocks (`{ type: "diff", path, oldText, newText }`) with the same red/green diff view as Claude. */
function acpApplyDiffs(step, diffs) {
  if (!diffs.length || step.isSubagent) return;
  const edits = diffs.map((d) => [d.oldText || "", d.newText || ""]);
  const box = el("div", "cv-diff");
  for (const d of diffs) {
    box.append(el("div", "cv-diff-file", d.path || ""));
    const hunk = el("div", "cv-diff-hunk");
    for (const line of textLines(d.oldText || "")) hunk.append(el("div", "del", `− ${line}`));
    for (const line of textLines(d.newText || "")) hunk.append(el("div", "add", `+ ${line}`));
    box.append(hunk);
  }
  step.querySelector(":scope > .cv-diff")?.remove();
  step.querySelector(":scope > pre")?.remove();
  step.append(box);
  step.hasDiff = true;
  const name = baseName(diffs[0].path || "");
  if (name) {
    const label = diffs[0].oldText ? T("chat.step_edit", { file: name }) : T("chat.step_write", { file: name });
    step.querySelector(":scope > summary").textContent = `${label} · ${stepCount(edits)}`;
  }
  if (box.querySelectorAll(".cv-diff-hunk > div").length <= DIFF_OPEN_MAX) step.open = true;
}
/** Live ACP task checklist (`sessionUpdate: "plan"`), updated in place inside the current turn. */
function acpPlan(c, entries) {
  if (!Array.isArray(entries) || !entries.length) return;
  if (!c.plan?.isConnected) {
    const box = el("details", "cv-plan");
    box.open = true;
    box.append(el("summary", ""), el("ul", "cv-plan-list"));
    c.plan = chatAdd(c, chatTurn(c), box);
    chatTail(c);
  }
  const done = entries.filter((e) => e.status === "completed").length;
  c.progress = `${done}/${entries.length}`;
  c.plan
    .querySelector("summary")
    .replaceChildren(icon("tasks"), ` ${T("chat.plan_head", { done, total: entries.length })}`);
  c.plan
    .querySelector(".cv-plan-list")
    .replaceChildren(...entries.map((e) => el("li", `cv-plan-item ${e.status || "pending"}`, e.content || "")));
}
/** The questions of a step, for the card at the end of the turn. Not those of an earlier turn, whose
 * step the agent updates once more, nor those its card already answered, sent again. */
function acpQuestions(c, step, asked) {
  if (c.acp?.replaying || !Array.isArray(asked) || !asked.length || !c.turn?.contains(step)) return;
  const questions = normalizeQuestions(asked);
  if (!c.qDone?.has(chatQuestionKey(questions))) c.pendingQuestions = questions;
}
/** Apply live updates to an existing or newly arrived ACP tool call (title, input, diffs, status). */
function acpToolApply(c, u) {
  const step = acpTool(c, u);
  acpQuestions(c, step, u.rawInput?.questions);
  const title = u.title === "ask_question" ? T("chat.step_question") : u.title;
  if (title && !step.isSubagent && !step.hasDiff) step.querySelector(":scope > summary").textContent = title;
  if (u.rawInput && !step.isSubagent && !step.hasDiff && !step.querySelector(":scope > pre")) {
    step.append(el("pre", "", JSON.stringify(u.rawInput, null, 2)));
  }
  const diffs = acpDiffs(u.content);
  if (diffs.length) acpApplyDiffs(step, diffs);
  if (u.status === "completed" || u.status === "failed") {
    chatToolDone(c, u.toolCallId, u.status === "completed", acpText(u.content));
  }
}
/** A piece of a past message of the user, replayed by session/load: its text or a picture. False for
 * anything else. */
function acpPastUser(c, content) {
  const picture = content.type === "image" && content.data && CHAT_IMAGE_TYPES.includes(content.mimeType);
  if (!picture && content.type !== "text") return false;
  chatTextEnd(c);
  if (!c.acp.me) {
    c.turn = c.steps = c.text = null;
    c.acp.me = chatAdd(c, c.col, el("div", "cv-me", ""));
    c.acp.meText = "";
    c.acp.mePics = [];
  }
  if (picture) c.acp.mePics.push(`data:${content.mimeType};base64,${content.data}`);
  else c.acp.meText += content.text;
  c.acp.me.replaceChildren(...chatMeText(c, c.acp.meText));
  chatMePics(c.acp.me, c.acp.mePics);
  chatCopyButton(c.acp.me, c.acp.meText);
  return true;
}
function acpUpdate(c, u) {
  const kind = u.sessionUpdate;
  if (kind === "available_commands_update" && Array.isArray(u.availableCommands)) {
    c.agentCmds = u.availableCommands.map((x) => ({
      name: x.name,
      desc: x.description || "",
      hint: x.input?.hint || "",
    }));
    return;
  }
  if (kind === "plan") return acpPlan(c, u.entries);
  if (kind === "current_mode_update" && u.currentModeId) {
    c.mode = u.currentModeId;
    c.autoMode = ACP_YOLO_MODES.has(String(u.currentModeId).toLowerCase());
    return chatAutoChip(c);
  }
  if (kind === "usage_update" && u.size) {
    c.acpUsage = { used: u.used || 0, size: u.size, cost: u.cost };
    if (state.current && chats.get(state.current.key) === c) refreshQuota();
    return;
  }
  if (kind === "agent_thought_chunk") return chatThought(c, u.content?.text);
  chatThoughtEnd(c);
  if (kind === "agent_message_chunk" && u.content?.type === "text") {
    if (c.ephemeralCmd) {
      c.ephemeralBuf = (c.ephemeralBuf || "") + u.content.text;
      if (!c.ephemeralMd) {
        c.ephemeralMd = chatMarkdown(c);
        chatInfoShow(c, `/${c.ephemeralCmd}`, c.ephemeralMd.box);
      }
      chatDrawMd(c.ephemeralMd, c.ephemeralBuf);
      return;
    }
    chatText(c, u.content.text);
  } else if (kind === "user_message_chunk" && c.acp.replaying && acpPastUser(c, u.content || {})) {
    return;
  } else if (kind === "tool_call" || kind === "tool_call_update") {
    acpToolApply(c, u);
  } else if (kind === "config_option_update") {
    acpOptions(c, u.configOptions);
  }
  c.acp.me = null;
}
const ACP_KIND = {
  allow_once: "chat.allow",
  allow_always: "chat.allow_always",
  reject_once: "chat.deny",
  reject_always: "chat.deny_always",
};
function acpPermission(c, id, params) {
  const step = acpTool(c, params.toolCall || { toolCallId: `ask-${id}` });
  const options = params.options || [];
  const allowOpt = options.find((o) => o.kind === "allow_once") || options.find((o) => o.kind === "allow_always");
  const pickOption = (optionId) => {
    c.acp.asks.delete(id);
    const kind = options.find((o) => o.optionId === optionId)?.kind || "";
    if (kind.startsWith("reject")) step.classList.add("no");
    acpReply(c, id, { result: { outcome: { outcome: "selected", optionId } } });
  };
  if (c.autoMode && state.yoloOk && allowOpt) return pickOption(allowOpt.optionId);
  step.querySelector("summary").dataset.ask = T("chat.waiting_short");
  c.acp.asks.set(id, step);
  const choices = options.map((o) => [
    ACP_KIND[o.kind] ? T(ACP_KIND[o.kind]) : o.name,
    o.optionId,
    o.kind === "allow_once",
    "",
    o.kind === "reject_once",
  ]);
  if (state.yoloOk && allowOpt) choices.push([T("chat.auto_btn"), "__auto__", false, T("chat.auto_btn_tip")]);
  const rawTitle = (params.toolCall?.title || c.agentName).replace(/\s+/g, " ").trim();
  const title = T("chat.approve_tool", { tool: rawTitle });
  if (allowOpt) {
    const autoAllow = () => {
      pickOption(allowOpt.optionId);
      chatAnswered(c, step);
    };
    step.autoAllow = autoAllow;
    (c.toolAsks ||= new Set()).add(autoAllow);
  }
  stepButtons(c, step, title, step.querySelector("pre")?.textContent || "", choices, (value) => {
    if (value === "__auto__" && allowOpt) {
      pickOption(allowOpt.optionId);
      void chatSetAuto(c, true);
    } else pickOption(value);
  });
}
function acpLine(c, msg) {
  if (msg.method === undefined && msg.id !== undefined) {
    const done = c.acp.pending.get(msg.id);
    c.acp.pending.delete(msg.id);
    return done?.(msg);
  }
  if (msg.method === "session/update") return acpUpdate(c, msg.params?.update || {});
  if (msg.method === "session/request_permission" && msg.id !== undefined) return acpPermission(c, msg.id, msg.params);
  // Files, terminals: not offered (initialize), refused if asked all the same.
  if (msg.id !== undefined) acpReply(c, msg.id, { error: { code: -32601, message: "Not offered by Odesk" } });
}
function acpStop(c) {
  // Questions still open are answered "cancelled", as the protocol wants.
  for (const [id, step] of c.acp.asks) {
    acpReply(c, id, { result: { outcome: { outcome: "cancelled" } } });
    chatAnswered(c, step);
  }
  c.acp.asks.clear();
  return chatSend(c, { jsonrpc: "2.0", method: "session/cancel", params: { sessionId: c.acp.sessionId } });
}
const acpProto = {
  images: (c) => !!c.acp?.caps?.promptCapabilities?.image,
  start: acpStart,
  send: acpSend,
  line: acpLine,
  stop: acpStop,
  choose: acpChoose,
};

const CHAT_PROTOCOLS = { claude: claudeProto, acp: acpProto };
/** The protocol of an agent of Odesk's (chat.rs: protocol_of, from the same --cli). */
const chatProtocolOf = (agent) => (["copilot", "opencode", "agy"].includes(agent) ? "acp" : "claude");
/** odev's messages (stderr): kept, folded, under "Details of the start". */
function chatLog(c, text) {
  if (!c.logBox) {
    c.logBox = el("details", "cv-odev");
    c.logBox.append(el("summary", "", T("chat.odev_log")), el("pre", ""));
    c.col.prepend(c.logBox);
  }
  const clean = text.replace(/\x1b\[[0-9;]*m/g, ""); // eslint-disable-line no-control-regex
  c.logBox.querySelector("pre").textContent += `${clean}\n`;
  // Show odev's live progress line (PostgreSQL, sandbox, skills…) inside the boot card while starting.
  const line = clean.replace(/^\[[i+*!-]\]\s*/i, "").trim();
  if (c.boot && line && !/^[-\\|/\u2800-\u28ff]+$/.test(line)) chatBootDetail(c, line);
}
/** Who answers in `c`, and the model asked at the start (New conversation), until the agent
 * says the one it uses. */
function chatSetup(c, key, run) {
  const agent = agentOf(key) || run.draft?.cli || "claude";
  c.agentName = AGENT_LABEL[agent] || agent;
  c.agent = agent;
  // Drawn again now that the agent is known: it names Claude's server when not Anthropic's.
  c.note.replaceWith((c.note = chatNote(c)));
  c.proto = CHAT_PROTOCOLS[chatProtocolOf(agent)];
  c.runModel = run.draft?.model || "";
  c.runEffort = run.draft?.effort || "";
  c.runMode = run.draft?.mode || "";
  c.taskMode = !!run.draft?.odevArgs;
  c.opts.model.current = c.runModel;
  claudeModelsKnown(c);
  c.autoMode = !!(state.yoloOk && run.draft?.yolo);
  c.mode = c.autoMode ? (c.proto === claudeProto ? "yolo" : "auto") : "default";
  chatChips(c);
  return agent;
}
/** The chat at once, its history drawn, while the folders are checked and the agent starts:
 * rather than a terminal, which looked like nothing was happening. */
function chatEarly(key, t, cur, cwd) {
  const old = chats.get(key) || t.unsent;
  t.unsent = null;
  old?.unlisten?.forEach((u) => u());
  clearInterval(old?.followTimer);
  const c = chatPanel(key, t, cwd);
  chatSetup(c, key, cur);
  c.early = c.preparing = true;
  chats.set(key, c);
  c.input.placeholder = T("chat.placeholder_early");
  if (old) chatKeepUnsent(c, old);
  t.term.focus = () => !c.ended && c.input.focus();
  chatFocus(c);
  chatBoot(c, !cur.draft?.preScan && state.prefs.scanMode !== "off");
  chatBootStep(c, c.boot.steps[0]);
  c.replayed = Promise.resolve(cur.session ? c.proto.replay?.(c, cur.session.id) : null).then(
    () => c.startLine && chatAdd(c, c.col, c.startLine),
  );
  return c;
}
/** A click in the thread puts the cursor in the message box, unless it was on something to use there
 * or ended a selection, which the focus would clear. */
function chatClickFocus(c, e) {
  if (e.defaultPrevented || !getSelection().isCollapsed) return;
  if (e.target.closest("a, button, input, textarea, select, label, summary, [role='button'], [tabindex]")) return;
  c.t.term.focus();
}
/** To the box of the chat on screen, unless the user is typing elsewhere (a search, Settings). */
function chatFocus(c) {
  const at = document.activeElement;
  if (bpInUse()) return;
  if (state.current?.key === c.key && (at === document.body || c.t.el.contains(at))) c.input.focus();
}
/** What was written and not sent in `old`, the panel `c` replaces: back in the box, to be sent or not. */
function chatKeepUnsent(c, old) {
  const waiting = old.queued.splice(0);
  c.input.value = [...waiting.map((m) => m.text), old.input.value].filter((text) => text.trim()).join("\n\n");
  c.images.push(...waiting.flatMap((m) => m.images), ...old.images);
  c.files.push(...waiting.flatMap((m) => m.files), ...old.files);
  chatThumbs(c);
  chatGrow(c.input);
}
/** The agent takes messages: those written while it was getting ready go now. */
function chatPrepared(c) {
  c.preparing = false;
  c.input.placeholder = T("chat.placeholder");
  chatQueueDraw(c);
  chatQueueFlush(c);
  // Resumed on a question left open: it can be answered with a click, as when it was asked.
  if (c.past && !c.busy) chatMaybeQuestions(c);
}
/** Getting a conversation ready takes from a few seconds to a minute: one card that names its
 * steps, ticks those done and fills a bar, rather than lines that come and go. Folders already
 * checked in New conversation are not a step: they are not checked again. */
function chatBoot(c, scan = true) {
  if (c.boot) return c.boot;
  const card = el("div", "cv-boot");
  card.setAttribute("role", "status");
  const title = el("span", "cv-boot-title", T("chat.boot_title"));
  const secs = el("span", "cv-boot-secs");
  const head = el("div", "cv-boot-head");
  head.append(title, secs);
  const bar = el("div", "cv-boot-bar");
  bar.append(el("span"));
  const list = el("ol", "cv-boot-steps");
  const detail = el("div", "cv-boot-detail");
  card.append(head, bar, list, detail);
  const since = Date.now();
  const tick = () => (secs.textContent = T("chat.boot_secs", { s: Math.round((Date.now() - since) / 1000) }));
  tick();
  c.startTimer = setInterval(tick, 1000);
  c.boot = { card, title, bar, list, detail, steps: scan ? ["scan", "space", "agent"] : ["space", "agent"], step: "" };
  c.startLine = card;
  return c.boot;
}
function chatBootDetail(c, text) {
  if (!c.boot?.detail) return;
  c.boot.detail.textContent = text;
  chatStickSoon(c); // the card grows in place, under no chatAdd
}
/** Step `name` under way (`done`: all done): those before it ticked, the bar halfway through it.
 * A scan the card left out, because New conversation had done it, comes back if it runs after all. */
function chatBootStep(c, name) {
  const b = chatBoot(c);
  if (name === "scan" && !b.steps.includes(name)) b.steps.unshift(name);
  const n = b.steps.length;
  const i = name === "done" ? n : b.steps.indexOf(name);
  b.step = name;
  b.list.replaceChildren(
    ...b.steps.map((k, j) =>
      el("li", j < i ? "done" : j === i ? "now" : "", T(`chat.boot_${k}`, { agent: c.agentName })),
    ),
  );
  b.bar.style.setProperty("--p", `${i >= n ? 100 : Math.round(((i + 0.5) / n) * 100)}%`);
  chatStickSoon(c);
}
/** odev is starting the agent itself: the last step, until it first answers. */
function chatStarting(c) {
  chatBootStep(c, "agent");
  if (!c.startLine.isConnected) chatAdd(c, c.col, c.startLine);
}
/** The agent answered: the card says so for a moment, then goes. */
function chatReady(c) {
  const b = c.boot;
  if (b?.step !== "agent") return;
  clearInterval(c.startTimer);
  chatBootStep(c, "done");
  b.card.classList.add("ready");
  b.detail.textContent = "";
  b.title.textContent = `✓ ${T("chat.ready", { agent: c.agentName })}`;
  c.boot = c.startLine = null;
  renderTabs();
  setTimeout(() => b.card.remove(), 4000);
}
function chatStartGone(c) {
  clearInterval(c.startTimer);
  c.startLine?.remove();
  c.boot = c.startLine = null;
  renderTabs();
}
function chatScanning(key) {
  const c = chats.get(key);
  if (c?.early && c.boot) chatBootStep(c, "scan");
}
/** The folders are checked: odev prepares the agent's space. */
function chatSpacing(key) {
  const c = chats.get(key);
  if (c?.early && c.boot) chatBootStep(c, "space");
}
/** The early chat goes when the start stops short (scan cancelled, odev failing): what happened
 * is written in the terminal under it. */
function chatDropEarly(key) {
  const c = chats.get(key);
  if (!c?.early) return;
  clearInterval(c.followTimer);
  chatStartGone(c);
  c.root.remove();
  chats.delete(key);
  c.t.unsent = c;
  delete c.t.term.focus; // the terminal's own again
}
async function chatStart(key, t, run, cwd, scannedDirs) {
  const force = scannedDirs.length > 0;
  const early = chats.get(key);
  const c = early?.early ? early : chatPanel(key, t, cwd);
  if (c !== early) early?.unlisten?.forEach((u) => u());
  const agent = chatSetup(c, key, run);
  chats.set(key, c);
  // The terminal stays underneath, hidden: wherever Odesk gives it the focus, the chat's box takes it.
  t.term.focus = () => !c.ended && c.input.focus();
  const prompt = run.draft.prompt?.trim();
  // The first message goes in the chat, not on the command line.
  const quiet = { ...run, draft: { ...run.draft, prompt: "" } };
  c.unlisten = [
    await listen(`chat-line-${c.id}`, (e) => chatLine(c, e.payload)),
    await listen(`chat-log-${c.id}`, (e) => chatLog(c, e.payload)),
    await listen(`chat-exit-${c.id}`, (e) => {
      chatEnded(c, e.payload);
      t.alive = false;
      t.exited = true;
      renderList();
      updateStatus();
    }),
  ];
  t.unlisten.push(...c.unlisten);
  if (c.early) await c.replayed;
  else if (run.session) await c.proto.replay?.(c, run.session.id);
  if (t.superseded) return "";
  c.early = false;
  chatStarting(c);
  const line = await chatSpawn(c, quiet, agent, cwd, force, scannedDirs).catch((e) => {
    chatStartGone(c);
    throw e;
  });
  if (!t.superseded) {
    t.launchCmd = line;
    syncConvBar();
  }
  // The sandbox is already running while the agent finishes its handshake (ACP initialize / new
  // session): early network events and approvals belong to this chat right away.
  t.alive = !t.exited;
  const started = c.proto.start(c, run);
  c.protoStarted = true;
  if (c.odevPrompt) chatUser(c, c.odevPrompt);
  if (prompt) chatUser(c, prompt);
  await started;
  if (t.superseded) return "";
  chatPrepared(c);
  setTimeout(() => chatFocus(c), 0);
  return line;
}
/** odev ai as a chat; or the folder's own Sarang command, filled as for the terminal (its
 * values, asked to be trusted the same way: chat.rs renders it and adds --structured). */
function chatSpawn(c, run, agent, cwd, force, scannedDirs) {
  if (isDefaultLauncher(run))
    return call("chat_spawn", { id: c.id, args: argsFor(run, { force }), cwd: cwd || null, scannedDirs });
  return call("chat_spawn_template", {
    id: c.id,
    template: launcherFor(run.draft.cwd),
    vals: launchVals(run),
    lang: getLang(),
    cwd: cwd || null,
    cli: agent,
  });
}
/** A resumed conversation: Claude Code does not replay what was said, Odesk reads it from the
 * session's record (chat_history) and draws it like the live thread, its steps done. The latest
 * page only: older ones are drawn above as the user scrolls up (chatOlder). */
async function chatReplay(c, session, following = false) {
  const past = await call("chat_history", { session }).catch(() => null);
  if (!past?.messages?.length) return;
  c.past = { session, before: past.hidden, loading: false };
  if (past.hidden) {
    c.more = chatAdd(c, c.col, el("button", "cv-end cv-more"));
    c.more.type = "button";
    c.more.onclick = () => chatOlder(c);
    chatMoreLabel(c);
    c.log.addEventListener("scroll", () => c.log.scrollTop < 400 && chatOlder(c), { passive: true });
  }
  chatDrawPast(c, past.messages);
  c.turn = c.steps = c.text = null;
  if (!following) chatAdd(c, c.col, el("div", "cv-resumed", T("chat.resumed")));
  c.log.scrollTop = c.log.scrollHeight;
}
/* ---- A Claude conversation open in another window (elsewhere.rs): resumed here too, two Claudes
   would write it. It is drawn here as it goes, and continues here once closed there. */
const FOLLOW_EVERY_MS = 2000;
async function chatFollow(key, t, cur, cwd) {
  const c = chats.get(key)?.early ? chats.get(key) : chatEarly(key, t, cur, cwd);
  await c.replayed;
  chatStartGone(c);
  c.input.disabled = c.go.disabled = true;
  c.input.placeholder = T("chat.elsewhere_ph");
  const here = el("button", "cv-btn", T("chat.continue_here"));
  here.type = "button";
  here.hidden = true;
  here.onclick = () => {
    clearInterval(c.followTimer);
    relaunch();
  };
  const said = el("span", "", T("chat.elsewhere"));
  c.note.replaceChildren(`👁 `, said, " ", here);
  c.follow = { session: cur.session.id, changed: 0, busy: false };
  const look = async () => {
    if (!c.root.isConnected) return clearInterval(c.followTimer);
    if (state.current?.key !== key || c.follow.busy) return;
    c.follow.busy = true;
    try {
      const live = await call("chat_live", { session: c.follow.session });
      here.hidden = live.elsewhere;
      said.textContent = T(live.elsewhere ? "chat.elsewhere" : "chat.elsewhere_closed");
      if (c.follow.changed && live.changed !== c.follow.changed) await chatRedraw(c);
      c.follow.changed = live.changed;
    } catch {
      /* the next look tries again */
    } finally {
      c.follow.busy = false;
    }
  };
  await look();
  c.followTimer = setInterval(look, FOLLOW_EVERY_MS);
}
/** The latest page drawn again, off screen then swapped in; the reader kept where they were, or at
 * the end if they were there. */
/** What a folded block is, to open it again once drawn anew: its kind and its first line. */
const foldKey = (d) =>
  `${d.className.split(" ")[0]}|${(d.querySelector(".cv-steps-list summary") || d.querySelector("summary"))?.textContent}`;
async function chatRedraw(c) {
  const log = c.log;
  const isOpen = [...c.col.querySelectorAll("details[open]")].filter((d) => !d.matches(".thought-only .cv-thought"));
  const opened = new Set(isOpen.map(foldKey));
  const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 80;
  const top = log.scrollTop;
  const old = c.col;
  c.col = el("div", "cv-col");
  c.turn = c.steps = c.text = c.more = null;
  try {
    await chatReplay(c, c.follow.session, true);
  } finally {
    old.replaceWith(c.col);
    c.sizes.unobserve(old);
    c.sizes.observe(c.col);
  }
  for (const d of c.col.querySelectorAll("details")) if (opened.has(foldKey(d))) d.open = true;
  log.scrollTop = atEnd ? log.scrollHeight : top;
}
function chatMoreLabel(c) {
  c.more.textContent = tn("chat.history_hidden", c.past.before, { n: c.past.before });
  c.more.title = T("chat.history_more");
}
/** The page before the oldest drawn, drawn in a column of its own (synchronously: no live line
 * can land in it), then put above, the view kept where the user was reading. */
async function chatOlder(c) {
  const past = c.past;
  if (!past?.before || past.loading) return;
  past.loading = true;
  const page = await call("chat_history", { session: past.session, before: past.before }).catch(() => null);
  past.loading = false;
  if (!page?.messages?.length) return;
  const live = { col: c.col, turn: c.turn, steps: c.steps, text: c.text, working: c.working, lastAnswer: c.lastAnswer };
  // Its tasks are the earlier ones: they are drawn there, and the list of now stays as it is.
  const { tasks, taskCalls, plan, progress } = c;
  Object.assign(live, { tasks, taskCalls, plan, progress });
  const col = el("div");
  Object.assign(c, { col, turn: null, steps: null, text: null, working: null });
  Object.assign(c, { tasks: new Map(), taskCalls: new Map(), plan: null });
  try {
    chatDrawPast(c, page.messages);
  } finally {
    Object.assign(c, live);
  }
  c.atEnd = false;
  const height = c.log.scrollHeight;
  c.more.after(...col.childNodes);
  c.log.scrollTop += c.log.scrollHeight - height;
  past.before = page.hidden;
  if (past.before) chatMoreLabel(c);
  else c.more.remove();
}
/** Messages of the record, drawn at the end of `c.col`. */
function chatDrawPast(c, messages) {
  for (const msg of messages) {
    if (msg.user) {
      const text = msg.blocks.map((b) => b.text || "").join("\n\n");
      const pics = msg.blocks.filter((b) => b.image !== undefined).map((b) => b.image);
      if (text || pics.length) {
        c.turn = c.steps = c.text = null;
        chatTasksTurn(c);
        c.lastAnswer = null;
        const me = chatMe(c, text);
        chatMePics(me, pics);
        chatBackButton(c, me, msg.uuid);
        chatCopyButton(me, text);
        chatWhen(chatMeFoot(me), msg.at);
        chatAdd(c, c.col, me);
      }
      continue;
    }
    for (const b of msg.blocks) {
      if (b.tool) chatPastStep(c, b);
      else if (b.result !== undefined) chatToolDone(c, b.result, b.ok, b.output);
      else if (b.thought) chatPastThought(c, b.thought);
      else if (b.text) {
        c.steps = null;
        const piece = chatMarkdown(c);
        piece.src = b.text;
        chatAdd(c, chatTurn(c), piece.box);
        chatDrawMd(piece, b.text);
        c.lastAnswer = piece;
      }
    }
    chatTurnWhen(c.turn, msg.at);
  }
}
/** A thought of the record, where the model's thinking was kept (as Settings → Chat says). */
function chatPastThought(c, text) {
  const how = state.prefs.chatThinking || "folded";
  if (how === "off") return;
  chatThoughtBox(c, how === "open").lastChild.textContent += text;
  chatStepsCount(c.steps);
}
/** A step of the record, drawn as it was live when its arguments were kept. */
function chatPastStep(c, b) {
  if (chatTaskCall(c, b.id, b.tool, b.input)) return null;
  if (b.input && stepLabel(b.tool, b.input) !== b.tool) return stepFor(c, "ok", b.id, b.tool, b.input);
  const step = chatStep(c, "ok", historyLabel(b.tool, b.summary), b.summary);
  if (b.id) c.tools.set(b.id, step);
  return step;
}
/** A step of the record, where only the most telling argument of the call was kept. */
function historyLabel(name, summary) {
  const file = { file: baseName(summary || "") };
  if (name === "Read") return T("chat.step_read", file);
  if (name === "Write") return T("chat.step_write", file);
  if (name === "Edit") return T("chat.step_edit", file);
  if (name === "Bash" && summary) return summary;
  return summary ? `${name} · ${summary}` : name;
}
/** The agent is gone: no more typing; say so, with odev's words open when it never started. */
/** The agent stopped before it answered: why, right above the message that says so, not at the
 * top of a long resumed conversation; its exit code when odev said nothing. */
function chatFailedWhy(c, code) {
  if (!c.logBox) chatLog(c, T("chat.failed_silent", { code: code ?? "?" }));
  c.logBox.open = true;
  chatAdd(c, c.col, c.logBox);
  // The error is at the end of odev's output, past the sandbox warning: show the bottom of the box.
  const pre = c.logBox.querySelector("pre");
  if (pre) {
    const toBottom = () => (pre.scrollTop = pre.scrollHeight);
    toBottom();
    requestAnimationFrame(toBottom);
  }
}
/** What was asked of an agent now gone gets no answer. */
function chatDropPending(c) {
  if (!c?.acp?.pending?.size) return;
  for (const done of c.acp.pending.values()) done({ error: { message: T("chat.ended") } });
  c.acp.pending.clear();
}
function chatEnded(c, code) {
  c.ended = true;
  c.t.starting = false;
  chatDropPending(c);
  chatStartGone(c);
  chatBusy(c, false);
  modsGone(c);
  c.input.disabled = true;
  c.go.disabled = true;
  for (const card of c.approvals.querySelectorAll(".cv-approval")) card.remove();
  askKeysSoon();
  chatQuestionClear(c);
  if (!c.started) chatFailedWhy(c, code);
  const end = el("div", "cv-end", T(c.started ? "chat.ended" : "chat.failed"));
  const again = el("button", "cv-btn", T("chat.restart"));
  again.type = "button";
  again.onclick = () => relaunch();
  end.append(" ", again);
  chatAdd(c, c.col, end);
  c.log.scrollTop = c.log.scrollHeight;
}
/** A chat whose process is running or starting: early sandbox events (hello, startup network asks
 * during ACP handshake) belong to it before `t.alive` flips. */
const chatLive = (c) => !c.ended && !c.t.exited && (c.t.alive || c.t.starting);
/* The sandbox's network, in the chat of the conversation it belongs to (same folder). */
function chatsIn(cwd) {
  const norm = (p) => (p || "").replace(/\/+$/, "");
  return [...chats.values()].filter((c) => norm(c.cwd) === norm(cwd) && chatLive(c));
}
/** Sites reached or blocked: one "Internet" step per list of steps, its hosts counted. */
/** Where the sites go: the current steps, or while text is written the steps just before it, so
 * a site reached mid-sentence (the agent's own API, say) never cuts the text in two. */
function chatNetSteps(c) {
  if (!c.text) return chatSteps(c);
  const prev = c.text.box.previousElementSibling;
  if (prev?.classList.contains("cv-steps")) return prev;
  const d = chatStepsEl(c);
  d.since = 0;
  c.text.box.before(d);
  chatTurnHead(d.parentElement);
  return d;
}
function chatNetEvent(c, ev) {
  const steps = chatNetSteps(c);
  let step = steps.querySelector(".cv-step.net-log");
  if (!step) {
    step = chatStep(c, "net net-log ok", "", undefined, steps);
    step.hosts = new Map();
  }
  step.hosts ||= new Map();
  const kind = ev.kind === "deny" ? "no" : ev.kind === "error" ? "err" : "ok";
  const k = `${kind}:${ev.host}`;
  step.hosts.set(k, (step.hosts.get(k) || 0) + 1);
  // A site both blocked and reached (allowed after a question) counts as reached only.
  const reached = new Set([...step.hosts.keys()].filter((h) => h.startsWith("ok:")).map((h) => h.slice(3)));
  const blocked = new Set([...step.hosts.keys()].map((h) => h.slice(h.indexOf(":") + 1)).filter((h) => !reached.has(h)))
    .size;
  const sites = reached.size;
  step.querySelector("summary").textContent =
    `🌐 ${tn("chat.net_sites", sites, { n: sites })}${blocked ? ` · ${tn("chat.net_blocked", blocked, { n: blocked })}` : ""}`;
  step.classList.toggle("warn", blocked > 0);
  let list = step.querySelector(".cv-hosts");
  if (!list) list = step.appendChild(el("div", "cv-hosts"));
  list.replaceChildren(
    ...[...step.hosts].map(([h, n]) => {
      const [kd, host] = h.split(":");
      return el("span", `cv-host ${kd}`, `${kd === "ok" ? "✓" : "✗"} ${host}${n > 1 ? ` ×${n}` : ""}`);
    }),
  );
}
function chatNetAsk(c, session, message) {
  const step = chatStep(c, "net", `🌐 ${message.host}`);
  step.querySelector("summary").dataset.ask = T("chat.waiting_short");
  step.netKey = `${session.id}:${message.id}`;
  const choices = netDecisions(message.host).map((d) => [T(`net.${d}`), d, d === "session", T(`net.${d}_tip`)]);
  stepButtons(c, step, `🌐 ${netAskText(message.host)}`, T("chat.net_why"), choices, (decision) => {
    step.classList.add(decision === "deny" ? "no" : "ok");
    netDecide({ ...message, session }, decision).catch(() => {});
  });
  step.card?.classList.add("cv-approval-net");
}
/** Answered elsewhere (the floating card, another window) or refused by odev after a minute. */
function chatNetSettled(c, session, message) {
  const step = [...c.col.querySelectorAll(".cv-step.net.ask")].find((x) => x.netKey === `${session.id}:${message.id}`);
  if (!step) return;
  step.classList.add(message.decision === "deny" ? "no" : "ok");
  chatAnswered(c, step);
}
/** Announce the services started since the last call: one that stopped then came back is new again. */
function chatPorts(c, session, ports) {
  const all = Object.entries(ports || {});
  const before = c.portsUp || new Set();
  c.portsUp = new Set(all.map(String));
  const entries = all.filter((e) => !before.has(String(e)));
  if (!entries.length) return;
  const row = el("div", "cv-services");
  row.append(el("span", "", `🔌 ${T("chat.services")}`));
  for (const [inner, outer] of entries) {
    const a = el("a", "cv-link", `localhost:${outer}${Number(inner) === outer ? "" : ` (${inner})`} ↗`);
    a.href = "#";
    a.onclick = (e) => {
      e.preventDefault();
      openUrl(`http://localhost:${outer}`, session.cwd).catch(() => {});
    };
    row.append(a);
  }
  chatAdd(c, chatTurn(c), row);
}
/** The chat a sandbox's network belongs to: the one that started it (netguard.rs names it), never
 * another chat open in the same folder. A run that says no pid comes from an older odev: by folder. */
function netChats(session) {
  if (session.pid === undefined) return chatsIn(session.cwd);
  // Not by folder too: odev may name it otherwise (a link followed, its own folder used instead),
  // and the question would leave its conversation for the corner of the window.
  return [...chats.values()].filter((c) => c.id === session.chat && chatLive(c));
}
function chatOnNet(session, message) {
  for (const c of netChats(session)) {
    if (message.type === "hello") c.note.replaceWith((c.note = chatNote(c, "chat.sandbox", session.profile)));
    else if (message.type === "event") {
      // Left to the network panel's history: in the thread it would look like the agent's doing.
      if (message.kind !== "deny" || !BROWSER_OWN_HOSTS.has(message.host)) chatNetEvent(c, message);
    } else if (message.type === "ask") chatNetAsk(c, session, message);
    else if (message.type === "settled") chatNetSettled(c, session, message);
    else if (message.type === "ports") chatPorts(c, session, message.ports);
  }
}
function setWaiting(t, waiting) {
  if (t.waiting === waiting) return;
  t.waiting = waiting;
  if (!waiting) t.rang = false;
  renderList();
  updateStatusbar();
}
/** Find the open tab whose folder matches `cwd`, for focusing on notification click. */
function tabKeyForCwd(cwd) {
  const norm = (p) => (p || "").replace(/\/+$/, "");
  const want = norm(cwd);
  if (!want) return "";
  for (const [k, t] of state.terms) {
    if (!t.alive) continue;
    if (norm(tabCwd(k)) === want) return k;
  }
  return "";
}
/** Open the tab named by a clicked desktop notification, following a new conversation that has
 * since been adopted under its real session id. */
function openNotifTab(key) {
  if (!key) return;
  const resolved =
    state.terms.has(key) || sessionOf(key) ? key : [...state.terms].find(([, t]) => t.respawnKey === key)?.[0] || key;
  const known =
    state.terms.has(resolved) ||
    sessionOf(resolved) ||
    state.tasks.some((x) => x.key === resolved) ||
    state.pendingNew.some((x) => x.key === resolved);
  if (known) openTabKey(resolved);
}
/** Send a desktop notification that focuses Odesk and switches to `key` when clicked (D-Bus on Linux, fallback to Tauri plugin). */
function sendDesktopNotif(key, title, body) {
  invoke("notify_tab", { key: key || "", title, body })
    .then((sent) => {
      if (!sent) notifApi()?.sendNotification({ title, body });
    })
    .catch(() => {
      try {
        notifApi()?.sendNotification({ title, body });
      } catch {
        /* notifications unavailable */
      }
    });
}
function attention(key, t) {
  if (!(t.alive || t.starting) || !inBackground(key)) return;
  setWaiting(t, true);
  if (state.prefs.notify === "off" || t.notified) return;
  t.notified = true;
  const agent = AGENT_LABEL[agentOf(key)] || agentOf(key);
  sendDesktopNotif(key, titleOf(key), T("notify.waiting", { agent }));
}
/** A tab's icon breathes while its agent works: until its terminal has been quiet for WORKING_MS,
 * or for a chat (see chatBusy) until the answer is over. */
const WORKING_MS = 2500;
const tabOf = (key) => [...document.querySelectorAll("#tabbar .tab")].find((x) => x.dataset.key === key);
function setWorking(key, t, on) {
  t.working = on;
  renderSbConvs();
  tabOf(key)?.classList.toggle("working", on);
}
function markWorking(key, t, bytes) {
  // A few bytes are a cursor blink or an echoed key, not work.
  if (bytes < 40 || !t.alive) return;
  if (!t.working) setWorking(key, t, true);
  clearTimeout(t.idle);
  // A chat has a quiet terminal under it: it works for as long as its answer is being written.
  t.idle = setTimeout(() => setWorking(t.key || key, t, !!chats.get(t.key || key)?.busy), WORKING_MS);
}
function watchActivity(key, t, bytes) {
  markWorking(key, t, bytes);
  // Claude may have changed files: the docked source control reads them again once it is quiet.
  if (dockOpen() && gitp.conv && key === state.current?.key) {
    clearTimeout(gitp.soon);
    gitp.soon = setTimeout(() => !gitp.busy && gitRefresh(), 1500);
  }
  // With Claude's own signals, typing ends the wait (term.onData): a repaint is no answer.
  clearTimeout(t.quiet);
  if (state.prefs.notify !== "guess") return;
  t.burst = (t.burst || 0) + bytes;
  if (t.burst > 400) {
    t.notified = false;
    setWaiting(t, false);
  }
  t.quiet = setTimeout(() => {
    if (t.burst > 400 && t.alive) attention(key, t);
    t.burst = 0;
  }, QUIET_MS);
}

// ------------------------------------------------------------------ git panel
// Source control of the open conversation's folder, without the AI: changes, diff, stage,
// commit (hooks run as usual) and push — disabled when GitHub says the repository is read-only.
const gitp = {
  root: null, // the folder the panel was opened on: the open conversation's, or one of the list
  conv: false, // opened for the open conversation: its linked folders too
  sessionId: null,
  repos: [], // { orig, path, status }: one per repository, `path` the worktree picked for it
  path: null, // the repository the commit box, push and pull request act on
  status: null,
  remote: null,
  sel: null, // { repo, file, staged }: the file whose diff is shown
  open: new Map(), // repository -> expanded, when the user chose
  override: new Map(), // repository -> worktree picked for it
  showClean: false,
  showAllWt: false,
  busy: false,
  worktrees: [],
  seq: 0,
};
/** Folders whose git info the git button fetched itself, while the answer is pending. */
const gitAsked = new Set();
/** Repositories inside a folder that is not one (a workspace of several clones), by folder. */
const nestedRepos = new Map();
const curCwd = () => gitCwd(state.current?.session) || state.current?.draft?.cwd || "";
/**
 * The folders the open conversation works in: its own, then the ones linked to it (its
 * extra folders, and those of its group and project), which it may commit in as well.
 */
function convFolders() {
  const cur = state.current;
  if (!cur) return [];
  const cwd = curCwd();
  const linked = [...(cur.draft?.dirs || []), ...projectDirsFor(cur.draft?.cwd || cur.session?.cwd || cwd)];
  return [...new Set([cwd, ...linked].filter(Boolean))];
}
/** The repositories of `folders`: each one that is a repository, else those inside it; once each. */
function reposOf(folders) {
  const seen = new Set();
  const out = [];
  for (const f of folders) {
    const g = gitCache.get(f);
    for (const p of g ? [f] : g === null ? nestedRepos.get(f) || [] : []) {
      const root = gitCache.get(p)?.root || p;
      if (seen.has(root)) continue;
      seen.add(root);
      out.push(p);
    }
  }
  return out;
}
const convRepos = () => reposOf(convFolders());
/**
 * Learn what the git button and the panel need of `folders`: their git info and, for one that
 * is no repository, the repositories inside it. `done` runs once something new is known.
 */
function fetchGitInfo(folders, done) {
  const missing = folders.filter((d) => !gitCache.has(d) && !gitAsked.has(d));
  if (missing.length) {
    missing.forEach((d) => gitAsked.add(d));
    invoke("git_info", { paths: missing })
      .then((res) => {
        missing.forEach((d) => gitCache.set(d, res[d] ?? null));
        missing.forEach((d) => gitAsked.delete(d));
        done();
      })
      .catch(() => missing.forEach((d) => gitAsked.delete(d)));
  }
  for (const f of folders.filter((d) => gitCache.get(d) === null && !nestedRepos.has(d))) {
    nestedRepos.set(f, []);
    invoke("git_repos_in", { path: f })
      .then((list) => {
        nestedRepos.set(f, list);
        if (list.length) fetchGitInfo(list, done);
      })
      .catch(() => {});
  }
}
const isUnpublished = (g) => !!(g && g.branch && g.head && !g.upstream);
/** The open conversation's repositories with commits to push (or an unpublished branch). */
const foldersToPush = () =>
  convRepos()
    .map((path) => {
      const g = gitCache.get(path);
      return { path, n: g?.ahead || 0, publish: isUnpublished(g), branch: g?.branch || "" };
    })
    .filter((f) => f.n || f.publish);
/** Repositories being pushed, from the header or the panel: both Push buttons say so. */
const pushing = new Set();
function updateGitButton() {
  $("#gitBtn").setAttribute("aria-expanded", String(dockOpen()));
  fetchGitInfo(convFolders(), () => {
    updateGitButton();
    if (dockOpen() && gitp.conv) gitRefresh();
  });
  const repos = convRepos();
  // Quick push: odev's sandbox has no SSH key, so pushing happens here, for the conversation's
  // repositories: its folder's, its linked folders', and those inside them.
  const ahead = foldersToPush();
  const push = $("#quickPush");
  // A push under way keeps saying so: the header redraws often, and would show "Push" again.
  const busy = ahead.some((f) => pushing.has(f.path));
  // Always there in a repository, greyed with nothing to send: the buttons beside it do not move.
  push.hidden = !repos.length || wizVisible();
  push.disabled = busy || !ahead.length;
  push.classList.toggle("busy", busy);
  push.classList.toggle("primary", !!ahead.length);
  if (busy) push.textContent = T("git.pushing");
  else if (!ahead.length) {
    push.textContent = T("git.push");
    push.title = T("git.nothing_to_push");
  } else if (ahead.length) {
    const n = ahead.reduce((sum, f) => sum + (f.n || 1), 0);
    push.textContent =
      ahead.length > 1
        ? T("git.push_repos", { n, repos: ahead.length })
        : ahead[0].n
          ? T("git.push_n", { n: ahead[0].n })
          : T("git.publish");
    push.title = ahead
      .map((f) => `${shortPath(f.path)}  ${f.publish ? `${f.branch} → origin ` : ""}${f.n ? `↑${f.n}` : ""}`)
      .join("\n");
  }
  const changes = repos.reduce((n, p) => n + (gitCache.get(p)?.changes || 0), 0);
  $("#gitBtn").disabled = wizVisible() || (!repos.length && !dockOpen());
  $("#gitCount").hidden = !changes;
  $("#gitCount").textContent = changes || "";
}

// The panel is docked: a column of the window, beside the terminal, kept open from one
// conversation to the next (and between launches) until it is closed.
const dockOpen = () => !$("#gitPanel").hidden;
const GIT_W = 380;
function snapshotTermScroll() {
  const saved = [];
  state.terms.forEach((t) => {
    if (t.el.hidden) return;
    saved.push({ t, ...t.term.scrollAnchor() });
  });
  return saved;
}
function restoreTermScroll(saved) {
  for (const { t, atBottom, line } of saved) {
    if (t.el.hidden) continue;
    t.fit.fit();
    if (atBottom) t.term.scrollToBottom();
    else if (line != null) t.term.scrollToLine(Math.min(line, t.term.buffer.active.baseY));
  }
}
function applyGitWidth(saved = snapshotTermScroll()) {
  const panel = $("#gitPanel");
  const w = Math.min(900, Math.max(260, state.prefs.gitWidth || GIT_W));
  const side = document.body.classList.contains("no-side") ? 0 : state.prefs.sideWidth || 290;
  // The diff beside the files, leaving the terminal 360 px at least.
  const room = Math.max(0, window.innerWidth - side - w - 360);
  const diff =
    panel.classList.contains("diff-open") && !panel.classList.contains("diff-max")
      ? Math.min(room, Math.max(280, state.prefs.gitDiffWidth || 560))
      : 0;
  document.documentElement.style.setProperty("--git-w", `${w}px`);
  document.documentElement.style.setProperty("--git-col", `${w + diff}px`);
  requestAnimationFrame(() => restoreTermScroll(saved));
}
function syncGitWatch(paths) {
  const next = dockOpen() ? paths : [];
  const sig = [...next].sort().join("\0");
  if (sig === gitp.watchSig) return;
  gitp.watchSig = sig;
  invoke("git_watch_repos", { paths: next }).catch(() => {});
}
/* The side panel (Git, Files or Agents) belongs to the conversation: open in one, closed in another,
   and found again as left, after a restart too. */
const PANELS_KEPT = 200;
let panelRestoring = false;
const panelShown = () => (dockOpen() ? "git" : filesDockOpen() ? "files" : agentsOpen() ? "agents" : "");
/** The user opened or closed a panel: remembered for the conversation shown. */
function keepPanel() {
  const key = state.current?.key;
  if (panelRestoring || wiz.active || !key) return;
  const { [key]: was = "", ...others } = state.prefs.panels || {};
  const now = panelShown();
  if (now === was) return;
  const kept = Object.entries(others).slice(1 - PANELS_KEPT);
  state.prefs.panels = Object.fromEntries(now ? [...kept, [key, now]] : kept);
  savePrefs();
}
/** Show side panel `name` alone ("" or none: no panel), without it being the user's choice. */
function showPanel(name = "") {
  if (panelShown() === name) return;
  panelRestoring = true;
  setDock(name === "git");
  setFilesDock(name === "files");
  setAgentsDock(name === "agents");
  panelRestoring = false;
}
/** A conversation's panel follows its key. */
function movePanel(from, to) {
  const { [from]: name, ...others } = state.prefs.panels || {};
  if (name) {
    state.prefs.panels = { ...others, [to]: name };
    savePrefs();
  }
  if (agentsRead.has(from)) agentsRead.set(to, agentsRead.get(from));
  agentsRead.delete(from);
}
/** Open or close the Git panel. */
function setDock(open) {
  if (open && filesDockOpen()) setFilesDock(false);
  if (open && agentsOpen()) setAgentsDock(false);
  const saved = snapshotTermScroll();
  $("#gitPanel").hidden = !open;
  document.body.classList.toggle("git-dock", open);
  if (!open) {
    closeDiff();
    syncGitWatch([]);
  }
  clearInterval(gitp.poll);
  gitp.poll = open ? setInterval(() => !document.hidden && !gitp.busy && !prTab() && gitRefresh(), 3000) : 0;
  keepPanel();
  applyGitWidth(saved);
  if (open && !gitp.repos.length) renderRepos();
  updateGitButton();
}
$("#gitResizer").addEventListener("pointerdown", (e) => {
  const r = e.currentTarget;
  e.preventDefault();
  r.setPointerCapture(e.pointerId);
  document.body.classList.add("resizing");
  const move = perFrame((ev) => {
    const total = Math.round(window.innerWidth - ev.clientX);
    if ($("#gitPanel").classList.contains("diff-open") && !$("#gitPanel").classList.contains("diff-max"))
      state.prefs.gitDiffWidth = total - (state.prefs.gitWidth || GIT_W);
    else state.prefs.gitWidth = total;
    applyGitWidth();
  });
  r.addEventListener("pointermove", move);
  r.addEventListener(
    "pointerup",
    () => {
      r.removeEventListener("pointermove", move);
      document.body.classList.remove("resizing");
      // After the last move still waiting for its frame.
      requestAnimationFrame(() => savePrefs());
    },
    { once: true },
  );
});
$("#gitResizer").ondblclick = () => {
  state.prefs.gitWidth = GIT_W;
  state.prefs.gitDiffWidth = 0;
  applyGitWidth();
  savePrefs();
};
$("#gitResizer").onkeydown = (e) => {
  const step = e.key === "ArrowLeft" ? 20 : e.key === "ArrowRight" ? -20 : 0;
  if (!step) return;
  state.prefs.gitWidth = (state.prefs.gitWidth || GIT_W) + step;
  applyGitWidth();
  savePrefs();
};

/**
 * Open the panel on `path`: the open conversation's folder (then its linked folders too), or a
 * folder of the list. Each repository gets its section; the first one is the one acted on.
 */
async function openGitPanel(path = curCwd(), sessionId = state.current?.session?.id) {
  gitp.root = path || null;
  gitp.conv = !path || path === curCwd();
  gitp.sessionId = gitp.conv ? sessionId : null;
  gitp.repos = [];
  gitp.path = null;
  gitp.status = null;
  gitp.worktrees = [];
  gitp.override.clear();
  gitp.showClean = false;
  gitp.showAllWt = false;
  closeDiff();
  renderWorktrees();
  // Opened during a push started from the header: it shows here too.
  if (pushing.size) gitOutRunning("git_push", [...pushing][0]);
  else $("#gitOut").hidden = true;
  $("#gitMsg").value = "";
  prs.path = null;
  setDock(true);
  setGitTab($("#gitPanel").dataset.tab || "changes");
  await gitRefresh();
}
const dockFolders = () => (gitp.conv ? convFolders() : [gitp.root].filter(Boolean));
/** Read the status of every repository of the panel again, and redraw it. */
async function gitRefresh() {
  // A panel opened before the conversation had a file: once it has one, its worktrees are read
  // again, so the one the AI works in is found.
  const sid = gitp.conv ? state.current?.session?.id || null : null;
  if (gitp.conv && sid !== gitp.sessionId) {
    gitp.sessionId = sid;
    gitp.path = null;
  }
  const folders = dockFolders();
  fetchGitInfo(folders, () => dockOpen() && gitRefresh());
  const repos = reposOf(folders).map((orig) => ({ orig, path: gitp.override.get(orig) || orig }));
  const seq = ++gitp.seq;
  const statuses = await Promise.all(repos.map((r) => invoke("git_status", { path: r.path }).catch(() => null)));
  if (seq !== gitp.seq) return;
  gitp.repos = repos.map((r, i) => ({ ...r, status: statuses[i] })).filter((r) => r.status);
  syncGitWatch(gitp.repos.map((r) => r.path));
  // What the button and the push button show follows what was just read.
  for (const r of gitp.repos) {
    const g = gitCache.get(r.path);
    if (g)
      gitCache.set(r.path, {
        ...g,
        branch: r.status.branch || r.status.head || g.branch,
        ahead: r.status.ahead,
        behind: r.status.behind,
        changes: r.status.files.length,
      });
  }
  const active = gitp.repos.find((r) => r.path === gitp.path) || gitp.repos[0];
  if (active && active.path !== gitp.path) setActive(active.path);
  else gitp.status = active?.status || null;
  if (!active) gitp.path = null;
  const sel = gitp.sel;
  const st = sel && gitp.repos.find((r) => r.path === sel.repo)?.status;
  // A commit's diff does not change: kept as shown while the commit is still to push.
  if (sel?.commit) {
    if (!st?.outgoing?.some((c) => c.hash === sel.commit.hash)) closeDiff();
  } else if (st?.files.some((f) => f.path === sel.file)) showDiff();
  else if (sel) closeDiff();
  renderRepos();
  renderGitHead();
  updateGitButton();
}
/** Make the repository at `path` the one the commit box, push and pull request act on. */
function setActive(path) {
  if (gitp.path === path) return;
  gitp.path = path;
  gitp.status = gitp.repos.find((r) => r.path === path)?.status || null;
  gitp.worktrees = [];
  gitp.showAllWt = false;
  renderWorktrees();
  loadRemote();
  // The conversation's own repository: the worktrees it used come first.
  const own = gitp.conv && path === gitp.repos[0]?.path;
  loadWorktrees(path, own ? gitp.sessionId : null);
  if (prTab()) loadPr();
  renderRepos();
  renderGitHead();
}
/** Work in another worktree of the repository acted on (picked in the selector, or the one the
 * conversation works in). */
function switchWorktree(path) {
  const repo = gitp.repos.find((r) => r.path === gitp.path);
  if (!repo || repo.path === path) return;
  gitp.override.set(repo.orig, path);
  gitp.path = path;
  closeDiff();
  renderWorktrees();
  loadRemote();
  if (prTab()) loadPr();
  gitRefresh();
}
function loadRemote() {
  gitp.remote = null;
  invoke("git_remote", { path: gitp.path })
    .then((r) => {
      gitp.remote = r;
      renderGitHead();
    })
    .catch(() => {});
}
/** Worktrees of the repository; for a conversation, the ones it used (Claude's own parallel
 * worktrees, `git worktree add` from Bash) come first and the one it works in is selected. */
async function loadWorktrees(path, sessionId) {
  let list;
  try {
    list = sessionId
      ? (await invoke("conversation_worktrees", { id: sessionId })).worktrees
      : await invoke("git_worktrees", { path });
  } catch {
    return;
  }
  // The conversation's worktrees are those of its own repository: for another one (an added
  // folder), its own list.
  const root = gitCache.get(path)?.root || path;
  if (sessionId && !list.some((w) => w.path === root || w.path === path)) return loadWorktrees(path, null);
  if (gitp.path !== path) return;
  gitp.worktrees = list;
  const current = list.find((w) => w.current);
  if (sessionId && current && current.path !== gitp.path) switchWorktree(current.path);
  renderWorktrees();
}
function renderWorktrees() {
  const sel = $("#gitWtSel");
  const list = gitp.worktrees;
  $("#gitWtRow").hidden = list.length < 2;
  if (list.length < 2) return;
  // The open list of a native <select> is as wide as its longest option and is not clipped to
  // the window (WebKitGTK): long branch names and agent worktree paths overflowed the screen.
  // Labels are cut in the middle; the full path is in the option's tooltip.
  const cut = (text, max) => (text.length <= max ? text : `${text.slice(0, max - 21)}…${text.slice(-20)}`);
  const label = (w) =>
    [
      cut(w.branch || w.head || "", 48),
      `— ${cut(shortPath(w.path), 56)}`,
      w.changes ? `●${w.changes}` : "",
      WT_TAG[w.cleanup] ? T(WT_TAG[w.cleanup]) : "",
      w.current ? T("git.wt_current") : "",
      w.main ? T("git.wt_main") : "",
    ]
      .filter(Boolean)
      .join("  ");
  const group = (title, items) => {
    const g = document.createElement("optgroup");
    g.label = title;
    items.forEach((w) => {
      const o = new Option(label(w), w.path);
      o.title = `${w.branch || w.head || ""}\n${w.path}`;
      g.append(o);
    });
    return g;
  };
  const used = list.filter((w) => w.used || w.current);
  // Other worktrees only when they hold changes unless expanded: a repository can have dozens of clean ones.
  const otherAll = list.filter((w) => !(w.used || w.current));
  // Commits not sent yet count as changes: such a worktree is one Push may be wanted for.
  const busyWt = (w) => w.changes || w.ahead;
  const other = gitp.showAllWt ? otherAll : otherAll.filter((w) => busyWt(w) || w.path === gitp.path);
  const hidden = otherAll.length - other.length;
  sel.replaceChildren(
    ...[used.length && group(T("git.wt_used"), used), other.length && group(T("git.wt_other"), other)].filter(Boolean),
  );
  sel.value = list.some((w) => w.path === gitp.path) ? gitp.path : list[0].path;
  const hasCleanOther = otherAll.some((w) => !busyWt(w) && w.path !== gitp.path);
  renderWtCount(list.length, used.length, hidden, hasCleanOther);
}
function renderWtCount(n, used, hidden, hasCleanOther) {
  const box = $("#gitWtN");
  const parts = [document.createTextNode(T("git.wt_n", { n, used }))];
  if (hidden || (gitp.showAllWt && hasCleanOther)) {
    const btn = el("button", "git-wt-toggle", hidden ? T("git.wt_show_hidden", { n: hidden }) : T("git.wt_hide_clean"));
    btn.type = "button";
    btn.onclick = () => {
      gitp.showAllWt = !gitp.showAllWt;
      renderWorktrees();
    };
    parts.push(document.createTextNode(" · "), btn);
  }
  box.replaceChildren(...parts);
  $("#gitWtClean").hidden = !gitp.worktrees.some(wtGoes);
}
/** Labels of a worktree's cleanup state in the list, and why the cleanup keeps one. */
const WT_TAG = { forget: "git.wt_tag_gone", not_pushed: "git.wt_tag_not_pushed" };
const WT_KEEP = {
  changes: "git.wt_keep_changes",
  not_pushed: "git.wt_keep_not_pushed",
  locked: "git.wt_keep_locked",
  in_use: "git.wt_keep_in_use",
  recent: "git.wt_keep_recent",
};
const wtGoes = (w) => w.cleanup === "remove" || w.cleanup === "forget";
/** The confirmation of a cleanup: what goes, and what stays with the reason. */
function wtCleanText(goes, kept) {
  const line = (w, why) => `• ${shortPath(w.path)}${w.branch ? ` (${w.branch})` : ""}${why ? ` : ${why}` : ""}`;
  return [
    tn("git.wt_clean_goes", goes.length),
    ...goes.map((w) => line(w, w.cleanup === "forget" ? T("git.wt_tag_gone") : "")),
    kept.length ? `\n${tn("git.wt_clean_kept", kept.length)}` : "",
    ...kept.map((w) => line(w, T(WT_KEEP[w.cleanup]))),
  ]
    .filter(Boolean)
    .join("\n");
}
/** Remove the worktrees that lose nothing (no change, already on the server, or folder gone),
 * once confirmed; the backend checks each one again before removing it. */
async function cleanWorktrees() {
  const path = gitp.path;
  const goes = gitp.worktrees.filter(wtGoes);
  const kept = gitp.worktrees.filter((w) => WT_KEEP[w.cleanup]);
  if (!goes.length) return;
  if (!(await confirmAction(wtCleanText(goes, kept), tn("git.wt_clean_ok", goes.length)))) return;
  let res;
  try {
    res = await call("git_clean_worktrees", { path, paths: goes.map((w) => w.path) });
  } catch {
    return;
  }
  const detail = res.failed.map(([p, err]) => `${shortPath(p)}: ${err}`).join("\n");
  if (res.failed.length) toast(tn("git.wt_clean_failed", res.failed.length), true, detail);
  else toast(tn("git.wt_cleaned", res.removed));
  const own = gitp.conv && path === gitp.repos[0]?.path;
  if (gitp.path === path) loadWorktrees(path, own ? gitp.sessionId : null);
}
function renderGitHead() {
  const st = gitp.status;
  $(".git-target").hidden = !st;
  if (!st) {
    $("#gitCommit").disabled = $("#gitPush").disabled = $("#gitPull").disabled = true;
    return;
  }
  $("#gitRoot").textContent = baseName(st.root);
  $("#gitRoot").title = st.root;
  $("#gitWt").hidden = !st.main_repo;
  if (st.main_repo) $("#gitWt").textContent = T("git.worktree_of", { repo: shortPath(st.main_repo) });
  const br = st.branch || `${T("git.detached")} ${st.head}`;
  const up = st.upstream ? T("git.tracks", { remote: st.upstream }) : T("git.no_upstream");
  $("#gitBranch").textContent = `⎇ ${br}`;
  $("#gitBranch").title = `${up} · ${T("git.switch_tip")}`;
  const sync = [
    st.ahead && T("git.ahead_short", { n: st.ahead }),
    st.behind && T("git.behind_short", { n: st.behind }),
  ];
  $("#gitSync").textContent = sync.filter(Boolean).join(" · ") || (st.upstream ? `✓ ${T("git.in_sync")}` : up);
  $("#gitSync").classList.toggle("ok", !!st.upstream && !st.ahead && !st.behind);
  const r = gitp.remote;
  const push = $("#gitPush");
  const busy = pushing.has(gitp.path);
  push.textContent = busy ? T("git.pushing") : st.ahead ? T("git.push_n", { n: st.ahead }) : T("git.push");
  push.classList.toggle("busy", busy);
  push.classList.toggle("primary", !!st.ahead && !busy);
  const readOnly = r?.can_push === false;
  push.disabled = readOnly || gitp.busy || busy;
  // The header's Push already sends these commits: one Push on screen is enough.
  push.hidden = !!st.ahead && foldersToPush().some((f) => f.path === gitp.path);
  const pull = $("#gitPull");
  pull.hidden = !st.behind;
  pull.textContent = T("git.pull_n", { n: st.behind });
  pull.disabled = gitp.busy;
  $("#gitAccess").hidden = !readOnly;
  if (readOnly) $("#gitAccess").textContent = T("git.read_only", { repo: r.slug });
  const staged = st.files.filter((f) => f.staged).length;
  const total = st.files.length;
  const commit = $("#gitCommit");
  syncCommitBtn();
  commit.textContent = staged
    ? T("git.commit_staged", { n: staged })
    : total
      ? T("git.commit_all", { n: total })
      : T("git.commit");
}
function syncCommitBtn() {
  const st = gitp.status;
  $("#gitCommit").disabled = !st || !st.files.length || gitp.busy || !$("#gitMsg").value.trim();
}
const statusLetter = (f, staged) => (f.conflicted ? "!" : f.untracked ? "U" : staged ? f.staged : f.unstaged) || "";
function fileRow(repo, f, staged) {
  const row = el("li", "gf");
  const sel = gitp.sel;
  if (sel?.repo === repo.path && sel.file === f.path && sel.staged === staged) row.classList.add("sel");
  const letter = statusLetter(f, staged);
  const dir = f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/") + 1) : "";
  const chk = document.createElement("input");
  chk.type = "checkbox";
  chk.className = "gf-chk";
  chk.checked = staged;
  chk.title = staged ? T("git.unstage") : T("git.stage");
  chk.setAttribute("aria-label", `${chk.title} ${f.path}`);
  chk.onclick = (e) => e.stopPropagation();
  chk.onchange = () => gitAct(repo.path, staged ? "git_unstage" : "git_stage", [f.path]);
  row.append(chk, el("span", `gs s-${letter}`, letter));
  const name = el("span", "gn");
  name.append(el("b", "", f.path.slice(dir.length)), el("small", "", dir));
  row.append(name);
  const filePath = () => `${(repo.status.root || repo.path).replace(/\/+$/, "")}/${f.path}`;
  const reveal = el("button", "icon-btn sm reveal");
  reveal.append(svgIcon("folder"));
  reveal.title = T("reveal.file");
  reveal.setAttribute("aria-label", `${reveal.title} ${f.path}`);
  reveal.onclick = (e) => {
    e.stopPropagation();
    revealPath(filePath());
  };
  row.append(reveal);
  const canDiscard = !staged && !f.conflicted;
  if (canDiscard) row.append(discardButton(repo, f));
  row.oncontextmenu = (e) => {
    e.preventDefault();
    const items = [
      [T("reveal.file"), "", () => revealPath(filePath()), "file"],
      [T("folder.copy_path"), "", () => copyText(filePath(), T("copy.path")), "copy"],
    ];
    if (canDiscard) items.push([discardLabel(f), "", () => discardFile(repo, f), "trash"]);
    showMenu(items, null, e.clientX, e.clientY);
  };
  row.title = f.orig_path ? `${f.orig_path} → ${f.path}` : f.path;
  row.onclick = () => {
    setActive(repo.path);
    gitp.sel = { repo: repo.path, file: f.path, staged };
    renderRepos();
    showDiff();
  };
  return row;
}
const discardLabel = (f) => T(f.untracked ? "git.delete" : "git.discard");
/** Delete a new file, or put a changed one back as it was, once confirmed: there is no undo. */
async function discardFile(repo, f) {
  const text = T(f.untracked ? "git.delete_confirm" : "git.discard_confirm", { file: f.path });
  if (!(await confirmAction(text, discardLabel(f)))) return;
  gitAct(repo.path, "git_discard", [f.path], { untracked: f.untracked });
}
function discardButton(repo, f) {
  const btn = el("button", "icon-btn sm discard");
  btn.append(svgIcon(f.untracked ? "trash" : "undo"));
  btn.title = discardLabel(f);
  btn.setAttribute("aria-label", `${btn.title} ${f.path}`);
  btn.onclick = (e) => {
    e.stopPropagation();
    discardFile(repo, f);
  };
  return btn;
}
/** "Staged" or "Changes" of a repository: title, count, and its all-at-once button. */
function fileSection(repo, title, files, staged) {
  const head = el("div", "git-sec");
  const all = el("button", "btn sm", staged ? T("git.unstage_all") : T("git.stage_all"));
  all.onclick = () =>
    gitAct(
      repo.path,
      staged ? "git_unstage" : "git_stage",
      files.map((f) => f.path),
    );
  head.append(el("span", "", title), el("span", "gc", files.length), all);
  const list = el("ul", "git-list");
  list.append(...files.map((f) => fileRow(repo, f, staged)));
  return [head, list];
}
function commitRow(repo, c) {
  const row = el("li", "gf gc-item");
  const sel = gitp.sel;
  if (sel?.repo === repo.path && sel.commit?.hash === c.hash) row.classList.add("sel");
  row.append(el("span", "gch mono", c.short));
  const name = el("span", "gn");
  name.append(el("b", "", c.subject));
  row.append(name);
  row.title = `${c.short} (${c.date}) — ${c.subject}`;
  row.onclick = () => {
    setActive(repo.path);
    gitp.sel = { repo: repo.path, commit: c };
    renderRepos();
    showDiff();
  };
  return row;
}
function commitSection(repo, commits) {
  const head = el("div", "git-sec");
  head.append(el("span", "", T("git.outgoing")), el("span", "gc", commits.length));
  const list = el("ul", "git-list");
  list.append(...commits.map((c) => commitRow(repo, c)));
  return [head, list];
}
const repoBusy = (r) => r.status.files.length > 0 || r.status.ahead > 0;
/** One repository: its head (name, branch, ↑↓, changes), then its files when unfolded. */
function repoSection(repo) {
  const st = repo.status;
  const active = repo.path === gitp.path;
  const open = gitp.open.has(repo.path) ? gitp.open.get(repo.path) : st.files.length > 0 || st.ahead > 0 || active;
  const sec = el("section", `git-repo${active ? " active" : ""}`);
  const head = el("button", "git-repo-head");
  head.append(
    el("span", "chev", open ? "▾" : "▸"),
    el("span", "rn", baseName(st.root || repo.path)),
    el("span", "rb", `⎇ ${st.branch || st.head || ""}`),
  );
  const sync = [st.ahead && `↑${st.ahead}`, st.behind && `↓${st.behind}`].filter(Boolean).join(" ");
  if (sync) head.append(el("span", "rs", sync));
  if (st.files.length) head.append(el("span", "rc", st.files.length));
  head.title = st.root || repo.path;
  head.setAttribute("aria-expanded", String(open));
  // Every click folds or unfolds it, and picks it for the commit box.
  head.onclick = () => {
    gitp.open.set(repo.path, !open);
    if (!active) setActive(repo.path);
    renderRepos();
  };
  const dir = st.root || repo.path;
  head.oncontextmenu = (e) => {
    e.preventDefault();
    showMenu(
      [
        [T("editor.open"), "", () => openInEditor(dir), "code"],
        [T("reveal.folder"), "", () => openFolder(dir), "folder"],
        [T("folder.terminal"), "", () => openTerminalIn(dir), "terminal"],
        [T("folder.copy_path"), "", () => copyText(dir, T("copy.path")), "copy"],
      ],
      null,
      e.clientX,
      e.clientY,
    );
  };
  sec.append(head);
  if (!open) return sec;
  const body = el("div", "git-repo-body");
  const staged = st.files.filter((f) => f.staged);
  const changes = st.files.filter((f) => f.unstaged || f.untracked || f.conflicted);
  const outgoing = st.outgoing || [];
  if (staged.length) body.append(...fileSection(repo, T("git.staged"), staged, true));
  if (changes.length) body.append(...fileSection(repo, T("git.changes"), changes, false));
  if (outgoing.length) body.append(...commitSection(repo, outgoing));
  if (!st.files.length && !outgoing.length) body.append(el("p", "hint", T("git.empty")));
  sec.append(body);
  return sec;
}
/** Folders checked by git_refused: { setting, at }, asked again after GIT_REFUSED_TTL. */
const gitRefused = new Map();
const GIT_REFUSED_TTL = 15000;
/** A repository whose own settings run a command is one Odesk runs no git in (see git_refused):
 * it says so, and what to do, rather than "no repository". */
function showRefused(box, folders) {
  const fresh = (f) => Date.now() - (gitRefused.get(f)?.at || 0) < GIT_REFUSED_TTL;
  const show = () => {
    const dir = folders.find((f) => gitRefused.get(f)?.setting);
    if (!dir || gitp.repos.length || !box.isConnected) return;
    const { setting } = gitRefused.get(dir);
    box.replaceChildren(el("p", "hint", T("git.refused", { dir: baseName(dir), setting })));
  };
  const stale = folders.filter((f) => !fresh(f));
  if (!stale.length) return show();
  stale.forEach((f) => gitRefused.set(f, { setting: gitRefused.get(f)?.setting || null, at: Date.now() }));
  Promise.all(
    stale.map((path) =>
      invoke("git_refused", { path })
        .catch(() => null)
        .then((setting) => gitRefused.set(path, { setting, at: Date.now() })),
    ),
  ).then(show);
}
/** The repositories: the conversation's own first, then those with changes or commits to push;
 * the clean ones behind a "+ N clean". */
function renderRepos() {
  const box = $("#gitRepos");
  const repos = gitp.repos;
  if (!repos.length) {
    const folders = dockFolders();
    const key = !folders.length ? "git.no_conv" : folders.every((f) => gitCache.has(f)) ? "git.no_repo" : "git.running";
    box.replaceChildren(el("p", "hint", T(key)));
    if (key === "git.no_repo") showRefused(box, folders);
    return;
  }
  const [first, ...rest] = repos;
  const busy = rest.filter(repoBusy);
  const clean = rest.filter((r) => !repoBusy(r));
  const shownClean = gitp.showClean ? clean : clean.filter((r) => r.path === gitp.path);
  const items = [first, ...busy, ...shownClean].map(repoSection);
  const hidden = clean.length - shownClean.length;
  if (hidden || (gitp.showClean && clean.length)) {
    const more = el("button", "git-more", hidden ? T("git.more_clean", { n: hidden }) : T("git.less_clean"));
    more.onclick = () => {
      gitp.showClean = !gitp.showClean;
      renderRepos();
    };
    items.push(more);
  }
  box.replaceChildren(...items);
}
/** The diff of the picked file, beside the repositories. */
async function showDiff() {
  const s = gitp.sel;
  if (!s) return;
  const panel = $("#gitPanel");
  if (!panel.classList.contains("diff-open")) {
    panel.classList.add("diff-open");
    $("#gitDiffWrap").hidden = false;
    applyGitWidth();
  }
  if (s.commit) {
    $("#gitDiffName").textContent = `${baseName(s.repo)} · ${s.commit.short} · ${s.commit.subject}`;
    $("#gitDiffName").title = `${s.commit.hash} — ${s.commit.subject}`;
  } else {
    $("#gitDiffName").textContent = `${baseName(s.repo)} · ${s.file}${s.staged ? ` · ${T("git.staged")}` : ""}`;
    $("#gitDiffName").title = `${s.repo}/${s.file}`;
  }
  let text;
  try {
    text = s.commit
      ? await invoke("git_commit_diff", { path: s.repo, hash: s.commit.hash })
      : await invoke("git_diff", { path: s.repo, file: s.file, staged: s.staged });
  } catch (e) {
    text = String(e);
  }
  if (gitp.sel !== s) return;
  const lines = text.split("\n").map((l) => {
    const cls = l.startsWith("@@")
      ? "dh"
      : l.startsWith("+") && !l.startsWith("+++")
        ? "da"
        : l.startsWith("-") && !l.startsWith("---")
          ? "dd"
          : l.startsWith("diff ") || l.startsWith("index ") || l.startsWith("+++") || l.startsWith("---")
            ? "dm"
            : "";
    return el("span", `dl ${cls}`, l || " ");
  });
  $("#gitDiff").replaceChildren(...lines);
}
function closeDiff() {
  gitp.sel = null;
  const panel = $("#gitPanel");
  if (!panel.classList.contains("diff-open")) return;
  panel.classList.remove("diff-open", "diff-max");
  $("#gitDiffWrap").hidden = true;
  $("#gitDiff").replaceChildren();
  applyGitWidth();
}
async function gitAct(path, cmd, files, extra = {}) {
  try {
    await call(cmd, { path, files, ...extra });
  } catch {
    return;
  }
  gitReadAt.delete(path);
  await gitRefresh();
  requestGitInfo(true);
}
/** The end of a command's output, as a terminal shows it (progress lines rewritten by \r). */
const lastLines = (s, n = 6) =>
  stripAnsi(s || "")
    .split("\n")
    .map((l) => l.split("\r").filter(Boolean).pop() || "")
    .filter((l) => l.trim())
    .slice(-n)
    .join("\n");
/** The shell line of a commit, push or fetch for the repository of `path`, as the panel's buttons
 * run it: written by the backend, which refuses a repository whose settings run a command and
 * confines the commit and the hooks (git's jail). Rejects, with the reason toasted, when refused. */
const gitScript = (cmd, path, { message = "" } = {}) => call("git_script", { path, cmd, message });
/** The header's Push can send another repository than the one the panel shows: named then. */
const gitOutWhich = (path) => ((gitp.path || gitp.root) === path ? "" : `${baseName(path)} · `);
/** The box under the panel's buttons while `cmd` runs in `path`: a light runs round it. */
function gitOutRunning(cmd, path) {
  const out = $("#gitOut");
  out.hidden = false;
  out.className = "git-out running";
  out.textContent = gitOutWhich(path) + T(cmd === "git_push" ? "git.push_checking" : "git.running");
}
/** How it ended, in the same box. The Output panel already holds what git said: one line here, the
 * tail only for a fetch that failed, as the panel stays closed for it. */
function gitOutDone(cmd, path, res, ran) {
  const out = $("#gitOut");
  out.hidden = false;
  out.className = `git-out ${res.ok ? "ok" : "ko"}`;
  const verdict = res.ok ? T("git.done") : T("git.failed");
  const tail = cmd === "git_fetch" && !res.ok ? `${lastLines(res.output)}\n` : "";
  out.textContent = `${tail}${gitOutWhich(path)}${verdict} ${T("git.see_output")}`;
  if (!res.ok && ran && cmd !== "git_fetch") offerFix(out, cmd, path, res.output);
}
/** The panel's own runs under way, and the last run started: the box tells about that one. */
let gitRuns = 0;
let gitLastRun = 0;
/** Commit / push / fetch, in the Output panel: git and its hooks write there as they run, and
 * may ask (a passphrase); the end of it shows under the buttons, or in a toast for the header's
 * Push when they are not on screen. */
async function gitRun(cmd, extra = {}, path = gitp.path) {
  const isPush = cmd === "git_push";
  if (!path || (isPush && pushing.has(path))) return;
  const run = ++gitLastRun;
  // A push of another repository leaves the panel's buttons alone.
  const own = path === gitp.path;
  if (own) gitp.busy = ++gitRuns > 0;
  if (isPush) pushing.add(path);
  if (dockOpen()) renderGitHead();
  updateGitButton();
  gitOutRunning(cmd, path);
  // The Output panel stays closed: it opens on a click, a failure, or a question (runOut).
  const script = await gitScript(cmd, path, extra).catch(() => null);
  const res = script
    ? await runOut({ title: T(`hist.${cmd}`), label: GIT_CMDS[cmd], script, cwd: path })
    : { ok: false, output: "" };
  if (own) gitp.busy = --gitRuns > 0;
  if (isPush) pushing.delete(path);
  const last = run === gitLastRun;
  if (last) gitOutDone(cmd, path, res, !!script);
  if (isPush && !(last && $("#gitOut").checkVisibility())) {
    if (res.ok) toast(T("git.pushed"));
    else toast(T("git.push_failed"), true, "", script ? fixButton(cmd, path, res.output, "toast-copy") : null);
  }
  if (res.ok && cmd === "git_commit") $("#gitMsg").value = "";
  gitReadAt.delete(path);
  if (dockOpen()) await gitRefresh();
  requestGitInfo(true);
  updateGitButton();
}
$("#gitWtSel").onchange = (e) => switchWorktree(e.target.value);
$("#gitWtClean").onclick = cleanWorktrees;
$("#gitOut").onclick = $("#prOut").onclick = () => showBp("out");
const GIT_CMDS = {
  git_commit: "git commit -F -",
  git_push: "git push",
  git_fetch: "git fetch --prune",
  git_pull: "git pull --ff-only",
};
const FIX_PROMPTS = {
  git_commit: "git.fix_prompt_commit",
  git_push: "git.fix_prompt_push",
  git_pull: "git.fix_prompt_pull",
};
/** The open conversation, when it runs and works in the repository at `path`: the one that can
 * fix what went wrong there. */
function fixTarget(path) {
  const cur = state.current;
  const t = cur && !cur.task ? state.terms.get(cur.key) : null;
  if (!t?.alive || !path) return null;
  const within = (a, b) => a === b || a.startsWith(`${b}/`);
  const folders = [...convFolders(), ...convRepos()];
  return folders.some((f) => within(path, f) || within(f, path)) ? { cur, t } : null;
}
/** The "ask the AI to fix it" button of a failed commit or push, when a conversation can. */
function fixButton(cmd, path, output, cls = "btn sm git-fix") {
  if (!fixTarget(path)) return null;
  const btn = el("button", cls, T("git.fix"));
  btn.type = "button";
  btn.onclick = (e) => {
    e.stopPropagation();
    btn.disabled = true;
    askAiToFix(cmd, path, output);
  };
  return btn;
}
function offerFix(out, cmd, path, output) {
  const btn = fixButton(cmd, path, output);
  if (btn) out.append(btn);
}
/** Hand a failed commit or push to the conversation: what git said goes to a file in the
 * repository's git folder (never committed), and the agent is asked to fix it and run it again. */
async function askAiToFix(cmd, path, output) {
  const target = fixTarget(path);
  if (!target) return toast(T("git.fix_unavailable"), true);
  let file;
  try {
    file = await invoke("write_git_log", { repo: path, cmd, output: stripAnsi(output || "") });
  } catch (e) {
    return toastError(e);
  }
  const id = safeKey(target.t.respawnKey || target.cur.key);
  const prompt = T(FIX_PROMPTS[cmd], { file });
  await invoke("pty_write", { id, data: prompt }).catch(() => {});
  setTimeout(() => invoke("pty_write", { id, data: "\r" }).catch(() => {}), 150);
  target.t.term.focus();
  toast(T("git.fix_sent"));
}
/** The header's Push: the panel's own, so that both show the same. */
const pushRepo = (path) => gitRun("git_push", {}, path);
/** Push the open conversation's folder, or pick one repo when several have commits to push. */
async function quickPush(e) {
  // The click would reach the document, whose handler closes the menu opened here.
  e?.stopPropagation();
  // The AI may have moved to another worktree since the button was drawn: pushing what it
  // showed would send the wrong branch. The button now says the new one; the user clicks again.
  if (await refreshLiveCwd())
    return toast(T("git.push_moved", { branch: gitCache.get(curCwd())?.branch || baseName(curCwd()) }));
  const ahead = foldersToPush();
  if (convRepos().length <= 1) return pushRepo(ahead[0]?.path || curCwd());
  if (ahead.length === 1) return pushRepo(ahead[0].path);
  if (!ahead.length) return;
  showMenu(
    ahead.map((f) => [
      `${baseName(f.path)}  ${f.publish ? `${T("git.publish_short")} ` : ""}${f.n ? `↑${f.n}` : ""}`,
      shortPath(f.path),
      () => pushRepo(f.path),
      "arrow-up",
    ]),
    $("#quickPush"),
  );
}
$("#quickPush").onclick = quickPush;
/** AI-written commit message, by an AI without any tool (odev.rs). */
$("#gitGen").onclick = async () => {
  const btn = $("#gitGen");
  btn.disabled = true;
  btn.classList.add("busy");
  btn.title = T("git.gen_running");
  try {
    const r = await invoke("generate_commit_message", { path: gitp.path });
    $("#gitMsg").value = r.message;
    logRun({ title: T("hist.commit_msg"), command: r.command, cwd: gitp.path, ok: true, output: r.output });
    renderGitHead();
  } catch (e) {
    toastError(e);
    logRun({
      title: T("hist.commit_msg"),
      command: "odev ai --headless …",
      cwd: gitp.path,
      ok: false,
      output: String(e),
    });
  } finally {
    btn.disabled = false;
    btn.classList.remove("busy");
    btn.title = T("git.gen");
  }
};
/** Show a folder, or a file selected in its folder, in the file manager. */
async function revealPath(path) {
  if (!path) return;
  try {
    await call("reveal_path", { path });
  } catch {
    /* toast shown */
  }
}
/** Open a folder with the command of Settings → Advanced, else in the file manager. */
async function openFolder(dir) {
  const tpl = (state.prefs.folderCmd || "").trim();
  if (!dir || !tpl) return revealPath(dir);
  try {
    const command = await call("open_detached", {
      kind: "folder",
      template: tpl,
      vals: { dir },
      cwd: dir,
      lang: getLang(),
    });
    logRun({ title: T("hist.folder"), command, cwd: dir, ok: true, output: "" });
  } catch (e) {
    logRun({ title: T("hist.folder"), command: tpl, cwd: dir, ok: false, output: String(e) });
  }
}
/** A shell on this machine in `dir`, in the bottom panel: for what the conversation cannot do. */
function openTerminalIn(dir) {
  openBpTerm(dir);
}
/** Where a terminal opens: the open conversation's folder (a chat's too, before its record
 * exists), else the window's project; never the home folder by default. */
const termDir = () => curCwd() || chats.get(state.current?.key)?.cwd || PROJECT || "";

// ------------------------------------------------------------------ bottom panel
// Under the conversation's terminal, as in VS Code: Output, a terminal on this machine where
// what Odesk runs for the user (push, fetch, commit and its hooks) writes live and may ask
// (an SSH passphrase, a key to touch), and shells, one tab each. Ctrl+J shows or hides it; it
// shows by itself when a command fails or waits for an answer.
// The exit status a command run in Output prints as it ends.
// eslint-disable-next-line no-control-regex
const EXIT_OSC = /\x1b\]7770;(\d+)\x07/g;
const bp = { tab: "out", out: null, terms: [], jobs: [], run: null, queue: Promise.resolve(), seq: 0, sbTimer: null };
const bpOpen = () => !$("#bpanel").hidden;
/** What was last clicked or given the focus: tells where the user was once the focus is nowhere (its
 * button redrawn, its terminal hidden). */
let lastUsed = null;
for (const type of ["focusin", "pointerdown"]) document.addEventListener(type, (e) => (lastUsed = e.target), true);
/** The bottom panel's terminal on screen when the user is in that panel, else null: what they type or
 * paste next is for it, never for the conversation above. */
function bpInUse() {
  if (!bpOpen()) return null;
  const at = document.activeElement;
  // .bp-tab: a tab clicked is redrawn, the one clicked no longer in the page.
  const used = at && at !== document.body ? at : lastUsed;
  if (!used?.closest?.("#bpanel, .bp-tab")) return null;
  return [bp.out, ...bp.terms].find((t) => t?.key === bp.tab) || null;
}
const BP_H = 220;
function applyBpHeight() {
  const h = Math.min(window.innerHeight - 220, Math.max(90, state.prefs.bpHeight || BP_H));
  document.documentElement.style.setProperty("--bp-h", `${h}px`);
}
/** A terminal of the panel: fitted to its box whenever the box changes size. */
function bpTerminal(key) {
  // xterm measures its characters as it opens: in a panel still hidden (no layout) it would
  // measure nothing. Opened in the panel laid out off screen, then put back as it was.
  const panel = $("#bpanel");
  const wasHidden = panel.hidden;
  if (wasHidden) {
    panel.style.cssText = "position:fixed;left:-10000px;top:0;width:800px;visibility:hidden";
    panel.hidden = false;
  }
  const { term, fit, box } = createTerminal($("#bpBody"));
  if (wasHidden) {
    panel.hidden = true;
    panel.style.cssText = "";
  }
  box.hidden = true;
  new ResizeObserver(() => !box.hidden && fit.fit()).observe(box);
  box.addEventListener("contextmenu", async (e) => {
    e.preventDefault();
    e.stopPropagation();
    const sel = term.getSelection() || box.rightSel;
    const link = linkEntries(box.hoverLink);
    const picked =
      link.length || !sel ? link : await pickedEntries(sel, null, bp.terms.find((x) => x.key === key)?.cwd);
    showMenu(
      [
        ...picked,
        sel && [T("term.copy"), "", () => copyText(sel, T("copy.done")), "copy"],
        sel && [T("term.run"), "", () => runSelection(sel), "play"],
        // The menu took the focus: back to the terminal, or Enter would go nowhere until a click.
        key !== "out" && [
          T("term.paste"),
          "",
          () =>
            readClip().then((c) => {
              if (c.text) term.paste(c.text);
              term.focus();
            }),
          "paste",
        ],
        [T("term.select_all"), "", () => (term.selectAll(), term.focus()), "select"],
        key === "out" && "-",
        key === "out" && [T("bp.clear"), "", () => term.clear(), "eraser"],
      ],
      null,
      e.clientX,
      e.clientY,
    );
  });
  return { key, term, fit, box };
}
/** The Output terminal, made the first time something is written there. */
function outTerm() {
  if (bp.out) return bp.out;
  bp.out = bpTerminal("out");
  const { term } = bp.out;
  // Typing goes to the command running, to answer it.
  term.onData((data) => bp.run && invoke("pty_write", { id: bp.run.id, data }).catch(() => {}));
  term.onResize(({ cols, rows }) => bp.run && invoke("pty_resize", { id: bp.run.id, cols, rows }).catch(() => {}));
  term.write(`\x1b[90m${T("bp.out_hint")}\x1b[0m\r\n`);
  return bp.out;
}
function renderBpTabs() {
  const tabs = [
    { key: "out", name: T("bp.out"), busy: !!bp.run },
    ...bp.terms.map((t) => ({ key: t.key, name: t.name, title: t.cwd, ended: !t.alive, busy: t.busy, close: true })),
  ];
  const bar = $("#bpTabs");
  bar.replaceChildren(
    ...tabs.map((x) => {
      const b = el("button", `bp-tab${x.key === bp.tab ? " on" : ""}${x.ended ? " ended" : ""}`);
      b.role = "tab";
      b.setAttribute("aria-selected", String(x.key === bp.tab));
      if (x.busy) b.append(el("span", "bp-dot"));
      b.append(el("span", "", x.name));
      if (x.title) b.title = x.title;
      if (x.close) {
        const c = el("span", "bp-x", "×");
        c.title = T("bp.close");
        c.onclick = (e) => {
          e.stopPropagation();
          askCloseBpTerm(x.key);
        };
        b.append(c);
        b.onauxclick = (e) => e.button === 1 && askCloseBpTerm(x.key);
      }
      b.onclick = () => showBp(x.key).term.focus();
      return b;
    }),
  );
  requestAnimationFrame(() => updateStripFades(bar));
  $(".bp-tab.on", bar)?.scrollIntoView({ block: "nearest", inline: "nearest" });
}
/** Show the panel on tab `tab`: "out", or a terminal's key. */
function showBp(tab = bp.tab) {
  if (tab === "out" || !bp.terms.some((t) => t.key === tab)) tab = "out";
  if (tab === "out") outTerm();
  const inUse = bpInUse();
  bp.tab = tab;
  applyBpHeight();
  $("#bpanel").hidden = false;
  const all = [bp.out, ...bp.terms].filter(Boolean);
  all.forEach((t) => (t.box.hidden = t.key !== tab));
  renderBpTabs();
  // Failed or done: the status bar has said it, the panel now shows it.
  if (tab === "out" && !bp.run) setSbOut(null);
  const cur = all.find((t) => t.key === tab);
  // The terminal typed in is now hidden, its focus lost: the one shown takes it.
  if (inUse) cur?.term.focus();
  requestAnimationFrame(() => cur?.fit.fit());
  return cur;
}
function hideBp() {
  // fit() puts the terminal back where the reader left it, even if focusing it before layout
  // settles made WebKitGTK scroll .xterm-viewport to the top, where the helper textarea sits.
  const cur = state.terms.get(state.current?.key);
  $("#bpanel").hidden = true;
  if (!cur) return;
  requestAnimationFrame(() => {
    cur.fit.fit();
    focusKeepScroll(cur.term);
  });
}
const toggleBp = () => (bpOpen() ? hideBp() : showBp());
/** The status bar's word on the last command: running, failed (until looked at), or done; null: nothing new. */
function setSbOut(s) {
  const b = $("#sbOut");
  clearTimeout(bp.sbTimer);
  // Said, or seen: the button stays, for how the last ones went to be found again.
  b.hidden = !bp.jobs.length;
  b.classList.toggle("err", s?.state === "ko");
  b.title = T("run.jobs_tip");
  b.textContent = T("run.jobs");
  if (!s) return;
  const next = s.state === "run" ? bp.jobs.filter((j) => j.state === "wait").length : 0;
  b.textContent = `${s.state === "run" ? "⟳" : s.state === "ok" ? "✓" : "✗"} ${s.label}${next ? ` · ${T("run.more", { n: next })}` : ""}`;
  if (s.cwd) b.title = `${shortPath(s.cwd)}\n${b.title}`;
  if (s.state === "ok") bp.sbTimer = setTimeout(() => setSbOut(null), 5000);
}
const JOBS_KEPT = 5;
/** A command of the Output panel, listed in the Commands window from the moment it is asked for: they
 * run one after the other. The last ones ended stay listed, to see how they went. */
function addJob(job) {
  bp.jobs.push(job);
  const ended = bp.jobs.filter((j) => j.state === "ok" || j.state === "ko");
  const old = new Set(ended.slice(0, -JOBS_KEPT));
  bp.jobs = bp.jobs.filter((j) => !old.has(j));
  return job;
}

/**
 * Run `script` (sh) in `cwd`, in the Output terminal, after the commands before it. Resolves to
 * { ok, output } once it ends: ok is its exit status, printed by the script itself as it ends
 * (OSC 7770), the terminal of a shell telling nothing of it.
 */
/** The output ends on a question waiting for an answer (`…passphrase for key 'x': `, `(yes/no)? `),
 * not on a progress line (`Compressing objects:  50% (14/28)`) or a hook still at work. */
const asksAnswer = (output) => /[:?]\s*$/.test(output.split(/[\r\n]/).pop());
function runOut({ title, label, script, cwd }) {
  const entry = addJob({ label, cwd, state: "wait", at: new Date() });
  const now = bp.jobs.find((j) => j.state === "run");
  if (now) setSbOut(now);
  const job = bp.queue.then(
    () =>
      new Promise((resolve) => {
        (async () => {
          const { term } = outTerm();
          const id = `out-${Date.now()}-${++bp.seq}`;
          term.write(`\r\n\x1b[1;36m$ ${label}\x1b[0m  \x1b[90m${shortPath(cwd)}\x1b[0m\r\n`);
          let output = "";
          let quiet;
          const un = [];
          bp.run = { id };
          Object.assign(entry, { state: "run", at: new Date() });
          setSbOut(entry);
          renderBpTabs();
          const finish = (ok, extra = "") => {
            clearTimeout(quiet);
            un.forEach((u) => u());
            // Ended: the PTY is let go of (its entry stays until killed).
            invoke("pty_kill", { id }).catch(() => {});
            if (extra) term.write(`\x1b[31m${extra}\x1b[0m\r\n`);
            term.write(ok ? `\x1b[32m✓ ${T("git.done")}\x1b[0m\r\n` : `\x1b[31m✗ ${T("git.failed")}\x1b[0m\r\n`);
            bp.run = null;
            renderBpTabs();
            Object.assign(entry, { state: ok ? "ok" : "ko", at: new Date(), asks: false });
            setSbOut(entry);
            // A failure is shown, not just said.
            if (!ok) showBp("out");
            else if (bpOpen() && bp.tab === "out") setSbOut(null);
            const clean = output.replace(EXIT_OSC, "");
            logRun({ title, command: label, cwd, ok, output: clean + extra, echo: false });
            resolve({ ok, output: clean + extra });
          };
          un.push(
            await listen(`pty-data-${id}`, (e) => {
              term.write(e.payload);
              output += e.payload;
              // Nothing more for a while after a question (a passphrase, a host key): show it.
              clearTimeout(quiet);
              entry.asks = false;
              quiet = setTimeout(() => {
                if (bp.run?.id !== id || !asksAnswer(output)) return;
                entry.asks = true;
                showBp("out").term.focus();
              }, 1500);
            }),
          );
          un.push(
            await listen(`pty-exit-${id}`, () => {
              const code = [...output.matchAll(EXIT_OSC)].pop()?.[1];
              finish(code === "0");
            }),
          );
          try {
            await invoke("pty_spawn_shell", {
              id,
              command: script,
              reportExit: true,
              cwd: cwd || null,
              cols: term.cols,
              rows: term.rows,
            });
          } catch (e) {
            finish(false, String(e));
          }
        })();
      }),
  );
  bp.queue = job.catch(() => {});
  return job;
}
/** A command Odesk ran another way (an editor, gh, odev ai…): written in Output, as it ended. */
function outBlock({ command, cwd, ok, output }) {
  const { term } = outTerm();
  term.write(`\r\n\x1b[1;36m$ ${command || ""}\x1b[0m  \x1b[90m${shortPath(cwd || "")}\x1b[0m\r\n`);
  const text = (output || "").replace(/\r?\n/g, "\r\n").trimEnd();
  if (text) term.write(`${text}\r\n`);
  if (ok === true) term.write(`\x1b[32m✓ ${T("git.done")}\x1b[0m\r\n`);
  if (ok === false) {
    term.write(`\x1b[31m✗ ${T("git.failed")}\x1b[0m\r\n`);
    setSbOut(addJob({ state: "ko", label: command || "", cwd, at: new Date() }));
  }
}

/** A command picked in a terminal's text, without the margin the program printed it with (the
 * first line may start at the selection, with none) nor a `$ ` prompt. Only the margin the lines
 * share goes: a heredoc keeps its own indentation and blank lines, its EOF ends up unindented. */
const commandOf = (sel) => {
  const lines = sel.split(/\r?\n/).map((l) => l.trimEnd());
  while (lines.length && !lines[0].trim()) lines.shift();
  while (lines.length && !lines.at(-1).trim()) lines.pop();
  if (!lines.length) return "";
  const rest = lines.slice(1).filter((l) => l.trim());
  const margin = rest.length ? Math.min(...rest.map((l) => l.length - l.trimStart().length)) : 0;
  return [lines[0].trimStart(), ...lines.slice(1).map((l) => l.slice(margin))]
    .map((l) => l.replace(/^\$\s+/, ""))
    .join("\n");
};
/** The selected text run as a command in a new shell of the panel, on this computer with the
 * user's own rights, not in the conversation's sandbox: asked first, the command shown in full. */
async function runSelection(sel) {
  const cmd = commandOf(sel);
  const dir = termDir();
  if (!cmd) return;
  const where = shortPath(dir) || "~";
  const open = await idleBpTerm(dir);
  const question = T(open ? "term.run_confirm_open" : "term.run_confirm", { where });
  const note = `${T("term.run_edit")} ${T("term.run_warn")}`;
  const run = await confirmCommand(question, T("term.run_ok"), { cmd, note });
  if (!run) return;
  // Checked again: a command may have started there while the question was open.
  const still = open && (await idleBpTerm(dir)) === open;
  if (!still) return openBpTerm(dir, run);
  showBp(open.key);
  invoke("pty_write", { id: open.key, data: `${run}\r` }).then(
    () => toast(T("term.run_sent")),
    (e) => toast(T("term.cmd_failed"), true, String(e)),
  );
  open.term.focus();
}
/** A shell of the panel already open in `dir` and waiting at its prompt (nothing running in
 * it, not moved to another folder), to run the next command in rather than open another one. */
async function idleBpTerm(dir) {
  if (!dir) return null;
  const same = (a) => (a || "").replace(/\/+$/, "") === dir.replace(/\/+$/, "");
  for (const t of bp.terms.filter((x) => x.alive && same(x.cwd))) {
    if (same(await invoke("pty_idle_cwd", { id: t.key }).catch(() => null))) return t;
  }
  return null;
}

/** A shell on this machine in `dir`, in a tab of the panel; `input`, if any, typed in it. */
async function openBpTerm(dir, input = "") {
  const key = `bt-${Date.now()}-${++bp.seq}`;
  const t = { ...bpTerminal(key), name: baseName(dir) || "~", cwd: dir, alive: true, un: [] };
  bp.terms.push(t);
  const { term } = t;
  term.onData((data) => t.alive && invoke("pty_write", { id: key, data }).catch(() => {}));
  term.onResize(({ cols, rows }) => invoke("pty_resize", { id: key, cols, rows }).catch(() => {}));
  t.un.push(await listen(`pty-data-${key}`, (e) => term.write(e.payload)));
  t.un.push(
    // The shell ended (exit, Ctrl+D): its tab goes with it, as in a terminal app.
    await listen(`pty-exit-${key}`, () => {
      t.alive = false;
      closeBpTerm(key);
    }),
  );
  showBp(key);
  t.fit.fit();
  try {
    await call("pty_spawn_shell", {
      id: key,
      command: 'exec "$SHELL" -i',
      cwd: dir || null,
      cols: term.cols,
      rows: term.rows,
    });
    // Waits in the terminal until the shell is ready to read it.
    if (input)
      invoke("pty_write", { id: key, data: `${input}\r` }).then(
        () => toast(T("term.run_sent")),
        (e) => toast(T("term.cmd_failed"), true, String(e)),
      );
    bpWatchBusy();
  } catch {
    term.write(`\x1b[31m${T("term.cmd_failed")}\x1b[0m\r\n`);
  }
  term.focus();
}
/** Closing a terminal stops what runs in it: asked first when a command is still running. */
async function askCloseBpTerm(key) {
  const t = bp.terms.find((x) => x.key === key);
  if (!t) return;
  await bpBusyRefresh();
  if (t.busy && !(await confirmAction(T("bp.close_busy", { name: t.name }), T("bp.close_stop")))) return;
  closeBpTerm(key);
}
/** Which shells of the panel have a command running (a server, a job): their tab shows a dot and
 * the status bar counts them, so a terminal hidden with the panel is not forgotten. */
async function bpBusyRefresh() {
  const alive = bp.terms.filter((t) => t.alive);
  const idle = await Promise.all(alive.map((t) => invoke("pty_idle_cwd", { id: t.key }).catch(() => "")));
  let changed = false;
  alive.forEach((t, i) => {
    const busy = idle[i] == null;
    changed ||= busy !== !!t.busy;
    t.busy = busy;
  });
  if (changed && bpOpen()) renderBpTabs();
  renderSbTerms();
}
const BP_BUSY_EVERY_MS = 3000;
function bpWatchBusy() {
  clearInterval(bp.busyTimer);
  bp.busyTimer = bp.terms.length ? setInterval(() => !document.hidden && bpBusyRefresh(), BP_BUSY_EVERY_MS) : 0;
  bpBusyRefresh();
}
/** The status bar's terminal button: how many shells are open and how many run a command. */
function renderSbTerms() {
  const b = $("#sbTerms");
  const n = bp.terms.length;
  b.hidden = !n;
  if (!n) return;
  const busy = bp.terms.filter((t) => t.alive && t.busy).length;
  b.textContent = `⌨ ${tn("sb.terms", n)}${busy ? ` · ${tn("sb.terms_busy", busy)}` : ""}`;
  b.classList.toggle("busy", !!busy);
}
function closeBpTerm(key) {
  const t = bp.terms.find((x) => x.key === key);
  if (!t) return;
  const inUse = bpInUse();
  t.un.forEach((u) => u());
  invoke("pty_kill", { id: key }).catch(() => {});
  setGpu(t.term, false);
  t.term.dispose();
  t.box.remove();
  bp.terms = bp.terms.filter((x) => x !== t);
  bpWatchBusy();
  // The last shell closed: the panel goes too, rather than stay open on the output.
  if (!bp.terms.length) hideBp();
  else if (bp.tab === key) {
    const next = showBp(bp.terms.at(-1).key);
    if (inUse) next.term.focus();
  } else renderBpTabs();
}
$("#bpNew").onclick = () => openBpTerm(termDir());
$("#bpHide").onclick = hideBp;
$("#bpResizer").addEventListener("pointerdown", (e) => {
  const r = e.currentTarget;
  e.preventDefault();
  r.setPointerCapture(e.pointerId);
  document.body.classList.add("resizing-v");
  const bottom = $("#bpanel").getBoundingClientRect().bottom;
  const move = perFrame((ev) => {
    state.prefs.bpHeight = Math.round(bottom - ev.clientY);
    applyBpHeight();
  });
  r.addEventListener("pointermove", move);
  r.addEventListener(
    "pointerup",
    () => {
      r.removeEventListener("pointermove", move);
      document.body.classList.remove("resizing-v");
      // After the last move still waiting for its frame.
      requestAnimationFrame(() => savePrefs());
    },
    { once: true },
  );
});
$("#bpResizer").ondblclick = () => {
  state.prefs.bpHeight = BP_H;
  applyBpHeight();
  savePrefs();
};
$("#bpResizer").onkeydown = (e) => {
  const step = e.key === "ArrowUp" ? 20 : e.key === "ArrowDown" ? -20 : 0;
  if (!step) return;
  state.prefs.bpHeight = (state.prefs.bpHeight || BP_H) + step;
  applyBpHeight();
  savePrefs();
};
/** Open a folder in the user's editor (Settings → Advanced, default `code {dir}`). */
async function openInEditor(dir) {
  if (!dir) return;
  const template = state.prefs.editorCmd || "code {dir}";
  try {
    const command = await call("open_detached", { kind: "editor", template, vals: { dir }, cwd: dir, lang: getLang() });
    logRun({ title: T("hist.editor"), command, cwd: dir, ok: true, output: "" });
  } catch (e) {
    logRun({ title: T("hist.editor"), command: template, cwd: dir, ok: false, output: String(e) });
  }
}

// ------------------------------------------------------------------ workspace files panel
// A tree: `roots` the conversation's folders, its own first, each opened in place. `dir` + `sub`
// is the folder picked last: files added or dropped go there, and its Drive link is shown.
const filesp = {
  dir: "",
  main: "",
  roots: [],
  sub: "",
  showHidden: false,
  open: new Set(), // "root\0relPath" of the folders shown open ("" for a root)
  kids: new Map(), // the same keys -> their items, or { error }
  sig: "",
  link: null,
  clashes: "{}", // the link's conflicts, as last drawn
  syncing: false,
  seq: 0,
  poll: 0,
  markSeq: 0,
  markRoots: [], // the folders whose Drive changes the Folder button tells
};
const fileKey = (root, rel) => `${root}\0${rel || ""}`;
const filesDockOpen = () => !$("#filesPanel").hidden;
// A solid page, coloured by kind (CSS .ftype-*), with a white glyph telling the kind apart.
const FILE_PAGE =
  '<path d="M14 2.5H6.5a2 2 0 0 0-2 2v15a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2V8z" fill="currentColor" stroke="none"/>' +
  '<path d="M14 2.5V8h5.5" stroke="#fff" stroke-opacity=".6" stroke-width="1.3"/>';
const FILE_LINES = '<path d="M8 12.5h8M8 15.5h8M8 18.5h5"/>';
const FILE_GLYPH = {
  sheet: '<rect x="7.5" y="11.5" width="9" height="7.5" rx=".6"/><path d="M7.5 15.2h9M11.5 11.5V19"/>',
  slides: '<rect x="7.5" y="12" width="9" height="6" rx=".6"/>',
  code: '<path d="M10 12.5l-2.3 2.8 2.3 2.8M14 12.5l2.3 2.8-2.3 2.8"/>',
  archive: '<path d="M12 4v1.5M12 7.5V9M12 11v1.5"/><rect x="10.3" y="14" width="3.4" height="4.5" rx=".6"/>',
  image: '<circle cx="9.6" cy="12.6" r="1.2"/><path d="M7.5 19l3.3-3.3 2 2 2.2-2.7 1.5 4"/>',
  video: '<path d="M10 12.2v5.6l4.6-2.8z" fill="#fff"/>',
  audio: '<path d="M10.5 18.5v-6l5-1.2v6"/><circle cx="9.5" cy="18.5" r="1.1"/><circle cx="14.5" cy="17.3" r="1.1"/>',
};
const FILE_FOLDER =
  '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill="currentColor" stroke="none"/>';
/** The coloured icon of a file of the files panel, by its kind (folder, pdf, sheet, doc, …). */
function fileTypeIcon(kind) {
  const glyph = FILE_GLYPH[kind] || FILE_LINES;
  const svg = svgIcon("file");
  svg.innerHTML = kind === "folder" ? FILE_FOLDER : `${FILE_PAGE}<g stroke="#fff" stroke-width="1.5">${glyph}</g>`;
  const e = el("span", `ic ftype ftype-${kind}`);
  e.append(svg);
  return e;
}
function formatFileSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
/** The Files button and its tab: their count is the folders the AI can open, its own included. */
function updateFilesButton() {
  const btn = $("#filesBtn");
  if (!btn) return;
  btn.disabled = wizVisible() || !!state.current.task;
  btn.classList.toggle("active", filesDockOpen());
  btn.setAttribute("aria-expanded", String(filesDockOpen()));
  const n = convFolders().length;
  $(".lbl", btn).textContent = T(n > 1 ? "files.btn_other" : "files.btn_one");
  const count = $("#filesCount");
  count.hidden = !n;
  count.textContent = String(n);
  // Plain while the conversation has its own folder only: nothing to look at.
  count.classList.toggle("soft", n < 2);
  showDriveDue();
}
/* The marks of the files: not sent, new, newer online… (marks.rs), read folder by folder. Drive
   itself is only asked now and then: when the folder is first shown, on Refresh, every 5 min. */
const MARKS_MS = 10 * 1000;
const MARKS_CLOSED_MS = 60 * 1000;
const DRIVE_LOOK_MS = 5 * 60 * 1000;
const fileMarks = new Map(); // folder -> { data, sig, own, whole, up, at, lookedAt, git, busy, again }
const MARK_RANK = { ignored: 0, new: 1, changed: 2, online: 3, clash: 4 };
// Drawn, not typed: at this size a font's own signs are neither centred nor of one weight.
const MARK_GLYPH = {
  new: '<path d="M6 3.2v5.6M3.2 6h5.6"/>',
  changed: '<path d="M3.6 8.4l.4-1.7 3.5-3.5 1.3 1.3-3.5 3.5z"/>',
  online: '<path d="M6 3v5.6M3.6 6.3L6 8.7l2.4-2.4"/>',
  clash: '<path d="M6 2.9v3.6M6 8.9v.1"/>',
  sent: '<path d="M3.3 6.2l1.9 1.9 3.5-3.9"/>',
};
const parentsOf = (path) => {
  const parts = path.split("/").slice(0, -1);
  return ["", ...parts.map((_, i) => parts.slice(0, i + 1).join("/"))];
};
/** `marks` (path -> mark) ready to look up: a file's own, a whole folder's, the main one inside a folder. */
function indexMarks(marks) {
  const own = new Map();
  const whole = new Map();
  const up = new Map();
  for (const [key, mark] of Object.entries(marks)) {
    const path = key.replace(/\/$/, "");
    own.set(path, mark);
    if (!key || key.endsWith("/")) whole.set(path, mark);
    if (mark === "ignored" || !key) continue;
    for (const p of parentsOf(path)) if (!(MARK_RANK[up.get(p)] >= MARK_RANK[mark])) up.set(p, mark);
  }
  return { own, whole, up };
}
/** The mark of `rel` ("" for the folder itself) in the conversation's folder `root`, if any. */
function fileMarkOf(root, rel, isDir) {
  const m = fileMarks.get(root);
  if (!m?.data) return "";
  const found = (isDir && m.up.get(rel)) || m.own.get(rel);
  if (found) return found;
  if (!rel) return m.data.allSent ? "sent" : "";
  const above = parentsOf(rel).find((p) => m.whole.has(p));
  if (above !== undefined) return m.whole.get(above);
  // git's own folder is followed by nothing: no promise about it.
  return m.data.known && !rel.split("/").includes(".git") ? "sent" : "";
}
/** The mark as a small badge on the corner of the row's icon; its meaning in the row's tip. */
function addFileMark(li, main, mark, isDir) {
  if (!mark) return;
  li.classList.add(`mark-${mark}`);
  const text = T(isDir && mark !== "ignored" ? `files.mark_dir_${mark}` : `files.mark_${mark}`);
  main.title = `${main.title}\n${text}`;
  const e = el("span", "file-mark");
  e.role = "img";
  e.setAttribute("aria-label", text);
  if (MARK_GLYPH[mark]) e.innerHTML = `<svg viewBox="0 0 12 12" aria-hidden="true">${MARK_GLYPH[mark]}</svg>`;
  $(".ftype", main).append(e);
}
async function loadFileMarks(root, withGit, online) {
  const m = fileMarks.get(root) || { at: 0, lookedAt: 0 };
  fileMarks.set(root, m);
  if (m.busy) {
    m.again = { withGit: withGit || m.again?.withGit, online: online || m.again?.online };
    return;
  }
  m.busy = true;
  if (online) m.lookedAt = Date.now();
  const data = await invoke("folder_marks", { dir: root, withGit, online }).catch(() => null);
  Object.assign(m, { busy: false, at: Date.now(), git: withGit });
  const again = m.again;
  m.again = null;
  if (again) return loadFileMarks(root, again.withGit, again.online);
  const sig = JSON.stringify(data);
  if (sig === m.sig) return;
  Object.assign(m, { sig, data }, indexMarks(data?.marks || {}));
  if (filesDockOpen()) renderFilesTree();
  showDriveState();
}
/** Read again the marks grown old; `force`: all of them, Drive included. Git's only while the panel shows them. */
async function refreshFileMarks(force = false) {
  const seq = ++filesp.markSeq;
  const { roots } = await filesRoots();
  if (seq !== filesp.markSeq) return;
  filesp.markRoots = roots;
  showDriveDue();
  if (filesp.syncing) return;
  const open = filesDockOpen();
  const now = Date.now();
  for (const root of roots) {
    const m = fileMarks.get(root);
    const old = !m || now - m.at > (open ? MARKS_MS : MARKS_CLOSED_MS) || (open && !m.git);
    const look = force || !m || now - m.lookedAt > DRIVE_LOOK_MS;
    if (old || look) loadFileMarks(root, open, look);
  }
}
const drivePending = (root) => fileMarks.get(root)?.data?.drive || null;
const driveDue = (p) => (p ? p.toSend + p.toGet + p.clashes : 0);
/** What a Sync would do, in a few words: "↑ 2 to send · ↓ 1 to get". */
function driveDueText(p) {
  const parts = [
    p.toSend && tn("drive.to_send", p.toSend),
    p.toGet && tn("drive.to_get", p.toGet),
    p.clashes && tn("drive.clash_count", p.clashes),
  ];
  return parts.filter(Boolean).join(" · ");
}
/** The dot of the Folder button: a linked folder waits for a Sync, even with the panel closed. */
function showDriveDue() {
  const due = filesp.markRoots.filter((r) => driveDue(drivePending(r)));
  const dot = $("#filesDue");
  dot.hidden = !due.length;
  const lines = due.map((r) => `${baseName(r)}: ${driveDueText(drivePending(r))}`);
  dot.title = due.length ? `${T("drive.due_tip")}\n${lines.join("\n")}` : "";
  dot.setAttribute("aria-label", dot.title);
}
function showDriveState() {
  showDriveDue();
  renderDriveHeld();
  if (filesp.syncing) return;
  const p = drivePending(filesp.dir);
  const meta = $("#filesDriveMeta");
  meta.textContent = driveMeta(filesp.link);
  meta.title = driveMetaTip(filesp.link, p);
  meta.classList.toggle("due", driveDue(p) > 0);
  $("#filesDriveSync").title = `${T("drive.sync_hint")} (${keyLabel(keysOfShortcut("sc.drive_sync"))})`;
  // Stands out while there is something to do, or while nobody knows.
  $("#filesDriveSync").classList.toggle("primary", !p || !p.checked || !!p.error || driveDue(p) > 0);
}
setInterval(() => !document.hidden && !filesDockOpen() && refreshFileMarks(), MARKS_CLOSED_MS);
function setFilesDock(open) {
  if (open && dockOpen()) setDock(false);
  if (open && agentsOpen()) setAgentsDock(false);
  const saved = snapshotTermScroll();
  $("#filesPanel").hidden = !open;
  document.body.classList.toggle("files-dock", open);
  clearInterval(filesp.poll);
  filesp.poll = open ? setInterval(() => !document.hidden && refreshFilesPanel(), 4000) : 0;
  if (!open) closeFilePreview();
  keepPanel();
  applyGitWidth(saved);
  if (open) refreshFilesPanel();
  updateFilesButton();
}
/* ---------------------------------------------------------------- agents
   The helpers a Claude, Antigravity or Copilot conversation sent to work in parallel (its subagents), read from
   their own records (subagents.rs), whether the conversation is a chat or a terminal: a button of the header
   counts those at work, its panel lists them and shows one whole (its task, its steps, its answer),
   live while it works. In a chat, each one's card in the thread opens it there too. */
const agentsp = { session: "", list: [], reading: "", readSig: "", seq: 0, readSeq: 0, tick: 0 };
/** The agent being read in each conversation, by its key. */
const agentsRead = new Map();
/** An agent left unfinished that has written nothing for so long is no longer at work. */
const AGENT_IDLE_MS = 10 * 60 * 1000;
const agentsOpen = () => !$("#agentsPanel").hidden;
/** The assistants whose helpers can be read. */
const AGENTS_CLIS = new Set(["claude", "agy", "copilot"]);
const agentsCli = () => chats.get(state.current?.key)?.agent || state.current?.session?.agent || "claude";
/** The record of the open conversation `key`, shown or not, and its assistant; null for none. */
function helpersRecord(key) {
  if (key === state.current?.key) {
    const session = agentsSession();
    return session ? { session, cli: agentsCli() } : null;
  }
  if (state.tasks.some((x) => x.key === key)) return null;
  const c = chats.get(key);
  const s = sessionOf(key);
  const cli = c?.agent || s?.agent || "claude";
  const session = c?.sessionId || c?.acp?.sessionId || s?.id;
  return session && AGENTS_CLIS.has(cli) ? { session, cli } : null;
}
/** The agents at work among `list`, with those sent beside them: how many they are, how many are over. */
function agentsBatch(list, t) {
  const awaited = list.filter((a) => agentState(a, t) === "run");
  // The ones over before the first of these started are another batch.
  const since = Math.min(...awaited.map((a) => a.started));
  const batch = list.filter((a) => awaited.includes(a) || a.updated >= since);
  return { awaited, total: batch.length, done: batch.filter((a) => a.finished).length };
}
/** "2 agents at work, 1 done", "" with none at work. */
function helpersText(t) {
  if (!t.helpers) return "";
  const done = t.helpersDone ? tn("run.helpers_done", t.helpersDone) : "";
  return [tn("run.helpers", t.helpers), done].filter(Boolean).join(", ");
}
/** How many agents of the conversation in `t` are at work: it is too, even once its answer is over. */
function helpersCount(t, list) {
  if (!t) return;
  const { awaited, done } = agentsBatch(list, t);
  t.helpers = awaited.length;
  t.helpersDone = done;
  renderSbConvs();
}
/** Counts them again for the conversation `key`, without showing them. */
async function helpersRefresh(key, t) {
  const record = helpersRecord(key);
  if (!record) return helpersCount(t, []);
  // Not read this time: what was known stays.
  const list = await invoke("session_agents", record).catch(() => null);
  if (Array.isArray(list)) helpersCount(t, list);
}
/** The conversations not shown, as long as they work or have agents that do. */
function helpersElsewhere() {
  for (const [key, t] of state.terms)
    if (key !== state.current?.key && t.alive && (t.helpers || t.working)) void helpersRefresh(key, t);
}
/** The record of the conversation shown, "" for none (a task, another assistant, not started). */
function agentsSession() {
  const cur = state.current;
  if (!cur || cur.task || !AGENTS_CLIS.has(agentsCli())) return "";
  const c = chats.get(cur.key);
  return c?.sessionId || c?.acp?.sessionId || cur.session?.id || "";
}
/** run (at work), done, or stopped (its conversation ended, or it went quiet). */
function agentState(a, t = state.terms.get(state.current?.key)) {
  if (a.finished) return "done";
  return t?.alive && Date.now() - a.updated < AGENT_IDLE_MS ? "run" : "stopped";
}
const agentsRunning = () => agentsp.list.filter((a) => agentState(a) === "run").length;
function agentDuration(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return T("agents.secs", { n: s });
  if (s < 3600) return T("agents.mins", { n: Math.round(s / 60) });
  return T("agents.hours", { n: Math.round(s / 360) / 10 });
}
/** "for 2 min" while at work, "in 5 min" once over. */
function agentWhen(a, st) {
  if (!a.started) return "";
  const end = st === "run" ? Date.now() : a.updated;
  return T(st === "run" ? "agents.since" : "agents.took", { d: agentDuration(end - a.started) });
}
async function agentsRefresh() {
  const session = agentsSession();
  const t = state.terms.get(state.current?.key);
  const seq = ++agentsp.seq;
  const list = session ? await invoke("session_agents", { session, cli: agentsCli() }).catch(() => []) : [];
  if (seq !== agentsp.seq) return;
  if (session !== agentsp.session) agentsp.reading = agentsRead.get(state.current?.key) || "";
  agentsp.session = session;
  agentsp.list = list;
  helpersCount(t, list);
  agentsDraw();
}
/** The conversation shown changed: its agents, not the last one's. */
function agentsSwitched() {
  if (agentsSession() === agentsp.session) return;
  agentsp.list = [];
  agentsp.reading = "";
  agentsDraw();
  void agentsRefresh();
}
/** Soon after an agent was launched: its record is written as it starts. */
function agentsSoon() {
  clearTimeout(agentsp.soon);
  agentsp.soon = setTimeout(() => void agentsRefresh(), 1500);
}
/** Every 3 s while one is at work or the panel is open, every 12 s otherwise. */
function agentsTick() {
  if (document.hidden) return;
  agentsp.tick += 1;
  if (agentsp.tick % 4 === 0) helpersElsewhere();
  const c = chats.get(state.current?.key);
  if (agentsOpen() || agentsRunning() || c?.busy || agentsp.tick % 4 === 0) void agentsRefresh();
}
setInterval(agentsTick, 3000);
function agentsDraw() {
  updateAgentsButton();
  agentsSyncChat();
  if (!agentsOpen()) return;
  if (agentsp.reading) void agentRead(agentsp.reading);
  else agentsDrawList();
}
function updateAgentsButton() {
  const btn = $("#agentsBtn");
  const n = agentsp.list.length;
  const running = agentsRunning();
  btn.hidden = !n && !agentsOpen();
  btn.classList.toggle("active", agentsOpen());
  btn.setAttribute("aria-expanded", String(agentsOpen()));
  const count = $("#agentsCount");
  count.hidden = !n;
  count.textContent = String(running || n);
  count.classList.toggle("live", !!running);
  count.classList.toggle("soft", !running);
  btn.title = n ? `${T("agents.tip")}\n${T("agents.count_tip", { n: running, total: n })}` : T("agents.tip");
}
function setAgentsDock(open) {
  if (open && dockOpen()) setDock(false);
  if (open && filesDockOpen()) setFilesDock(false);
  const saved = snapshotTermScroll();
  $("#agentsPanel").hidden = !open;
  document.body.classList.toggle("agents-dock", open);
  keepPanel();
  applyGitWidth(saved);
  agentsp.readSig = "";
  if (open) agentsDraw();
  updateAgentsButton();
}
/** Opens the panel on agent `id`, its whole work. */
function agentOpen(id) {
  agentsp.reading = id;
  agentsRead.set(state.current?.key, id);
  agentsp.readSig = "";
  if (agentsOpen()) agentsDraw();
  else setAgentsDock(true);
}
function agentsBackToList() {
  agentsp.reading = "";
  agentsRead.delete(state.current?.key);
  agentsp.readSig = "";
  agentsDrawList();
}
function agentsDrawList() {
  $("#agentsBack").hidden = true;
  $("#agentsTitle").textContent = T("agents.title");
  const body = $("#agentsBody");
  if (!agentsp.list.length) {
    body.replaceChildren(el("p", "agents-empty", T(agentsp.session ? "agents.none" : "agents.no_conv")));
    return;
  }
  // At work first, then the latest first.
  const rank = (a) => (agentState(a) === "run" ? 0 : 1);
  const list = [...agentsp.list].sort((a, b) => rank(a) - rank(b) || b.started - a.started);
  const top = body.scrollTop;
  body.replaceChildren(...list.map(agentRow));
  body.scrollTop = top;
}
function agentRow(a) {
  const st = agentState(a);
  const row = el("button", `agent-row ${st}`);
  row.type = "button";
  const head = el("div", "agent-row-head");
  head.append(el("span", "agent-dot"), el("b", "agent-name", a.description || a.kind || a.id));
  const facts = [a.kind, T(`agents.state_${st}`), tn("chat.subagent_steps", a.steps, { n: a.steps }), agentWhen(a, st)];
  if (a.background) facts.push(T("agents.background"));
  row.append(head, el("div", "agent-row-sub", facts.filter(Boolean).join(" · ")));
  if (a.last) row.append(el("div", "agent-row-last", a.last));
  row.onclick = () => agentOpen(a.id);
  return row;
}
/** The whole work of agent `id`, read again only when its record changed. */
async function agentRead(id) {
  const a = agentsp.list.find((x) => x.id === id);
  if (!a) return agentsBackToList();
  const st = agentState(a);
  $("#agentsBack").hidden = false;
  $("#agentsTitle").textContent = a.description || a.kind || a.id;
  const body = $("#agentsBody");
  const info = body.querySelector(".agent-read-info");
  if (info) agentInfo(info, a, st);
  const sig = `${a.id}|${a.updated}|${st}`;
  if (sig === agentsp.readSig) return;
  agentsp.readSig = sig;
  const seq = ++agentsp.readSeq;
  const page = await invoke("agent_history", { session: agentsp.session, agent: id, cli: agentsCli() }).catch((e) => ({
    error: e,
  }));
  if (seq !== agentsp.readSeq || agentsp.reading !== id) return;
  if (page.error) {
    body.replaceChildren(el("p", "agents-empty", T("agents.read_failed", { error: String(page.error) })));
    return;
  }
  const atEnd = body.scrollHeight - body.scrollTop - body.clientHeight < 60;
  const opened = new Set([...body.querySelectorAll("details")].flatMap((d, i) => (d.open ? [i] : [])));
  const top = body.scrollTop;
  // Another agent, or this one just over: laid out anew, on its answer.
  const shown = `${id}|${st === "run"}`;
  const fresh = body.querySelector(".agent-read")?.dataset.shown !== shown;
  const box = agentDrawHistory(a, st, page);
  box.dataset.shown = shown;
  body.replaceChildren(box);
  if (fresh) return agentShowAnswer(body, st);
  [...body.querySelectorAll("details")].forEach((d, i) => (d.open = opened.has(i)));
  body.scrollTop = atEnd ? body.scrollHeight : top;
}
/** Once over, its answer is what is looked for: in view, unless it is already. */
function agentShowAnswer(body, st) {
  body.scrollTop = 0;
  const answer = [...body.querySelectorAll(".agent-read > .cv-text")].pop();
  if (st === "run" || !answer) return;
  const at = answer.getBoundingClientRect().top - body.getBoundingClientRect().top;
  if (at > body.clientHeight / 2) body.scrollTop = at - 12;
}
function agentInfo(info, a, st) {
  info.className = `agent-read-info ${st}`;
  const facts = [a.kind, T(`agents.state_${st}`), tn("chat.subagent_steps", a.steps, { n: a.steps }), agentWhen(a, st)];
  info.replaceChildren(el("span", "agent-dot"), facts.filter(Boolean).join(" · "));
}
/** Its task, its steps and what it said, laid out as it went; task and steps fold once it is over. */
function agentDrawHistory(a, st, page) {
  const box = el("div", "agent-read");
  const info = el("div");
  agentInfo(info, a, st);
  box.append(info);
  if (page.hidden) box.append(el("p", "agents-hidden", tn("agents.hidden", page.hidden, { n: page.hidden })));
  const ctx = { cwd: currentCwd() };
  const tools = new Map();
  let steps = null;
  let task = !page.hidden;
  for (const msg of page.messages || []) {
    steps = msg.user ? null : steps;
    if (msg.user) {
      const text = msg.blocks.map((b) => b.text || "").join("\n\n");
      if (text) box.append(task ? agentTask(text, st === "run") : el("div", "cv-me", text));
      task = task && !text;
      for (const b of msg.blocks) if (b.result !== undefined) agentStepDone(tools.get(b.result), b);
      continue;
    }
    for (const b of msg.blocks) {
      if (b.tool) {
        if (!steps) box.append(agentSteps((steps = el("div", "cv-steps-list")), st === "run"));
        const step = agentStep(b);
        if (b.id) tools.set(b.id, step);
        steps.append(step);
      } else if (b.result !== undefined) agentStepDone(tools.get(b.result), b);
      else if (b.text) {
        steps = null;
        const md = chatMarkdown(ctx);
        box.append(md.box);
        chatDrawMd(md, b.text);
      }
    }
  }
  // Over without a word on them: they ended with it.
  if (st !== "run") for (const s of box.querySelectorAll(".cv-step.run")) s.classList.replace("run", "ok");
  for (const list of box.querySelectorAll(".agent-steps > .cv-steps-list")) {
    const n = list.childElementCount;
    list.previousElementSibling.textContent = tn("chat.subagent_steps", n, { n });
  }
  return box;
}
function agentSteps(list, open) {
  const d = el("details", "agent-steps");
  d.open = open;
  d.append(el("summary", "cv-steps-sum"), list);
  return d;
}
function agentTask(text, open) {
  const d = el("details", "cv-sub-prompt agent-task");
  d.open = open;
  d.append(el("summary", "", T("chat.subagent_prompt")), el("pre", "", text));
  return d;
}
function agentStep(b) {
  const step = el("details", "cv-step run");
  const label = b.input ? stepLabel(b.tool, b.input) : historyLabel(b.tool, b.summary);
  step.append(el("summary", "", label));
  const detail = b.input ? stepDetail(b.tool, b.input) : b.summary;
  if (detail) step.append(typeof detail === "string" ? el("pre", "", detail) : detail);
  return step;
}
function agentStepDone(step, b) {
  if (!step) return;
  step.classList.replace("run", b.ok ? "ok" : "err");
  if (b.output) step.append(el("pre", "", `→ ${b.output}`));
}
/** The card of agent `a`: by the call that launched it, else (Antigravity) by its task, one card each. */
function agentCard(c, a) {
  const called = a.tool_use_id && c.tools.get(a.tool_use_id);
  if (called) return called;
  if (!a.prompt) return null;
  const cards = [...c.tools.values()].filter((s) => s.isSubagent && s.subPrompt === a.prompt);
  return cards.find((s) => s.agentId === a.id) || cards.find((s) => !s.agentId);
}
/** Over the message box while agents are at work: how many are done, which ones are awaited. */
function agentsBar() {
  const bar = el("button", "cv-agents-bar");
  bar.type = "button";
  bar.hidden = true;
  bar.title = T("agents.bar_tip");
  bar.onclick = () => {
    agentsBackToList();
    setAgentsDock(true);
  };
  return bar;
}
const AGENTS_BAR_NAMES = 2;
function agentsBarDraw(c) {
  const { awaited, total, done } = agentsBatch(agentsp.list);
  c.agentsBar.hidden = !awaited.length;
  if (!awaited.length) return;
  const names = awaited.slice(0, AGENTS_BAR_NAMES).map((a) => a.description || a.kind || a.id);
  const more = awaited.length - names.length;
  const who = names.join(", ") + (more ? ` ${T("agents.bar_more", { n: more })}` : "");
  const text = T("agents.bar", { done, total, names: who });
  c.agentsBar.replaceChildren(el("span", "agent-dot"), icon("bot"), el("span", "cv-agents-text", text));
}
/** The cards of the chat shown follow their agent: its steps, its end (one sent to the
 * background said "launched" long before), the way to open it; and the strip over the box. */
function agentsSyncChat() {
  const c = chats.get(state.current?.key);
  if (!c) return;
  agentsBarDraw(c);
  for (const a of agentsp.list) {
    const step = agentCard(c, a);
    if (!step?.isSubagent) continue;
    const st = agentState(a);
    step.agentId = a.id;
    step.openBtn.hidden = false;
    step.diskSteps = a.steps;
    step.subLabel.title = a.last || "";
    step.subState.textContent = [T(`agents.state_${st}`), agentWhen(a, st)].filter(Boolean).join(" · ");
    subagentUpdateCount(step);
    // Antigravity, and Copilot in the background, say the call is over as soon as the agent is launched.
    if (agentsCli() !== "claude" && st === "run" && step.classList.contains("ok"))
      step.classList.replace("ok", "bgrun");
    if (step.classList.contains("bgrun") && st !== "run")
      step.classList.replace("bgrun", st === "done" ? "ok" : "warn");
  }
}
$("#agentsBtn").onclick = () => setAgentsDock(!agentsOpen());
$("#agentsClose").onclick = () => setAgentsDock(false);
$("#agentsBack").onclick = agentsBackToList;
$("#agentsResizer").addEventListener("pointerdown", dockResize);
function closeFilePreview() {
  $("#filesPreview").hidden = true;
  $("#filesPreviewImg").src = "";
}
/** Mention a file: by its path in the conversation's own folder, by its full path in another one. */
const mentionWorkspaceFile = (item) => addFiles([item.path]);
async function previewWorkspaceImage(item) {
  try {
    const src = await invoke("read_file_preview", { dir: item.root, relPath: item.relPath });
    $("#filesPreviewName").textContent = item.name;
    $("#filesPreviewImg").src = src;
    $("#filesPreview").hidden = false;
  } catch (e) {
    toast(String(e), true);
  }
}
async function deleteWorkspaceItem(item) {
  if (!(await confirmAction(T("files.delete_confirm", { name: item.name }), T("files.delete")))) return;
  try {
    await invoke("delete_workspace_file", { dir: item.root, relPath: item.relPath });
    refreshFilesPanel();
  } catch (err) {
    toast(String(err), true);
  }
}
/** Open a folder of the panel, preview an image in Odesk, or open any other file in its usual app. */
function openWorkspaceItem(item) {
  if (item.isDir) return toggleFilesFolder(item.root, item.relPath);
  const clashOf = driveClashOf(item);
  if (clashOf) return openDriveClash(clashOf.path);
  if (item.kind === "image") return previewWorkspaceImage(item);
  openWorkspaceFileExternally(item);
}
/** A file that could run a program (a script, a launcher…) is shown in its folder instead: the agent wrote it. */
function openWorkspaceFileExternally(item) {
  invoke("open_workspace_file", { dir: item.root, relPath: item.relPath })
    .then((revealed) => revealed && toast(T("files.revealed_instead")))
    .catch((e) => toast(String(e), true));
}
/** The menu of a row: from its ⋮ button (`anchor`) or a right click (`x`, `y`). */
function showWorkspaceFileMenu(item, anchor, x, y) {
  const file = !item.isDir;
  const clashOf = driveClashOf(item);
  showMenu(
    [
      clashOf && [T("clash.compare"), "", () => openDriveClash(clashOf.path), "eye"],
      file && [T("files.mention"), "", () => mentionWorkspaceFile(item), "paperclip"],
      item.kind === "image" && [T("files.preview"), "", () => previewWorkspaceImage(item), "image"],
      file && [T("files.open"), "", () => openWorkspaceFileExternally(item), "external"],
      [
        T("files.reveal"),
        "",
        () => invoke("reveal_path", { path: item.path }).catch((e) => toast(String(e), true)),
        "folder",
      ],
      "-",
      [T("files.delete"), "", () => deleteWorkspaceItem(item), "trash"],
    ],
    anchor,
    x,
    y,
  );
}
/** Open or close a folder of the tree, and make it the one files are added to. */
function toggleFilesFolder(root, rel) {
  const key = fileKey(root, rel);
  if (filesp.open.has(key) && filesp.dir === root && filesp.sub === rel) filesp.open.delete(key);
  else filesp.open.add(key);
  filesp.dir = root;
  filesp.sub = rel;
  closeFilePreview();
  refreshFilesPanel();
}
/** The ▸ of a folder, turned down when it is open; an empty space keeps files aligned with them. */
function fileTwisty(isOpen) {
  const t = el("span", `file-twisty${isOpen ? " open" : ""}`);
  t.append(svgIcon("chevron"));
  return t;
}
function fileRowEl(item, depth) {
  const li = el("li", `file-row kind-${item.kind}`);
  li.style.setProperty("--depth", depth);
  const main = el("button", "file-main");
  main.type = "button";
  main.title = `${item.name} (${item.mime})`;
  const name = el("span", "file-name", item.name);
  const meta = el("span", "file-meta", item.isDir ? "" : formatFileSize(item.size));
  const isOpen = item.isDir && filesp.open.has(fileKey(item.root, item.relPath));
  const lead = item.isDir ? fileTwisty(isOpen) : el("span", "file-twisty");
  main.append(lead, fileTypeIcon(item.kind), name, meta);
  const clashOf = driveClashOf(item);
  if (clashOf) {
    li.classList.add("drive-clash");
    main.title = T(`drive.clash_${clashOf.kind}`);
    meta.replaceChildren(el("span", "drive-clash-badge", T(`drive.clash_badge_${clashOf.kind}`)));
  }
  addFileMark(li, main, fileMarkOf(item.root, item.relPath, item.isDir), item.isDir);
  if (item.isDir) {
    main.setAttribute("aria-expanded", String(isOpen));
    li.classList.toggle("sel", filesp.dir === item.root && filesp.sub === item.relPath);
  }
  main.onclick = () => openWorkspaceItem(item);
  li.oncontextmenu = (e) => {
    e.preventDefault();
    e.stopPropagation();
    showWorkspaceFileMenu(item, null, e.clientX, e.clientY);
  };
  const more = el("button", "icon-btn xs file-more");
  more.type = "button";
  more.append(icon("more"));
  more.title = T("files.more");
  more.setAttribute("aria-haspopup", "menu");
  more.onclick = (e) => {
    e.stopPropagation();
    showWorkspaceFileMenu(item, more);
  };
  li.append(main, more);
  return li;
}
/** A folder of the conversation, at the top of the tree: its name, where it is. */
function fileRootRowEl(root) {
  const li = el("li", "file-row file-root kind-folder");
  li.style.setProperty("--depth", 0);
  li.classList.toggle("sel", filesp.dir === root && !filesp.sub);
  const main = el("button", "file-main");
  main.type = "button";
  main.title = root;
  const isOpen = filesp.open.has(fileKey(root, ""));
  main.setAttribute("aria-expanded", String(isOpen));
  main.append(
    fileTwisty(isOpen),
    fileTypeIcon("folder"),
    el("span", "file-name", baseName(root)),
    el("span", "file-meta", shortPath(root)),
  );
  addFileMark(li, main, fileMarkOf(root, "", true), true);
  main.onclick = () => toggleFilesFolder(root, "");
  li.oncontextmenu = (e) => {
    e.preventDefault();
    showMenu(fileRootMenu(root), null, e.clientX, e.clientY);
  };
  const more = el("button", "icon-btn xs file-more");
  more.type = "button";
  more.append(icon("more"));
  more.title = T("files.more");
  more.setAttribute("aria-haspopup", "menu");
  more.onclick = (e) => {
    e.stopPropagation();
    showMenu(fileRootMenu(root), more);
  };
  li.append(main, more);
  return li;
}
/** The project folder whose settings give the conversation folder `dir`, if any. */
function projectOwningDir(dir) {
  const cwd = state.current?.draft?.cwd || state.current?.session?.cwd || curCwd();
  if (!cwd) return "";
  const owners = Object.entries(state.prefs.projectDirs || {});
  return owners.find(([p, dirs]) => (cwd === p || cwd.startsWith(`${p}/`)) && dirs.includes(dir))?.[0] || "";
}
/** A folder of the tree: show it; an added one can also leave the conversation, or its project. */
function fileRootMenu(root) {
  const reveal = () => invoke("reveal_path", { path: root }).catch((err) => toast(String(err), true));
  const project = root !== filesp.main && projectOwningDir(root);
  const own = root !== filesp.main && !project && state.current?.draft?.dirs?.includes(root);
  return [
    [T("files.reveal"), "", reveal, "folder"],
    gitCache.get(root) !== null && [T("files.repo_page"), "", () => openRepoPage(root), "external"],
    (own || project) && "-",
    own && [T("files.remove_dir"), "", () => removeConvDir(root), "close", true],
    project && [T("files.remove_dir_project"), "", () => openProjectSettings(project, "dirs"), "sliders"],
  ];
}
/** Open the online page (GitHub, Forgejo…) of the repository holding `dir`, if it has one. */
async function openRepoPage(dir) {
  const r = await invoke("git_remote", { path: dir }).catch(() => null);
  if (!r?.web_url) return toast(T("files.repo_page_none"), true);
  openUrl(r.web_url, dir).catch((err) => toastError(err));
}
/** Take `dir` out of the conversation's folders; a running AI restarts to stop seeing it. */
async function removeConvDir(dir) {
  const cur = state.current;
  if (!cur) return;
  const running = !!(cur.session || state.terms.get(cur.key)?.alive);
  const text = T("files.remove_dir_confirm", { name: baseName(dir) });
  if (running && !(await confirmAction(text, T("files.remove_dir")))) return;
  await applyConvDirs(cur.draft.dirs.filter((d) => d !== dir));
  refreshFilesPanel();
}
/** The rows of what folder `key` holds, and of its open folders under them. */
function fileKidsRows(root, rel, depth, out) {
  const kids = filesp.kids.get(fileKey(root, rel));
  if (!kids) return;
  const note = (text) => {
    const li = el("li", "hint files-empty file-note", text);
    li.style.setProperty("--depth", depth);
    out.push(li);
  };
  if (kids.error) return note(kids.error);
  if (!kids.length) return note(depth === 1 ? T("files.empty") : T("files.empty_dir"));
  for (const item of kids) {
    out.push(fileRowEl(item, depth));
    if (item.isDir && filesp.open.has(fileKey(root, item.relPath))) fileKidsRows(root, item.relPath, depth + 1, out);
  }
}
function renderFilesTree() {
  const rows = [];
  for (const root of filesp.roots) {
    if (root !== filesp.main && rows.length && !rows.some((r) => r.classList.contains("files-sep")))
      rows.push(el("li", "files-sep", T("files.others")));
    rows.push(fileRootRowEl(root));
    if (filesp.open.has(fileKey(root, ""))) fileKidsRows(root, "", 1, rows);
  }
  if (!rows.length) rows.push(el("li", "hint files-empty", T("files.no_dir")));
  $("#filesList").replaceChildren(...rows);
}
/** The conversation's folders: its own (where the agent really is), then its extra ones. */
async function filesRoots() {
  const main = (await conversationDir()) || "";
  const own = curCwd();
  const extra = convFolders().filter((d) => d !== own);
  return { main, roots: [...new Set([main, ...extra].filter(Boolean))] };
}
/** Follow the open conversation: its own folder opened and picked when it changed; what left it closed. */
function syncFilesRoot(main, roots) {
  if (main !== filesp.main) {
    filesp.open = new Set(main ? [fileKey(main, "")] : []);
    filesp.dir = main;
    filesp.sub = "";
    closeFilePreview();
  }
  filesp.main = main;
  filesp.roots = roots;
  for (const key of filesp.open) if (!roots.includes(key.split("\0")[0])) filesp.open.delete(key);
  if (!roots.includes(filesp.dir)) {
    filesp.dir = main;
    filesp.sub = "";
  }
}
/** Read every open folder again (only those: a closed one costs nothing), then redraw if anything changed. */
async function refreshFilesPanel() {
  if (!filesDockOpen()) return;
  const { main, roots } = await filesRoots();
  syncFilesRoot(main, roots);
  refreshFilesDriveBar(filesp.dir);
  updateFilesButton();
  refreshFileMarks();
  const seq = ++filesp.seq;
  const keys = [...filesp.open];
  const lists = await Promise.all(
    keys.map((key) => {
      const [root, rel] = key.split("\0");
      return invoke("list_workspace_files", { dir: root, subpath: rel || null, showHidden: filesp.showHidden })
        .then((items) => (items || []).map((it) => ({ ...it, root })))
        .catch((e) => ({ error: String(e) }));
    }),
  );
  if (seq !== filesp.seq) return;
  filesp.kids = new Map(keys.map((k, i) => [k, lists[i]]));
  // Redrawn every few seconds: only when something changed, or a menu or a hover would be lost.
  const sig = JSON.stringify([roots, filesp.dir, filesp.sub, keys.sort(), lists]);
  if (sig === filesp.sig) return;
  filesp.sig = sig;
  renderFilesTree();
}
$("#filesBtn").onclick = () => setFilesDock(!filesDockOpen());
$("#filesClose").onclick = () => setFilesDock(false);
$("#filesRefresh").onclick = () => {
  refreshFilesPanel();
  refreshFileMarks(true);
};
$("#filesPreviewClose").onclick = () => closeFilePreview();
$("#filesHidden").onclick = () => {
  filesp.showHidden = !filesp.showHidden;
  $("#filesHidden").classList.toggle("active", filesp.showHidden);
  refreshFilesPanel();
};
$("#filesReveal").onclick = () => {
  if (!filesp.dir) return;
  const path = filesp.sub ? `${filesp.dir}/${filesp.sub}` : filesp.dir;
  invoke("reveal_path", { path }).catch((e) => toast(String(e), true));
};
async function addFilesToFilesPanel(paths) {
  if (!filesp.dir || !paths?.length) return;
  const target = filesp.sub ? `${filesp.dir}/${filesp.sub}` : filesp.dir;
  let added = 0;
  for (const src of paths) {
    try {
      await invoke("add_file", { src, dir: target });
      added += 1;
    } catch (e) {
      toast(String(e), true);
    }
  }
  if (added) {
    refreshFilesPanel();
    toast(T("file.added", { n: added, dir: shortPath(target) }));
  }
}
function isOverFilesPanel(pos) {
  if (!filesDockOpen() || !pos) return false;
  const r = $("#filesPanel").getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  const x = pos.x / dpr;
  const y = pos.y / dpr;
  return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
}
$("#filesAdd").onclick = async () => {
  const picked = await dialog.open({ multiple: true, directory: false }).catch(() => null);
  if (!picked) return;
  await addFilesToFilesPanel(Array.isArray(picked) ? picked : [picked]);
};
/** Drags the width of the docked Files or Agents panel (shared with Git's). */
function dockResize(e) {
  const r = e.currentTarget;
  e.preventDefault();
  r.setPointerCapture(e.pointerId);
  const startX = e.clientX;
  const startW = state.prefs.gitWidth || GIT_W;
  document.body.classList.add("resizing");
  const move = perFrame((ev) => {
    state.prefs.gitWidth = Math.min(900, Math.max(260, startW + (startX - ev.clientX)));
    applyGitWidth();
  });
  r.addEventListener("pointermove", move);
  r.addEventListener(
    "pointerup",
    () => {
      r.removeEventListener("pointermove", move);
      document.body.classList.remove("resizing");
      // After the last move still waiting for its frame.
      requestAnimationFrame(() => savePrefs());
    },
    { once: true },
  );
}
$("#filesResizer").addEventListener("pointerdown", dockResize);

// ------------------------------------------------------------------ Google Drive workspace sync
const gdrive = { status: null, busy: false, place: "", crumbs: [], folders: [], seq: 0, where: "", index: null };
/** The only folders of Drive that can be browsed, and the one shown: its sub-folders are the projects. */
const drivePlaces = () => gdrive.status?.places || [];
const drivePlace = () => drivePlaces().find((p) => p.id === gdrive.place) || drivePlaces()[0];
const drivePlaceName = (p) => (p.id === "root" ? T("drive.my_drive") : p.name);
const driveTrail = (crumbs) => [drivePlace().id, ...crumbs.map((c) => c.id)];
const driveError = (e) => (String(e) === "drive-not-allowed" ? T("drive.not_allowed") : String(e));
function setWizDriveStatus(msg, { isErr = false, busy = false } = {}) {
  const elMsg = $("#wizDriveStatus");
  elMsg.replaceChildren();
  elMsg.hidden = !msg;
  elMsg.classList.toggle("warn-text", isErr);
  elMsg.classList.toggle("is-busy", busy);
  if (!msg) return;
  if (busy) elMsg.append(el("span", "drive-spin"));
  elMsg.append(el("span", "", msg));
}
function setDriveBusy(busy) {
  gdrive.busy = busy;
  $("#wizDriveBrowser")?.classList.toggle("is-busy", busy);
  $$("#wizDrivePanel button").forEach((b) => (b.disabled = busy));
}
/** Asked when Settings or the Drive panel opens, never at startup: it runs rclone. */
async function refreshWizDriveStatus(autoBrowse = false) {
  gdrive.status = await invoke("gdrive_status").catch(() => ({
    rcloneAvailable: false,
    install: null,
    remotes: [],
  }));
  gdrive.index = null;
  renderWizDrivePanel();
  if (autoBrowse && gdrive.status?.remotes?.length) browseDriveFolder([]);
}
function activeDriveRemote() {
  const remotes = gdrive.status?.remotes || [];
  if (!remotes.length) return "";
  if (state.prefs.driveRemote && remotes.includes(state.prefs.driveRemote)) return state.prefs.driveRemote;
  return remotes.find((r) => /odoo/i.test(r)) || remotes[0];
}
function renderWizDrivePanel() {
  const st = gdrive.status;
  if (!st) return;
  const hasRemotes = st.remotes && st.remotes.length > 0;
  $("#wizDriveReady").hidden = !hasRemotes;
  $("#wizDriveSetup").hidden = hasRemotes;
  $("#wizDriveSetup").replaceChildren(...(hasRemotes ? [] : driveSetup()));
  renderDriveSettings();
  if (!hasRemotes) return;
  $("#wizDriveScope").replaceChildren(
    ...drivePlaces().map((p) => {
      const b = el("button", "", drivePlaceName(p));
      b.type = "button";
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", String(p === drivePlace()));
      b.onclick = () => {
        gdrive.place = p.id;
        renderWizDrivePanel();
        browseDriveFolder([]);
      };
      return b;
    }),
  );
}
const isDriveUrlInput = (s) => /drive\.google\.com\/|\/folders\//.test(s || "");
/** The one button that picks a folder: the one opened, or the one whose link was pasted. */
function renderDriveUse() {
  const link = $("#wizDriveFilter").value.trim();
  const cur = gdrive.crumbs.at(-1);
  // Never a folder that holds several projects: one project's must be opened.
  const tooHigh = gdrive.crumbs.length < drivePlace().depth;
  const pasted = isDriveUrlInput(link);
  const use = $("#wizDriveUse");
  // Nor the folder opened before a search, while the search shows others.
  use.hidden = !pasted && (!cur || tooHigh || !!driveQuery());
  $("#wizDriveHint").hidden = !use.hidden;
  if (use.hidden) return;
  use.textContent = pasted ? T("drive.use_link") : T("drive.use_current", { name: cur.name });
  use.onclick = () => (pasted ? syncDriveFolder(link) : syncDriveFolder(cur.id, cur.name, driveTrail(gdrive.crumbs)));
}
function renderDriveBrowser() {
  const crumbs = $("#wizDriveCrumbs");
  crumbs.replaceChildren();
  const root = el("button", "crumb", drivePlaceName(drivePlace()));
  root.type = "button";
  root.onclick = () => browseDriveFolder([]);
  crumbs.append(root);
  gdrive.crumbs.forEach((c, idx) => {
    crumbs.append(icon("chevron-right", "crumb-sep"));
    const b = el("button", "crumb", c.name);
    b.type = "button";
    b.onclick = () => browseDriveFolder(gdrive.crumbs.slice(0, idx + 1));
    crumbs.append(b);
  });
  renderDriveUse();
  const ul = $("#wizDriveList");
  const q = driveQuery();
  crumbs.hidden = !!q;
  if (q) return renderDriveSearch(q);
  if (!gdrive.folders.length) {
    // Not a dead end: a folder without sub-folders is often the very one to use.
    const usable = !$("#wizDriveUse").hidden;
    ul.replaceChildren(el("li", "drive-empty", T(usable ? "drive.no_folders_use" : "drive.no_folders")));
    return;
  }
  ul.replaceChildren(
    ...gdrive.folders.map((f) => driveRow(f.name, "", () => browseDriveFolder([...gdrive.crumbs, f]))),
  );
}
function driveRow(name, where, onclick) {
  const li = el("li", "drive-item");
  const open = el("button", "file-main");
  open.type = "button";
  open.append(icon("folder"), el("span", "file-name", name));
  if (where) open.append(el("span", "hint", where));
  open.append(icon("chevron-right"));
  open.onclick = onclick;
  li.append(open);
  return li;
}
/** What is searched, "" when nothing is or when a link was pasted. */
function driveQuery() {
  const typed = $("#wizDriveFilter").value.trim();
  return isDriveUrlInput(typed) ? "" : foldText(typed);
}
/** The project folders of every place, asked at the first search and kept while the panel is open.
 * Each place answers at its own pace: what is known shows at once. */
function driveSearchIndex() {
  const remote = activeDriveRemote();
  if (gdrive.index?.remote === remote) return gdrive.index.places;
  const places = drivePlaces().map((place) => ({ place, ways: null, error: "" }));
  gdrive.index = { remote, places };
  places.forEach(async (p) => {
    try {
      p.ways = await invoke("gdrive_project_folders", { remote, place: p.place.id });
    } catch (e) {
      Object.assign(p, { ways: [], error: driveError(e) });
    }
    if (gdrive.index?.places === places && driveQuery()) renderDriveBrowser();
  });
  return places;
}
/** The folders whose name holds `q`: those of the folder opened, then of every place; the names
 * starting with it first. */
function driveMatches(q, index) {
  const here = gdrive.folders.map((f) => ({ place: drivePlace(), way: [...gdrive.crumbs, f] }));
  const all = [...here, ...index.flatMap((p) => (p.ways || []).map((way) => ({ place: p.place, way })))];
  const seen = new Set();
  const found = all.filter(({ way }) => {
    const { id, name } = way.at(-1);
    return foldText(name).includes(q) && !seen.has(id) && seen.add(id);
  });
  const later = ({ way }) => Number(!foldText(way.at(-1).name).startsWith(q));
  return found.sort((a, b) => later(a) - later(b));
}
const DRIVE_MATCHES = 100;
function renderDriveSearch(q) {
  const index = driveSearchIndex();
  const found = driveMatches(q, index);
  const rows = found.slice(0, DRIVE_MATCHES).map(({ place, way }) => {
    const where = [drivePlaceName(place), ...way.slice(0, -1).map((f) => f.name)].join(" › ");
    return driveRow(way.at(-1).name, where, () => {
      gdrive.place = place.id;
      $("#wizDriveFilter").value = "";
      renderWizDrivePanel();
      browseDriveFolder(way);
    });
  });
  const names = (list) => list.map((p) => drivePlaceName(p.place)).join(", ");
  const note = (text) => rows.push(el("li", "drive-empty", text));
  const waiting = index.filter((p) => !p.ways);
  const failed = index.filter((p) => p.error);
  if (found.length > DRIVE_MATCHES) note(T("drive.search_more", { n: DRIVE_MATCHES }));
  if (waiting.length) note(T("drive.searching", { places: names(waiting) }));
  if (failed.length) note(T("drive.search_failed", { places: names(failed) }));
  if (!rows.length) note(T("drive.no_folders"));
  $("#wizDriveList").replaceChildren(...rows);
}
/** A size for people: "850 KB", "1.2 GB". */
function sizeText(bytes) {
  const units = ["KB", "MB", "GB", "TB"];
  let n = bytes / 1024;
  let u = 0;
  while (n >= 1000 && u < units.length - 1) {
    n /= 1024;
    u++;
  }
  const digits = u > 1 && n < 10 ? 1 : 0;
  const text = n.toLocaleString(getLang(), { maximumFractionDigits: digits });
  return T(`size.${units[u].toLowerCase()}`, { n: n > 0 && n < 1 && !digits ? 1 : text });
}
/** Link the Drive folder `folderInput` to a new folder here: its path and link. `trail`: the ids of the
 * folders opened to reach it, none for a pasted link. */
const linkDrive = (folderInput, name = null, trail = []) =>
  invoke("gdrive_link_workspace", {
    projectsDir: state.prefs.projectsDir || null,
    remote: activeDriveRemote(),
    folderInput,
    trail,
    name,
    label: T("drive.copy_label"),
  });
async function syncDriveFolder(folderInput, name = null, trail = []) {
  const d = wiz.draft;
  if (!d || gdrive.busy) return;
  if (!activeDriveRemote() || !folderInput) return setWizDriveStatus(T("drive.need_fields"), { isErr: true });
  setDriveBusy(true);
  setWizDriveStatus(name ? T("drive.syncing_name", { name }) : T("drive.syncing"), { busy: true });
  try {
    const res = await linkDrive(folderInput, name, trail);
    setWizDriveStatus("");
    d.driveOpen = false;
    setWizCwd(d, res.path);
    wiz.dirty = true;
    if (wiz.panel === "folder") wiz.panel = "";
    renderWizard();
    renderTabs();
    const media = res.media ? ` ${tn("drive.held_left", res.media)}` : "";
    toast(T("drive.synced", { name: res.link.name }) + media);
  } catch (e) {
    setWizDriveStatus(driveError(e), { isErr: true });
  } finally {
    setDriveBusy(false);
  }
}
async function browseDriveFolder(nextCrumbs) {
  const remote = activeDriveRemote();
  if (!remote || !drivePlace()) return;
  // Only the latest request may fill the list: an older answer landing last
  // would show one tab's folders under another's name.
  const seq = ++gdrive.seq;
  const trail = driveTrail(nextCrumbs);
  const where = trail.join("/");
  setDriveBusy(true);
  setWizDriveStatus(T("drive.loading"), { busy: true });
  try {
    const folders = await invoke("gdrive_list_folders", { remote, trail });
    if (seq !== gdrive.seq) return;
    gdrive.folders = folders;
    gdrive.crumbs = nextCrumbs;
    // The filter is meant for the list it was typed over: keeping it while
    // entering a folder hid every sub-folder whose name did not match it.
    if (where !== gdrive.where) {
      const filter = $("#wizDriveFilter");
      if (filter.value && !isDriveUrlInput(filter.value.trim())) filter.value = "";
      gdrive.where = where;
    }
    renderDriveBrowser();
    setWizDriveStatus("");
  } catch (e) {
    if (seq !== gdrive.seq) return;
    // Not the folders of the tab left, under the name of this one.
    Object.assign(gdrive, { folders: [], crumbs: nextCrumbs, where });
    renderDriveBrowser();
    $("#wizDriveUse").hidden = true;
    const error = nextCrumbs.length
      ? driveError(e)
      : T("drive.no_access", { name: drivePlaceName(drivePlace()), error: String(e) });
    setWizDriveStatus(error, { isErr: true });
  } finally {
    if (seq === gdrive.seq) setDriveBusy(false);
  }
}
/** Setting Google Drive up, step by step: the program it needs, then the account. */
function driveSetup() {
  const st = gdrive.status;
  if (!st.rcloneAvailable) return driveSetupProgram(st.install);
  if (gdrive.connecting) {
    const stop = el("button", "btn sm", T("drive.connect_cancel"));
    stop.type = "button";
    stop.onclick = () => invoke("gdrive_connect_cancel").catch(() => {});
    const wait = el("p", "drive-status is-busy");
    wait.append(el("span", "drive-spin"), el("span", "", T("drive.connecting")));
    return [wait, stop];
  }
  const steps = el("ol");
  steps.append(...["drive.step_open", "drive.step_accept", "drive.step_back"].map((k) => el("li", "", T(k))));
  const [more, fields] = driveSetupCompany();
  const go = el("button", "btn sm primary", T("drive.connect"));
  go.type = "button";
  go.onclick = () => connectDrive(...fields.map((f) => f.value.trim() || null));
  return [el("p", "", T("drive.setup_text")), steps, go, more];
}
function driveSetupProgram(command) {
  const text = el("p", "", T("drive.no_rclone"));
  if (!command) return [text, el("p", "hint", T("drive.no_rclone_manual"))];
  const install = el("button", "btn sm primary", T("drive.install"));
  install.type = "button";
  install.onclick = () =>
    runTask(T("drive.install_task"), command, async (ok) => {
      if (ok === false) return;
      await refreshWizDriveStatus(true);
      if (gdrive.status.rcloneAvailable) toast(T("drive.installed"));
    });
  return [text, el("p", "hint", T("drive.install_hint")), install];
}
/** For the accounts of a company that only lets its own connection in: folded, few need it. */
function driveSetupCompany() {
  const more = el("details");
  const row = el("div", "row");
  const field = (key, type) => {
    const input = el("input", "input");
    Object.assign(input, { type, autocomplete: "off", spellcheck: false, placeholder: T(key) });
    input.setAttribute("aria-label", T(key));
    return input;
  };
  const fields = [field("drive.client_id_ph", "text"), field("drive.client_sec_ph", "password")];
  row.append(...fields);
  more.append(el("summary", "", T("drive.company")), el("p", "hint", T("drive.company_hint")), row);
  return [more, fields];
}
/** Sign in to Google in the browser. Meanwhile the panel only offers to give up. */
async function connectDrive(clientId, clientSecret) {
  if (gdrive.connecting) return;
  const before = gdrive.status.remotes.length;
  gdrive.connecting = true;
  renderWizDrivePanel();
  try {
    gdrive.status = await invoke("gdrive_connect", { clientId, clientSecret });
    if (gdrive.status.remotes.length > before) {
      gdrive.adding = false;
      toast(T("drive.connected"));
    }
  } catch (e) {
    toast(T("drive.connect_failed", { error: String(e) }), true);
  }
  gdrive.connecting = false;
  renderWizDrivePanel();
  if (wiz.draft?.driveOpen && gdrive.status.remotes.length) browseDriveFolder([]);
}
function renderDriveSettings() {
  const setup = $("#prefDriveSetup");
  setup.hidden = !gdrive.adding;
  setup.replaceChildren(...(gdrive.adding ? driveSetup() : []));
  const elRemotes = $("#prefDriveRemotes");
  const sel = $("#prefDriveDefault");
  if (!elRemotes || !sel) return;
  const remotes = gdrive.status?.remotes || [];
  const multi = remotes.length > 1;
  sel.hidden = !multi;
  elRemotes.hidden = multi;
  if (multi) {
    const active = activeDriveRemote();
    sel.replaceChildren(...remotes.map((r) => el("option", "", r)));
    sel.value = active;
  } else {
    elRemotes.textContent = remotes.length ? remotes[0] : T("drive.none_connected");
  }
}
$("#prefDriveDefault").onchange = (e) => {
  setPref("driveRemote", e.target.value);
  if (wiz.draft?.driveOpen) browseDriveFolder([]);
};
$("#prefDriveAdd").onclick = async () => {
  if (gdrive.connecting) return;
  gdrive.adding = !gdrive.adding;
  await refreshWizDriveStatus();
  $("#prefDriveSetup").scrollIntoView({ block: "nearest" });
};
$("#wizDriveFilter").oninput = renderDriveBrowser;
async function refreshFilesDriveBar(dir) {
  const bar = $("#filesDriveBar");
  if (!bar) return;
  const link = dir ? await invoke("gdrive_get_link", { dir }).catch(() => null) : null;
  showDriveLink(link);
}
/** The Drive bar of the folder picked, and the marks on its files edited on both sides. */
function showDriveLink(link) {
  filesp.link = link;
  $("#filesDriveBar").hidden = !link;
  showDriveState();
  const clashes = JSON.stringify(link?.conflicts || {});
  if (clashes !== filesp.clashes) {
    filesp.clashes = clashes;
    renderFilesTree();
  }
}
/** The videos and recordings that are only on Drive, each with a button to get it. */
function renderDriveHeld() {
  const held = (filesp.link && drivePending(filesp.dir)?.held) || [];
  const box = $("#filesDriveHeld");
  box.hidden = !held.length;
  const sig = JSON.stringify([filesp.dir, held, filesp.fetching, filesp.syncing, getLang()]);
  if (sig === filesp.heldSig) return;
  filesp.heldSig = sig;
  $("#filesDriveHeldSum").textContent = tn("drive.held", held.length);
  $("#filesDriveHeldList").replaceChildren(
    ...held.map((f) => {
      const li = el("li", "drive-item");
      const name = el("span", "file-name", f.path);
      name.title = f.path;
      const mine = filesp.fetching === f.path;
      const get = el("button", "btn xs", T(mine ? "drive.held_busy" : "drive.held_get"));
      get.type = "button";
      get.disabled = !!filesp.syncing;
      get.setAttribute("aria-label", `${T("drive.held_get")}: ${f.path}`);
      get.onclick = () => fetchDriveFile(f.path);
      li.append(name, el("span", "hint", f.size ? sizeText(f.size) : ""), get);
      return li;
    }),
  );
}
/** Get one of them. No sync meanwhile: it would send the half of the file already here. */
async function fetchDriveFile(path) {
  if (!filesp.dir || filesp.syncing) return;
  const dir = filesp.dir;
  Object.assign(filesp, { syncing: true, fetching: path });
  renderDriveHeld();
  try {
    await invoke("gdrive_fetch", { dir, path });
    toast(T("drive.held_done", { name: baseName(path) }));
  } catch (e) {
    toast(driveError(e), true);
  }
  Object.assign(filesp, { syncing: false, fetching: "" });
  await loadFileMarks(dir, true, false);
  showDriveState();
  refreshFilesPanel();
}
function driveMeta(link) {
  if (!link) return "";
  const p = drivePending(filesp.dir);
  if (driveDue(p)) return driveDueText(p);
  if (p?.error) return T("drive.look_failed");
  if (p?.checked) return T("drive.level", { when: rel(p.checked) });
  return link.lastSync ? T("drive.last_sync", { when: rel(link.lastSync) }) : "";
}
function driveMetaTip(link, p) {
  if (!link) return "";
  const lines = [
    link.lastSync && T("drive.last_sync", { when: rel(link.lastSync) }),
    p?.checked && T("drive.looked", { when: rel(p.checked) }),
    p?.error && `${T("drive.look_failed")} (${p.error})`,
  ];
  return lines.filter(Boolean).join("\n");
}
/** For a file of the linked folder edited on both sides ("mine") or Drive's version saved
 * beside it ("theirs"): which one, and the path of the file in conflict. */
function driveClashOf(item) {
  const conflicts = filesp.link?.conflicts;
  if (!conflicts || item.isDir || item.root !== filesp.dir) return null;
  if (conflicts[item.relPath]) return { kind: "mine", path: item.relPath };
  const path = Object.keys(conflicts).find((p) => conflicts[p].copy === item.relPath);
  return path ? { kind: "theirs", path } : null;
}
// ------------------------------------------------------------------ settling a Drive conflict
const clash = { dir: "", path: "", copy: "" };
/** The two versions of a file edited both here and on Drive, side by side as a diff. */
async function openDriveClash(path) {
  const c = filesp.link?.conflicts?.[path];
  if (!c) return;
  Object.assign(clash, { dir: filesp.dir, path, copy: c.copy });
  $("#clashName").textContent = path;
  $("#clashDiff").replaceChildren();
  $("#clashNoDiff").hidden = true;
  $("#clashModal").hidden = false;
  let diff;
  try {
    diff = await invoke("gdrive_conflict_diff", { dir: clash.dir, path });
  } catch (e) {
    $("#clashModal").hidden = true;
    return toast(String(e), true);
  }
  if (clash.path !== path) return;
  $("#clashNoDiff").hidden = diff != null;
  $("#clashDiff").hidden = $("#clashLegend").hidden = diff == null;
  if (diff != null) $("#clashDiff").replaceChildren(...clashDiffLines(diff));
}
function clashDiffLines(diff) {
  if (!diff) return [el("span", "dl dm", T("clash.same"))];
  return diff.split("\n").map((l) => {
    if (l.startsWith("@@")) return el("span", "dl dh", "⋯");
    const cls = { "+": "da", "-": "dd" }[l[0]] || "";
    return el("span", `dl ${cls}`, l || " ");
  });
}
async function settleDriveClash(keep) {
  const { dir, path } = clash;
  if (keep === "theirs" && !(await confirmAction(T("clash.theirs_confirm", { name: path }), T("clash.keep_theirs"))))
    return;
  try {
    filesp.link = await invoke("gdrive_resolve", { dir, path, keep });
  } catch (e) {
    return toast(String(e), true);
  }
  $("#clashModal").hidden = true;
  if (filesp.dir === dir) runFilesDriveSync("sync");
}
$("#clashMine").onclick = () => settleDriveClash("mine");
$("#clashTheirs").onclick = () => settleDriveClash("theirs");
$("#clashBoth").onclick = () => settleDriveClash("both");
$("#clashOpenMine").onclick = () => openWorkspaceFileExternally({ root: clash.dir, relPath: clash.path });
$("#clashOpenTheirs").onclick = () => openWorkspaceFileExternally({ root: clash.dir, relPath: clash.copy });
/** What a sync did, in a sentence. */
function driveSyncSummary(res) {
  const parts = [
    res.downloaded && tn("drive.n_received", res.downloaded),
    res.uploaded && tn("drive.n_sent", res.uploaded),
    res.removed && tn("drive.n_removed", res.removed),
  ].filter(Boolean);
  const done = parts.length ? T("drive.done", { what: parts.join(", ") }) : "";
  if (res.newConflicts) return `${done} ${tn("drive.clash_new", res.newConflicts)}`.trim();
  return done || T("drive.up_to_date");
}
/** `mode`: "sync" both ways, "pull" Drive's changes only, "push" the local ones only. A file
 * edited on both sides never stops it: the local copy stays, Drive's is saved beside it. */
async function runFilesDriveSync(mode) {
  if (!filesp.dir || !filesp.link || filesp.syncing) return;
  const dir = filesp.dir;
  filesp.syncing = true;
  $("#filesDriveMeta").textContent = T("drive.syncing");
  try {
    const res = await invoke("gdrive_sync", { dir, mode, label: T("drive.copy_label") });
    filesp.syncing = false;
    // What the Sync just saw on Drive is known already: no need to ask again.
    await loadFileMarks(dir, true, false);
    showDriveLink(res.link);
    refreshFilesPanel();
    toast(driveSyncSummary(res));
  } catch (e) {
    filesp.syncing = false;
    toast(driveError(e), true);
    showDriveState();
  }
}
$("#filesDriveSync").onclick = () => runFilesDriveSync("sync");
async function unlinkDriveFolder() {
  const dir = filesp.dir;
  if (!dir || filesp.syncing) return;
  if (!(await confirmAction(T("drive.unlink_confirm"), T("drive.unlink_ok")))) return;
  // A sync started meanwhile would write the link again.
  if (filesp.syncing) return;
  await call("gdrive_unlink", { dir });
  await loadFileMarks(dir, true, false);
  await refreshFilesDriveBar(filesp.dir);
  refreshFilesPanel();
  toast(T("drive.unlinked"));
}
/** The Sync button from the keyboard. The panel opens first, on the folder of the conversation
 * shown: closed, it may still hold the folder of another one, and what is synced must be seen. */
async function syncDriveByKey() {
  const cur = state.current;
  if (!cur || cur.task || wiz.active || overlayOpen()) return;
  if (!filesDockOpen()) setFilesDock(true);
  const { main, roots } = await filesRoots();
  if (state.current !== cur) return;
  syncFilesRoot(main, roots);
  const dir = filesp.dir;
  await refreshFilesDriveBar(dir);
  if (state.current !== cur || filesp.dir !== dir) return;
  if (!filesp.link) return toast(T("drive.not_linked"));
  runFilesDriveSync("sync");
}
$("#filesDriveMore").onclick = () =>
  showMenu(
    [
      [T("drive.pull_only"), "", () => runFilesDriveSync("pull"), "download"],
      [T("drive.push_only"), "", () => runFilesDriveSync("push"), "upload"],
      [T("drive.unlink"), "", unlinkDriveFolder, "close"],
    ],
    $("#filesDriveMore"),
  );
$("#filesDriveOpen").onclick = () => {
  if (filesp.link?.url) invoke("open_url", { url: filesp.link.url }).catch(() => {});
};
$("#gitBtn").onclick = () => (dockOpen() ? setDock(false) : openGitPanel());
$("#gitClose").onclick = () => setDock(false);
let gitWatchTimer = 0;
const scheduleGitRefresh = (ms = 300) => {
  if (!dockOpen() || gitp.busy) return;
  clearTimeout(gitWatchTimer);
  gitWatchTimer = setTimeout(() => dockOpen() && !gitp.busy && gitRefresh(), ms);
};
listen("git-changed", () => scheduleGitRefresh(300));
window.addEventListener("focus", () => scheduleGitRefresh(150));
document.addEventListener("visibilitychange", () => !document.hidden && scheduleGitRefresh(150));
$("#gitRefresh").onclick = () => {
  if (prTab()) return loadPr();
  // A clone added to the folder since: looked for again.
  dockFolders().forEach((f) => nestedRepos.delete(f));
  gitRefresh();
};
$("#gitDiffClose").onclick = () => {
  closeDiff();
  renderRepos();
};
$("#gitDiffMax").onclick = () => {
  $("#gitPanel").classList.toggle("diff-max");
  applyGitWidth();
};
$("#gitFetch").onclick = () => gitRun("git_fetch");
$("#gitBranch").onclick = () => branchMenu();
/** The branches the active repository can switch to: local ones, then those only on GitHub. */
async function branchMenu() {
  const path = gitp.path;
  if (!path || gitp.busy) return;
  let b;
  try {
    b = await call("git_branches", { path });
  } catch {
    return;
  }
  const wtOf = (name) => gitp.worktrees.find((w) => w.branch === name && w.path !== path);
  const entry = (name, remote) => {
    const wt = !remote && wtOf(name);
    return [
      name,
      wt ? shortPath(wt.path) : "",
      () => (wt ? switchWorktree(wt.path) : switchBranch(path, name)),
      remote ? "download" : "branch",
    ];
  };
  const remote = b.remote.map((n) => entry(n, true));
  if (!b.local.length && !remote.length) return toast(T("git.switch_none"));
  showMenu(
    [...b.local.map((n) => entry(n, false)), "-", remote.length && [T("git.switch_remote"), "", remote, "download"]],
    $("#gitBranch"),
  );
}
/** `git switch`: uncommitted changes come along, after the user agreed; git refuses when they
 * would be overwritten, and the panel says so. */
async function switchBranch(path, branch) {
  const wt = gitp.worktrees.find((w) => w.branch === branch && w.path !== path);
  if (wt) return switchWorktree(wt.path);
  const n = gitp.status?.files.length || 0;
  if (n && !(await confirmAction(T("git.switch_confirm", { n, branch }), T("git.switch_ok")))) return;
  gitp.busy = true;
  renderGitHead();
  const out = $("#gitOut");
  out.hidden = false;
  out.className = "git-out";
  out.textContent = T("git.running");
  const res = await call("git_switch", { path, branch }).catch(() => ({ ok: false, output: "" }));
  gitp.busy = false;
  out.classList.add(res.ok ? "ok" : "ko");
  out.textContent = res.ok ? T("git.switched", { branch }) : `${T("git.switch_failed")}\n${lastLines(res.output)}`;
  gitReadAt.delete(path);
  await gitRefresh();
  requestGitInfo(true);
  updateGitButton();
}
$("#gitPush").onclick = () => gitRun("git_push");
$("#gitPull").onclick = () => gitRun("git_pull");
$("#gitCommit").onclick = async () => {
  const st = gitp.status;
  if (st && !st.files.some((f) => f.staged) && st.files.length) {
    try {
      await call("git_stage", { path: gitp.path, files: st.files.map((f) => f.path) });
    } catch {
      return;
    }
  }
  gitRun("git_commit", { message: $("#gitMsg").value });
};
$("#gitMsg").oninput = syncCommitBtn;
$("#gitMsg").onkeydown = (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === "Enter" && !$("#gitCommit").disabled) $("#gitCommit").click();
};

// Pull request tab: the branch's pull request (gh pr view), or a form for gh pr create.
const prs = { path: null, info: null, commits: [], edited: false, seq: 0, checksTimer: 0 };
function setGitTab(tab) {
  $("#gitPanel").dataset.tab = tab;
  $$("#gitTabs button").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.tab === tab)));
  if (tab === "pr" && prs.path !== gitp.path) loadPr();
  // Back on the tab: the checks may have moved on meanwhile.
  else if (tab === "pr" && !$("#prChecks").hidden) loadPrChecks(prs.seq);
}
$$("#gitTabs button").forEach((b) => (b.onclick = () => setGitTab(b.dataset.tab)));
const prTab = () => $("#gitPanel").dataset.tab === "pr";
async function loadPr() {
  const seq = ++prs.seq;
  prs.path = gitp.path;
  prs.info = null;
  $("#prLoading").hidden = false;
  $("#prWarn").hidden = true;
  $("#prCur").hidden = true;
  $("#prChecks").hidden = true;
  $("#prForm").hidden = true;
  clearTimeout(prs.checksTimer);
  let info;
  try {
    info = await invoke("git_pr_info", { path: gitp.path });
  } catch (e) {
    info = { error: String(e) };
  }
  if (seq !== prs.seq) return;
  prs.info = info;
  $("#prLoading").hidden = true;
  const warn = info.error
    ? info.error
    : !info.gh
      ? T("pr.no_gh")
      : !info.slug
        ? T("pr.no_github")
        : !info.branch
          ? T("pr.detached")
          : "";
  // Not on GitHub: a Forgejo server tea knows shows its pull request and checks instead.
  if (!info.error && !info.slug && (await loadPrChecks(seq))) return;
  $("#prWarn").hidden = !warn;
  $("#prWarn").textContent = warn;
  if (warn) return;
  renderPrCard(info.pr);
  if (info.pr) loadPrChecks(seq);
  // An open pull request gets the new commits on push: no second one.
  $("#prForm").hidden = info.pr?.state === "OPEN";
  if (!$("#prForm").hidden) initPrForm(info);
}
function renderPrCard(pr) {
  const card = $("#prCur");
  card.hidden = !pr;
  if (!pr) return;
  const state = el("span", `pr-st ${pr.isDraft && pr.state === "OPEN" ? "draft" : pr.state}`);
  state.textContent = pr.isDraft && pr.state === "OPEN" ? T("pr.st_draft") : T(`pr.st_${pr.state.toLowerCase()}`);
  const title = el("span", "pr-t", `#${pr.number}  ${pr.title}`);
  title.title = pr.url;
  const into = el("span", "hint mono", pr.baseRefName ? `→ ${pr.baseRefName}` : "");
  const open = el("button", "btn sm", T("pr.open"));
  open.onclick = () => call("open_url", { url: pr.url }).catch(() => {});
  const copy = el("button", "btn sm", T("pr.copy"));
  copy.onclick = () => copyText(pr.url, T("pr.copied"));
  card.replaceChildren(state, title, into, open, copy);
}
// Checks of the branch's pull request (gh pr checks, or Forgejo's runners through tea): read
// again every CHECKS_LIVE while one runs and the tab shows.
const CHECKS_LIVE = 15000;
const CHECK_ORDER = { fail: 0, pending: 1, pass: 2, skipping: 3, cancel: 4 };
const CHECK_MARK = { fail: "✗", pending: "●", pass: "✓", skipping: "–", cancel: "–" };
/** Load the checks; true when the repository is on Forgejo, whose pull request it also shows. */
async function loadPrChecks(seq) {
  clearTimeout(prs.checksTimer);
  let res;
  try {
    res = await invoke("git_pr_checks", { path: prs.path });
  } catch (e) {
    res = { error: String(e) };
  }
  if (seq !== prs.seq) return false;
  const forgejo = res.forge === "forgejo";
  if (forgejo) renderPrCard(res.pr);
  if (forgejo) {
    $("#prWarn").hidden = !!res.pr;
    $("#prWarn").textContent = T("pr.none_forgejo");
  }
  renderPrChecks(res);
  const running = (res.checks || []).some((c) => c.bucket === "pending");
  if (running) prs.checksTimer = setTimeout(() => prTab() && loadPrChecks(seq), CHECKS_LIVE);
  return forgejo;
}
const realTime = (iso) => (iso && !iso.startsWith("0001") ? Date.parse(iso) : NaN);
/** How long a check took, or has been running: "45 s", "3 min 20 s". */
function checkDuration(c) {
  const start = realTime(c.startedAt);
  if (Number.isNaN(start)) return "";
  const end = c.bucket === "pending" ? Date.now() : realTime(c.completedAt);
  const s = Math.max(0, Math.round(((Number.isNaN(end) ? Date.now() : end) - start) / 1000));
  return s < 60 ? T("dur.s", { s }) : T("dur.m_s", { m: Math.floor(s / 60), s: s % 60 });
}
function checkRow(c) {
  const row = el("button", `pr-check ${c.bucket}`);
  row.type = "button";
  row.append(
    el("span", "mk", CHECK_MARK[c.bucket] || "●"),
    el("span", "nm", c.name),
    el("span", "wf", c.workflow || ""),
    el("span", "du", checkDuration(c)),
  );
  row.title = [c.workflow, c.name, c.description, c.link && T("pr.check_open")].filter(Boolean).join("\n");
  row.disabled = !c.link;
  row.onclick = () => openUrl(c.link).catch((err) => toastError(err));
  return row;
}
function renderPrChecks(res) {
  const box = $("#prChecks");
  const checks = [...(res.checks || [])].sort((a, b) => (CHECK_ORDER[a.bucket] ?? 9) - (CHECK_ORDER[b.bucket] ?? 9));
  box.hidden = !res.error && !checks.length;
  if (box.hidden) return box.replaceChildren();
  const n = (b) => checks.filter((c) => c.bucket === b).length;
  const sum = [
    n("fail") && T("pr.checks_failed", { n: n("fail") }),
    n("pending") && T("pr.checks_running", { n: n("pending") }),
    n("pass") && T("pr.checks_passed", { n: n("pass") }),
  ].filter(Boolean);
  const head = el("div", "pr-checks-h");
  const refresh = el("button", "btn sm", T("pr.checks_refresh"));
  refresh.onclick = () => loadPrChecks(prs.seq);
  head.append(el("span", "f-lbl", T("pr.checks")), el("span", "hint", sum.join(" · ")), refresh);
  const body = res.error ? [el("p", "hint warn-text", res.error)] : checks.map(checkRow);
  box.replaceChildren(head, ...body);
}
function initPrForm(info) {
  $("#prHead").textContent = info.branch;
  $("#prBases").replaceChildren(...info.bases.map((b) => new Option(b)));
  $("#prBase").value = info.base || "";
  $("#prOut").hidden = true;
  $("#prDraft").checked = false;
  const g = gitCache.get(gitp.path);
  $("#prPushHint").hidden = !(gitp.status?.ahead || !gitp.status?.upstream || g?.ahead);
  prs.edited = false;
  loadPrCommits(true);
}
async function loadPrCommits(fill) {
  const base = $("#prBase").value.trim();
  const seq = prs.seq;
  prs.commits = [];
  $("#prCommitsN").textContent = "";
  if (!base) return fill && fillPr();
  try {
    prs.commits = await invoke("git_pr_commits", { path: gitp.path, base });
  } catch {
    prs.commits = [];
  }
  if (seq !== prs.seq) return;
  $("#prCommitsN").textContent = T("pr.commits_n", { n: prs.commits.length });
  if (fill) fillPr();
}
/** Title and description from the commits (oldest first) and the repository's template. */
function fillPr() {
  const commits = [...prs.commits].reverse();
  const tpl = (prs.info?.template || "").trim();
  let title = "";
  let body = "";
  if (commits.length === 1) {
    title = commits[0].subject;
    body = commits[0].body;
  } else if (commits.length) {
    title = commits[0].subject;
    body = commits.map((c) => `- ${c.subject}`).join("\n");
  }
  $("#prTitle").value = title;
  $("#prBody").value = [body.trim(), tpl].filter(Boolean).join("\n\n");
  prs.edited = false;
}
$("#prBase").onchange = () => loadPrCommits(!prs.edited);
$("#prTitle").oninput = $("#prBody").oninput = () => (prs.edited = true);
$("#prFill").onclick = () => fillPr();
/** AI-written title and description (odev ai --headless), asked for the commits against the base. */
$("#prAi").onclick = async () => {
  const btn = $("#prAi");
  const base = $("#prBase").value.trim();
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = T("pr.ai_running");
  try {
    const r = await invoke("git_pr_suggest", { path: gitp.path, base, template: prs.info?.template || null });
    $("#prTitle").value = r.title;
    $("#prBody").value = r.body;
    prs.edited = false;
    logRun({ title: T("hist.pr_text"), command: "odev ai --headless …", cwd: gitp.path, ok: true, output: r.title });
  } catch (e) {
    toastError(e);
    logRun({ title: T("hist.pr_text"), command: "odev ai --headless …", cwd: gitp.path, ok: false, output: String(e) });
  } finally {
    btn.disabled = false;
    btn.textContent = label;
  }
};
/** A branch name safe to hand to git and gh: no option, no range, no odd character. */
const validBranch = (b) => /^[\w./-]+$/.test(b) && !/^[-/.]/.test(b) && !b.includes("..");
/**
 * `gh pr create` for the current branch, pushed first when GitHub lacks its last commits (gh
 * cannot push without asking), on GitHub under its upstream's name.
 */
const prScript = (pr) =>
  call("pr_script", {
    path: gitp.path,
    pr: { ...pr, notOnBranch: T("git.not_on_branch"), baseIsBranch: T("pr.base_is_branch", { base: pr.base }) },
  });
$("#prCreate").onclick = async () => {
  const btn = $("#prCreate");
  const args = {
    base: $("#prBase").value.trim(),
    title: $("#prTitle").value,
    body: $("#prBody").value,
    draft: $("#prDraft").checked,
  };
  const out = $("#prOut");
  out.hidden = false;
  out.className = "git-out";
  if (!args.title.trim() || !validBranch(args.base)) {
    out.classList.add("ko");
    out.textContent = args.title.trim() ? T("pr.bad_base", { base: args.base }) : T("pr.no_title");
    return;
  }
  btn.disabled = true;
  out.textContent = T("git.running");
  // gh, and the push before it, in the Output panel: opened by itself on a failure or a question.
  const script = await prScript(args).catch(() => null);
  const res = script
    ? await runOut({
        title: T("hist.pr_create"),
        label: `gh pr create --base ${args.base}${args.draft ? " --draft" : ""}`,
        script,
        cwd: gitp.path,
      })
    : { ok: false, output: "" };
  btn.disabled = false;
  out.classList.add(res.ok ? "ok" : "ko");
  out.textContent = `${res.ok ? T("git.done") : T("git.failed")} ${T("git.see_output")}`;
  gitCache.delete(gitp.path);
  requestGitInfo(true);
  if (!res.ok) return;
  const url = (res.output.match(/https:\/\/github\.com\/\S+\/pull\/\d+/) || [])[0];
  toast(T("pr.created"));
  if (url) call("open_url", { url }).catch(() => {});
  await gitRefresh();
  loadPr();
};

// ------------------------------------------------------------------ folders popover (open conversation)
const popDirs = { dirs: [], initial: "" };
const dirsSig = (dirs) => [...dirs].sort().join("\0");
function renderDirChoices(box, { cwd, dirs, onChange, find }) {
  box.innerHTML = "";
  const extras = recentFolders(10).filter((f) => f !== cwd && f !== state.playground && !dirs.includes(f));
  const list = find.q
    ? find.folders().filter((f) => f !== cwd)
    : [...dirs, ...extras].slice(0, Math.max(6, dirs.length));
  for (const f of list) {
    const selected = dirs.includes(f);
    const c = el("button", "choice dir-opt");
    c.role = "checkbox";
    c.setAttribute("aria-checked", String(selected));
    c.append(...folderLabel(f, find));
    c.title = shortPath(f);
    c.onclick = async () => {
      if (selected) {
        const idx = dirs.indexOf(f);
        if (idx >= 0) dirs.splice(idx, 1);
        onChange();
      } else if (await addDir(dirs, f, cwd)) {
        find.clear();
        onChange();
      }
    };
    box.append(c);
  }
  box.append(...find.note(list.length));
  const other = el("button", "choice other", T("wiz.other_folder"));
  other.onclick = async () => {
    if (await addDirs(dirs, await pickDirs(), cwd)) onChange();
  };
  box.append(other);
}
const popFind = folderFinder($("#popFind"), $("#popDirs"), () => renderDirsPop());
function openDirsPop() {
  const cur = state.current;
  if (!cur || cur.task) return;
  if (!filesDockOpen()) setFilesDock(true);
  const pop = $("#dirsPop");
  pop.hidden = false;
  const cwd = cur.draft.cwd || cur.session?.cwd || "";
  // The conversation's own folder stands apart, always open: only the other folders can change.
  const own = cwd && !isStandaloneCwd(cwd);
  $("#popMainName").textContent = own ? baseName(cwd) : T("pop.no_workspace");
  $("#popCwd").textContent = own ? shortPath(cwd) : "";
  popDirs.dirs = [...cur.draft.dirs];
  popDirs.initial = dirsSig(popDirs.dirs);
  popFind.clear();
  loadFolders(() => !pop.hidden && state.current === cur && renderDirsPop());
  const running = !!(cur.session || state.terms.get(cur.key)?.alive);
  $("#popApply").textContent = running ? T("pop.apply") : T("pop.launch");
  renderDirsPop();
  const rect = $("#filesAddDir").getBoundingClientRect();
  const width = pop.offsetWidth || 380;
  const pad = 12;
  const left = Math.max(pad, Math.min(rect.right - width, window.innerWidth - width - pad));
  pop.style.top = `${Math.round(rect.bottom + 6)}px`;
  pop.style.left = `${Math.round(left)}px`;
  pop.style.right = "auto";
}
function renderDirsPop() {
  const cur = state.current;
  const cwd = cur.draft.cwd || cur.session?.cwd || "";
  renderDirChoices($("#popDirs"), { cwd, dirs: popDirs.dirs, onChange: renderDirsPop, find: popFind });
  renderDirRisks($("#popDirRisk"), popDirs.dirs);
  const running = !!(cur.session || state.terms.get(cur.key)?.alive);
  $("#popApply").hidden = running && dirsSig(popDirs.dirs) === popDirs.initial;
}
function renderDirList(ul, dirs, rerender) {
  ul.innerHTML = "";
  if (!dirs.length) ul.append(el("li", "none", T("dirs.none")));
  dirs.forEach((d, i) => {
    const li = el("li");
    li.append(el("span", "", shortPath(d)));
    li.title = d;
    const x = el("button", "", "✕");
    x.setAttribute("aria-label", T("dirs.remove", { dir: d }));
    x.onclick = () => {
      dirs.splice(i, 1);
      rerender();
    };
    li.append(x);
    ul.append(li);
  });
}
// ------------------------------------------------------------------ instructions (open conversation)
// What the agent is told to follow: every file it reads, in order, in one list; the one picked
// opens in the editor below. A folder of the conversation whose AGENTS.md the agent does not read
// yet gets a row too, so that its instructions can be written from here.
const instr = { cwd: "", dirs: [], data: null, rows: [], path: "" };
async function openInstructions() {
  const cur = state.current;
  if (!cur || cur.task) return;
  instr.cwd = (await conversationDir()) || cur.draft.cwd || "~";
  instr.dirs = [...cur.draft.dirs];
  instr.path = "";
  instr.showAll = false;
  $("#instrSaved").hidden = $("#instrRestart").hidden = true;
  $("#instrModal").hidden = false;
  await loadInstructions();
}
/** Rows for the conversation's folders whose instructions the agent does not read yet. */
function instrFolderRows() {
  return instr.data.folders
    .filter((f) => !f.file || !f.read_by_claude)
    .map((f) => ({
      path: f.file || `${f.dir.replace(/\/+$/, "")}/AGENTS.md`,
      kind: f.added ? "added" : "project",
      depth: 0,
      content: f.content,
      folder: f.dir,
      added: f.added,
      fresh: !f.file,
    }));
}
async function loadInstructions() {
  instr.data = await call("instructions_overview", { cwd: instr.cwd, dirs: instr.dirs });
  const extra = instrFolderRows();
  const extraPaths = new Set(extra.map((r) => r.path));
  instr.rows = [...instr.data.files.filter((f) => !extraPaths.has(f.path)), ...extra];
  if (!instr.rows.some((r) => r.path === instr.path)) instr.path = instrDefaultPath();
  renderInstrFiles();
  renderInstrFile();
}
/** The working folder's own instructions, else the first file read. */
function instrDefaultPath() {
  const own = instr.data.folders.find((f) => !f.added);
  const path = own?.file || instrFolderRows().find((r) => r.folder === own?.dir)?.path;
  return path || instr.rows[0]?.path || "";
}
const instrCurrent = () => instr.rows.find((r) => r.path === instr.path);
function instrStateText(r) {
  if (r.added && !instr.data.added_read) return ["warn", T("instr.state_added_off")];
  if (r.fresh) return ["", T("instr.state_none")];
  if (r.folder) return ["warn", T("instr.state_unread")];
  if (r.skipped) return [r.skipped === "when_needed" ? "" : "warn", T(`instr.skip_${r.skipped}`)];
  return ["ok", T("instr.state_read")];
}
const INSTR_KINDS = ["global", "project", "parent", "local", "added", "nested", "import", "reference"];
function instrRowHint(r) {
  const kind = INSTR_KINDS.includes(r.kind) ? T(`instr.kind_${r.kind}`) : r.kind;
  if (r.fresh) return `${kind} · ${T("instr.row_new")}`;
  if (r.folder) return `${kind} · ${T("instr.row_unread")}`;
  return r.skipped ? `${kind} · ${T(`instr.skip_${r.skipped}`)}` : kind;
}
function renderInstrFiles() {
  const ul = $("#instrFiles");
  ul.innerHTML = "";
  const hiddenRows = instr.rows.filter((r) => (r.skipped || r.folder) && r.path !== instr.path);
  const visible = instr.showAll
    ? instr.rows
    : instr.rows.filter((r) => (!r.skipped && !r.folder) || r.path === instr.path);
  for (const r of visible) {
    const off = r.skipped || r.folder;
    const li = el("li", off ? "skip" : "");
    li.style.paddingLeft = `${8 + Math.min(r.depth, 3) * 12}px`;
    li.tabIndex = 0;
    li.setAttribute("role", "option");
    li.setAttribute("aria-selected", r.path === instr.path ? "true" : "false");
    const meta = el("span", "meta");
    meta.append(el("span", "name", baseName(r.path)), el("span", "hint", instrRowHint(r)));
    li.append(el("span", "dot", off ? "○" : "●"), meta);
    li.title = shortPath(r.path);
    li.onclick = () => selectInstrFile(r.path);
    li.onkeydown = (e) => e.key === "Enter" && selectInstrFile(r.path);
    ul.append(li);
  }
  const more = $("#instrMore");
  more.hidden = !hiddenRows.length;
  more.textContent = instr.showAll ? T("instr.less") : T("instr.more", { n: hiddenRows.length });
}
$("#instrMore").onclick = () => {
  instr.showAll = !instr.showAll;
  renderInstrFiles();
};
async function selectInstrFile(path) {
  if (path === instr.path || !(await mayDiscard($("#instrModal")))) return;
  instr.path = path;
  $("#instrSaved").hidden = true;
  $$("#instrFiles li").forEach((li) =>
    li.setAttribute("aria-selected", li.title === shortPath(path) ? "true" : "false"),
  );
  renderInstrFile();
}
function renderInstrFile() {
  const r = instrCurrent();
  if (!r) return;
  const cur = $("#instrCur");
  cur.textContent = shortPath(r.path);
  cur.title = r.path;
  const [cls, text] = instrStateText(r);
  const st = $("#instrState");
  st.className = `instr-state ${cls}`.trim();
  st.textContent = text;
  st.title = r.path;
  mdSet("instrEd", r.content);
  mdTheme();
}
$("#instrBtn").onclick = openInstructions;
$("#instrSave").onclick = async () => {
  const r = instrCurrent();
  if (!r) return;
  const content = mdGet("instrEd");
  const args = { cwd: instr.cwd, dirs: instr.dirs, content };
  if (r.folder) await call("save_folder_instructions", { ...args, dir: r.folder });
  else await call("save_instruction_file", { ...args, path: r.path });
  await loadInstructions();
  $("#instrSaved").hidden = false;
  $("#instrRestart").hidden = !state.terms.get(state.current?.key)?.alive;
};
$("#instrRestart").onclick = () => {
  $("#instrModal").hidden = true;
  $("#relaunch").click();
};
// ------------------------------------------------------------------ add a file
/** Folder the agent of the open conversation works in, where a handed file goes. */
async function conversationDir() {
  const cur = state.current;
  // Where the running agent really is: odev ai may have put it elsewhere than the folder the
  // conversation was recorded in (its playground, for a personal folder).
  const t = cur && state.terms.get(cur.key);
  if (t?.alive) {
    const live = await invoke("pty_cwd", { id: safeKey(t.respawnKey || cur.key) }).catch(() => null);
    if (live) return live;
  }
  const cwd = cur?.session?.cwd || cur?.draft?.cwd || "";
  // An empty or personal folder makes odev ai fall back to its playground (see workdir.rs).
  const chk = await invoke("check_workdir", { path: cwd || "~" }).catch(() => null);
  if (!chk) return cwd || null;
  return chk.risky ? chk.playground : chk.resolved || cwd;
}
/** A file as the agents mention it: `@name`, or `@"path"` when it has a space or the like. */
const fileMention = (ref) => (/^[\p{L}\p{N}._\-+/]+$/u.test(ref) ? `@${ref}` : `@"${ref}"`);
/** The folder the agent works in, and all those its sandbox shows, that one first. */
async function handDirs(chat) {
  const t = chat?.t || state.terms.get(state.current?.key);
  const live = chat && (await invoke("chat_cwd", { id: chat.id }).catch(() => null));
  const dir = live || (await conversationDir());
  return { dir, dirs: [dir, ...(t?.agentDirs || [])].filter(Boolean) };
}
/** A path as short as it can be mentioned: relative to the folder the agent works in. */
const shortRef = (path, dir) => (dir && path.startsWith(`${dir}/`) ? path.slice(dir.length + 1) : path);
/** Hand files of the computer to the open conversation, as its agent does by itself: a picture
 * inside the message (chat), any other file mentioned where it is. The sandbox shows only the
 * conversation's folders: a file elsewhere is copied into the first one, if the user agrees. */
async function handPaths(paths, chat, chosen = false) {
  const { dir, dirs } = await handDirs(chat);
  const refs = [];
  const away = [];
  let images = 0;
  for (const src of paths) {
    const url = chat?.proto.images(chat) && (await invoke("inline_image", { src }).catch(() => null));
    if (url) {
      chatImageUrl(chat, url);
      images++;
      continue;
    }
    const ref = await invoke("file_in_place", { src, dirs }).catch((e) => handFailed(src, e));
    if (ref) refs.push(ref);
    else if (ref === null) away.push(src);
  }
  if (away.length) refs.push(...(await copyAway(away, dir, chosen && chat)));
  const names = refs.map((r) => shortRef(r, dir));
  if (chat && names.length) chatAttach(chat, names);
  return { names, given: names.length + images };
}
function handFailed(src, error) {
  toast(T("chat.paste_failed", { file: baseName(src), error }), true);
}
/** Files the sandbox does not show, copied into `dir`: their new paths. The user agrees first, or,
 * for files pasted in the chat `undoIn`, can take them back. */
async function copyAway(paths, dir, undoIn = null) {
  if (!dir) toast(T("file.no_dir"), true);
  if (!dir || !(undoIn || (await askCopy(paths, dir)))) return [];
  const refs = [];
  for (const src of paths) {
    const name = await invoke("add_file", { src, dir }).catch((e) => handFailed(src, e));
    if (name) refs.push(`${dir}/${name}`);
  }
  if (filesDockOpen()) refreshFilesPanel();
  if (undoIn && refs.length) toastCopied(undoIn, refs, dir);
  return refs;
}
/** Says where the pasted files were copied, with a button to take them back. */
function toastCopied(chat, refs, dir) {
  const undo = el("button", "toast-copy", T("file.undo"));
  undo.onclick = async () => {
    const gone = refs.map((r) => shortRef(r, dir));
    chat.files = chat.files.filter((f) => !gone.includes(f));
    chatThumbs(chat);
    for (const path of refs) await invoke("undo_add_file", { path }).catch(toastError);
    if (filesDockOpen()) refreshFilesPanel();
    toast(T("file.undone"));
  };
  toast(tn("file.copied", refs.length, { n: refs.length, dir: shortPath(dir) }), false, "", undo, 8000);
}
const askCopy = (paths, dir) =>
  askUser(T("file.copy_text", { files: paths.map(baseName).join(", "), dir: shortPath(dir) }), {
    title: T("file.copy_title"),
    ok: T("file.copy_ok"),
    cancel: T("confirm.cancel"),
    note: T("file.copy_note"),
  });
/** Files dropped, or picked with the File button: to the open chat's message, or mentioned in the
 * terminal's prompt. */
async function addFiles(paths) {
  const cur = state.current;
  if (!cur || cur.task || !paths?.length) return;
  const t = state.terms.get(cur.key);
  if (!t?.alive) return toast(T("file.not_running"), true);
  const chat = chats.get(cur.key);
  if (chat && !chat.ended) return handPaths(paths, chat);
  const { names } = await handPaths(paths);
  if (!names.length) return;
  // No Enter: the mention lands in the prompt being typed, for the user to finish the request.
  const data = names.map((n) => `${fileMention(n)} `).join("");
  invoke("pty_write", { id: safeKey(t.respawnKey || cur.key), data }).catch(() => {});
  t.term.focus();
}
$("#addFileBtn").onclick = async () => {
  const picked = await dialog.open({ multiple: true, directory: false }).catch(() => null);
  if (picked) addFiles(Array.isArray(picked) ? picked : [picked]);
};
// Files dropped on the window go to the Files panel (when dropped there), New conversation, or the open conversation.
try {
  window.__TAURI__.webview?.getCurrentWebview().onDragDropEvent((e) => {
    const type = e.payload.type;
    if (type === "enter" || type === "over") {
      $("#filesPanel").classList.toggle("drop-over", isOverFilesPanel(e.payload.position));
      return;
    }
    $("#filesPanel").classList.remove("drop-over");
    if (type !== "drop") return;
    if (isOverFilesPanel(e.payload.position)) addFilesToFilesPanel(e.payload.paths);
    else if (wizVisible() && (wiz.mode === "conv" || isTaskMode())) addWizPaths(e.payload.paths);
    else addFiles(e.payload.paths);
  });
} catch {
  /* no drag and drop API: the button still works */
}

$("#filesAddDir").onclick = () => ($("#dirsPop").hidden ? openDirsPop() : ($("#dirsPop").hidden = true));
$("#closeDirs").onclick = () => ($("#dirsPop").hidden = true);
$("#popApply").onclick = () => {
  $("#dirsPop").hidden = true;
  return applyConvDirs(popDirs.dirs);
};
/** Give the open conversation these other folders, saved, and (re)start it with them. */
async function applyConvDirs(dirs) {
  const cur = state.current;
  cur.draft.dirs = [...dirs];
  if (cur.session) {
    const s = keptSettings(cur.draft);
    await call("set_conv_settings", { id: cur.session.id, settings: s });
    state.settings[cur.session.id] = s;
    await relaunch();
  } else if (state.terms.get(cur.key)?.alive || launching.has(cur.key)) {
    await relaunch();
  } else {
    await launch();
  }
}

// ------------------------------------------------------------------ new conversation wizard
// One screen per mode: a conversation (working folder, other folders, first message), or a demo
// database fed by odoo-feeder, after which a conversation opens on it. It opens on a
// conversation, then on the mode last started. The Odoo database or version, if any, is
// simply said in the first message.
const WIZ_STEPS = { conv: ["cwd"], feed: ["feed"], demo: ["demo"], analyze: ["task"], scaffold: ["task"] };
// panel: the chip of a conversation whose settings are open under the message (folder, dirs, db).
const wiz = { mode: "conv", step: 0, panel: "", draft: null, targets: null, open: false, active: false, dirty: false };
const wizStep = () => WIZ_STEPS[wiz.mode][wiz.step];
const wizVisible = () => wiz.active || !state.current;

// ------------------------------------------------------------------ task analysis / scaffold
// Odesk only starts the command: odev reads the copied task from the clipboard itself. It
// runs in the working folder picked above it, as typed in a terminal there: analyze looks for
// the client's repository from it, scaffold writes the module in it (its --path default).
const ATTACHMENTS = "~/.local/share/odesk/attachments";
const isTaskMode = () => wiz.mode === "analyze" || wiz.mode === "scaffold";
const hasHostedInfo = () => isTaskMode() && !!state.taskCommands?.hosted_info;
const taskUrlActive = (d) => hasHostedInfo() && !!d?.taskUrlOpen;
const needsTaskClone = (d) =>
  hasHostedInfo() &&
  d?.taskDb?.status === "ok" &&
  !!d.taskDb.info?.repository &&
  !d.taskDb.info.cloned &&
  d.cwd === d.taskDb.info.repo_path;
function resetTaskDb(d) {
  d.taskDb = { status: "idle", info: null, error: "", code: "", seq: (d.taskDb?.seq || 0) + 1 };
}
function renderTaskUrl(d) {
  const open = taskUrlActive(d);
  $("#taskUrlPanel").hidden = !open;
  if (!open) return;
  if ($("#taskDbUrl").value !== d.taskDbUrl) $("#taskDbUrl").value = d.taskDbUrl || "";
  $("#taskDbCheck").disabled = !d.taskDbUrl?.trim() || d.taskDb?.status === "checking";
  renderTaskDbStatus(d.taskDb);
}
function renderTaskDbStatus(db) {
  const elStatus = $("#taskDbStatus");
  if (!db || db.status === "idle") {
    elStatus.hidden = true;
    elStatus.replaceChildren();
    return;
  }
  elStatus.hidden = false;
  elStatus.classList.toggle("ok", db.status === "ok");
  elStatus.classList.toggle("err", db.status === "error");
  if (db.status === "checking") {
    elStatus.replaceChildren(el("span", "btn-spin"), el("span", "", T("task.url_checking")));
    return;
  }
  if (db.status === "error") {
    if (db.code === "reason") return renderTaskDbReason(elStatus);
    const nodes = [el("span", "", `✕ ${db.code === "auth" ? T("task.url_auth") : db.error}`)];
    if (db.code === "auth") {
      const btn = el("button", "btn sm", T("task.url_signin"));
      btn.type = "button";
      btn.onclick = () => signInTaskDb();
      nodes.push(btn);
    }
    elStatus.replaceChildren(...nodes);
    return;
  }
  const info = db.info;
  const parts = [
    info.platform,
    info.version,
    info.repository && (info.branch ? `${info.repository} (${info.branch})` : info.repository),
  ].filter(Boolean);
  const nodes = [el("span", "", `✓ ${parts.join(" · ") || info.name}`)];
  if (info.repository) {
    nodes.push(el("span", "task-url-badge", T(info.cloned ? "task.url_cloned" : "task.url_to_clone")));
  } else {
    nodes.push(el("span", "hint", T("task.url_no_repo")));
  }
  elStatus.replaceChildren(...nodes);
}
function renderTaskDbReason(elStatus) {
  elStatus.classList.remove("err");
  const inp = el("input", "input");
  inp.type = "text";
  inp.placeholder = T("task.url_reason_ph");
  inp.value = wiz.draft?.taskDbReason || "";
  const submit = () => {
    const val = inp.value.trim();
    if (!val || !wiz.draft) return;
    wiz.draft.taskDbReason = val;
    checkTaskDbUrl(val);
  };
  inp.oninput = () => {
    if (wiz.draft) wiz.draft.taskDbReason = inp.value;
  };
  inp.onkeydown = (e) => {
    if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) {
      e.preventDefault();
      submit();
    }
  };
  const btn = el("button", "btn sm", T("task.url_reason_go"));
  btn.type = "button";
  btn.onclick = submit;
  elStatus.replaceChildren(el("span", "", T("task.url_reason")), inp, btn);
  queueMicrotask(() => inp.focus());
}
function defaultTaskDbReason(d) {
  if (d.taskDbReason?.trim()) return d.taskDbReason.trim();
  const id = taskIdOf(d.taskId) || taskCopy?.task || "";
  return id ? `Task #${id}` : "";
}
async function checkTaskDbUrl(explicitReason = "") {
  const d = wiz.draft;
  if (!d) return;
  const target = (d.taskDbUrl || "").trim();
  if (!target) return;
  const reason = explicitReason.trim() || defaultTaskDbReason(d) || null;
  const seq = (d.taskDb?.seq || 0) + 1;
  d.taskDb = { status: "checking", info: null, error: "", code: "", seq };
  renderWizard();
  try {
    const info = await invoke("hosted_db_info", { target, reason });
    if (wiz.draft !== d || d.taskDb?.seq !== seq) return;
    d.taskDb = { status: "ok", info, error: "", code: "", seq };
    // Only a repository found replaces the folder: a database without one (most of Odoo
    // Online) or a check that failed leaves the folder the user had.
    if (info.repo_path) d.cwd = info.repo_path;
  } catch (err) {
    if (wiz.draft !== d || d.taskDb?.seq !== seq) return;
    const code = typeof err === "object" && err?.code ? err.code : "error";
    const msg = typeof err === "object" && err?.message ? err.message : String(err);
    d.taskDb = { status: "error", info: null, error: msg, code, seq };
  }
  renderWizard();
}
function signInTaskDb() {
  const target = (wiz.draft?.taskDbUrl || "").trim();
  if (!target) return;
  runOdevTask(T("task.title_signin"), ["info", target], (ok) => {
    if (ok === true && wiz.draft?.taskDbUrl?.trim() === target) checkTaskDbUrl();
  });
}
/** Scaffold can start on a plan the user approves before anything is written: Claude Code only. */
const offersPlan = (d) => wiz.mode === "scaffold" && !!state.taskCommands?.scaffold_plan && d.cli === "claude";
function taskArgs(d, docs) {
  // The analysis command is `analysis` in today's plugins, `analyze` in older ones.
  const name = wiz.mode === "analyze" ? state.taskCommands?.analyze || "analyze" : wiz.mode;
  const args = [name, "--paste"];
  // analysis and scaffold are `odev ai` aliases: the agent is picked the same way.
  if (d.cli) args.push("--cli", cliFlag(d.cli));
  const server = aiServerFlag({ draft: d });
  if (server) args.push(server);
  // Bound to a Ps-Tools task, the analysis is delivered there: the only session allowed to write.
  const task = wiz.mode === "analyze" && state.taskCommands?.analyze_task && taskIdOf(d.taskId);
  if (task) args.push("--task", task);
  if (offersPlan(d) && d.taskPlan) args.push("--plan");
  // The documents of the task (a spec as a PDF...) are copies in a folder of their own, opened to
  // the agent next to the working folder and named in the note: none of it lands in the repository.
  if (docs?.names.length) args.push("-d", docs.dir);
  // The note goes as the typed prompt, as for `odev ai`: odev puts the pasted task after it.
  const note = [docs?.names.length && T("task.docs_note", { files: docs.names.join(", ") }), d.taskComment?.trim()];
  if (note.some(Boolean)) args.push(note.filter(Boolean).join(" "));
  return args;
}
const taskCommand = (d, docs) => `odev ${taskArgs(d, docs).map(shq).join(" ")}`;
/** A task terminal running `odev <args>`, its line written by the backend. */
async function runOdevTask(title, args, after, cwd = "", opts = {}) {
  const command = await call("odev_command", { args }).catch(() => null);
  if (command) return runTask(title, command, after, cwd, opts);
}
// The task id, typed or pasted as its link (…/my-tasks/123456, …/project.task/123456, #id=123456).
function taskIdOf(value) {
  const v = (value || "").trim();
  if (/^\d+$/.test(v)) return v;
  // The last one: on a sub-task the url names its parent first (…/tasks/1/project.task/2).
  return [...v.matchAll(/(?:[?#&]id=|\/(?:tasks?|my-tasks|project\.task)\/)(\d+)/g)].pop()?.[1] || "";
}
// What the clipboard holds, asked when the task step shows and when the window comes back: a
// description copied out of Odoo is read by odev at once (no Enter in the terminal), and the
// browser may name its task (Chrome does, Firefox does not).
// One check at a time: focus comes and goes in bursts, and checks run together answered apart.
// Also run with the wizard closed: a copy made with the browser button is offered (offerTaskCopy).
let taskCopy = null;
let taskCopyBusy = false;
async function checkTaskCopy() {
  const modes = wizModesOn();
  if (taskCopyBusy || !(modes.analyze || modes.scaffold)) return;
  taskCopyBusy = true;
  taskCopy = await call("task_copy").catch(() => null);
  taskCopyBusy = false;
  if (wizVisible() && isTaskMode()) renderTaskCopy();
  offerTaskCopy();
}
/** The task's page on odoo.com, to check it is the one copied. */
const taskUrl = (id) => `https://www.odoo.com/odoo/project.task/${id}`;
function renderTaskCopy() {
  const box = $("#taskCopy");
  const copied = !!taskCopy?.odoo;
  // Once a task is copied, the steps telling to copy one read as a warning: only the copy shows.
  $(".task-steps").hidden = copied;
  box.hidden = !taskCopy;
  if (!taskCopy) return;
  const { task, title } = taskCopy;
  const delivers = wiz.mode === "analyze" && state.taskCommands?.analyze_task;
  box.classList.toggle("ok", copied);
  if (!copied) return void (box.textContent = T("task.copy_none"));
  let head = T(delivers ? "task.copy_no_id" : "task.copy_odoo");
  if (task) head = T(title ? "task.copy_task_title" : "task.copy_task", { id: task, title });
  const which = el("span", "task-copy-which", `${T("task.copy_other")} `);
  if (task) {
    const open = el("a", "", T("task.copy_open", { id: task }));
    open.href = "#";
    open.onclick = (e) => {
      e.preventDefault();
      openUrl(taskUrl(task)).catch((err) => toastError(err));
    };
    which.append(open);
  }
  box.replaceChildren(el("span", "", head), which);
}
function renderWizTask(d) {
  renderTaskCopy();
  $("#taskIdBox").hidden = !(wiz.mode === "analyze" && state.taskCommands?.analyze_task);
  $("#taskId").value = d.taskId || "";
  $("#taskComment").value = d.taskComment || "";
  $("#taskPlanBox").hidden = !offersPlan(d);
  $("#taskPlan").checked = !!d.taskPlan;
  const docs = { dir: `${ATTACHMENTS}/…`, names: d.files.map((f) => f.name) };
  const cmd = taskCommand(d, docs);
  $("#taskCmd").textContent = d.cwd ? `${shortPath(d.cwd)} $ ${cmd}` : cmd;
}
$("#taskId").oninput = (e) => {
  wiz.draft.taskId = e.target.value;
  renderWizTask(wiz.draft);
};
$("#taskPlan").onchange = (e) => {
  wiz.draft.taskPlan = e.target.checked;
  renderWizTask(wiz.draft);
};
$("#taskComment").oninput = (e) => {
  wiz.draft.taskComment = e.target.value;
  renderWizTask(wiz.draft);
};

// ------------------------------------------------------------------ browser button (bookmarklet)
// A bookmark dragged to the browser's bar: on an Odoo task it copies the task as Odoo's editor
// does (odev then reads it at once), with a mark giving its id, the click and the client's
// database when the task names one (task_copy.rs). The database is read with a synchronous
// request: the copy has to stay within the click, which an awaited one would outlast.
// Back in Odesk, that copy is offered once: analyze the task or write the module.

/** Runs in the Odoo page, from its source made one line: no line comment in it. `M`: its texts. */
function odeskTaskCopy(M) {
  const say = (msg) => {
    const box = document.createElement("div");
    box.textContent = msg;
    box.style.cssText =
      "position:fixed;z-index:2147483647;top:16px;right:16px;max-width:380px;padding:12px 16px;border-radius:8px;" +
      "background:#1f2937;color:#fff;font:14px/1.45 system-ui,sans-serif;box-shadow:0 6px 20px rgba(0,0,0,.3)";
    document.body.appendChild(box);
    setTimeout(() => box.remove(), 6000);
  };
  const field = document.querySelector('.o_form_view [name="description"]');
  if (!field) return say(M.notTask);
  const body = field.querySelector(".odoo-editor-editable, .o_readonly, .note-editable") || field;
  const rgba = (css) => (css.match(/[\d.]+/g) || []).map(Number).concat(1).slice(0, 4);
  const backdrop = (node) => {
    for (let at = node; at && at.nodeType === 1; at = at.parentElement) {
      const bg = rgba(getComputedStyle(at).backgroundColor);
      if (bg[3] > 0.5) return bg;
    }
    return [255, 255, 255, 1];
  };
  const unseen = (node) => {
    const st = getComputedStyle(node);
    if (st.display === "none" || st.visibility === "hidden" || Number(st.opacity) < 0.1) return true;
    const box = node.getBoundingClientRect();
    if (st.overflow !== "visible" && (box.width < 2 || box.height < 2) && node.textContent.trim()) return true;
    const ownText = [...node.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
    if (!ownText) return false;
    if (parseFloat(st.fontSize) < 4) return true;
    const ink = rgba(st.color);
    const bg = backdrop(node);
    return ink[3] < 0.1 || Math.abs(ink[0] - bg[0]) + Math.abs(ink[1] - bg[1]) + Math.abs(ink[2] - bg[2]) < 40;
  };
  const shown = body.cloneNode(true);
  const copies = [...shown.querySelectorAll("*")];
  let hidden = 0;
  [...body.querySelectorAll("*")].forEach((node, i) => {
    if (shown.contains(copies[i]) && unseen(node)) {
      copies[i].remove();
      hidden += 1;
    }
  });
  const notes = document.createTreeWalker(shown, NodeFilter.SHOW_COMMENT);
  const comments = [];
  while (notes.nextNode()) comments.push(notes.currentNode);
  comments.forEach((c) => c.remove());
  const nameField = document.querySelector('.o_form_view [name="name"]');
  const title = (nameField?.querySelector("textarea, input")?.value || nameField?.innerText || "").trim();
  const url = location.href;
  const onOdooCom = /(^|\.)odoo\.com$/.test(location.hostname);
  const otherModel = /[#&?]model=/.test(url) && !/[#&?]model=project\.task(&|$)/.test(url);
  const found = [...url.matchAll(/(?:[?#&]id=|\/(?:tasks?|my-tasks|project\.task)\/)(\d+)/g)].pop();
  const id = onOdooCom && !otherModel && found ? found[1] : "";
  let db = "";
  if (id) {
    try {
      const rq = new XMLHttpRequest();
      rq.open("POST", "/web/dataset/call_kw/project.task/read", false);
      rq.setRequestHeader("Content-Type", "application/json");
      const args = [[+id], ["saas_database_url"]];
      rq.send(
        JSON.stringify({
          jsonrpc: "2.0",
          method: "call",
          params: { model: "project.task", method: "read", args, kwargs: {} },
        }),
      );
      const dbUrl = JSON.parse(rq.responseText).result?.[0]?.saas_database_url;
      if (dbUrl) db = new URL(dbUrl).hostname;
    } catch {
      db = "";
    }
  }
  const box = document.createElement("div");
  if (title) box.appendChild(document.createElement("h1")).textContent = title;
  box.appendChild(document.createElement("div")).innerHTML = shown.innerHTML;
  const line = box.appendChild(document.createElement("p"));
  line.append(M.task + " ");
  const link = line.appendChild(document.createElement("a"));
  link.href = link.textContent = url;
  const html = box.innerHTML;
  const plain = shown.textContent
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  const text = [title, plain, M.task + " " + url].filter(Boolean).join("\n\n");
  const onCopy = (e) => {
    e.preventDefault();
    e.stopImmediatePropagation();
    e.clipboardData.setData("text/html", html);
    e.clipboardData.setData("text/plain", text);
    e.clipboardData.setData("application/vnd.odoo.odoo-editor", html);
    const mark = [id, Date.now(), db, encodeURIComponent(title.slice(0, 200))].join(":");
    e.clipboardData.setData("text/x-odesk-task", "odesk-task:" + mark + ";");
  };
  window.addEventListener("copy", onCopy, true);
  const copied = document.execCommand("copy");
  window.removeEventListener("copy", onCopy, true);
  const dropped = hidden ? " " + (hidden === 1 ? M.hiddenOne : M.hiddenOther.replace("{n}", hidden)) : "";
  say(copied ? M.copied + dropped : M.failed);
  if (copied) location.href = "odesk://task";
}
function bookmarkletHref() {
  const M = {
    notTask: T("bm.not_task"),
    copied: T("bm.copied"),
    failed: T("bm.failed"),
    task: T("bm.task_line"),
    hiddenOne: T("bm.hidden_one"),
    hiddenOther: T("bm.hidden_other"),
  };
  const src = odeskTaskCopy.toString().replace(/\n\s*/g, " ");
  return `javascript:${encodeURIComponent(`(${src})(${JSON.stringify(M)});void 0`)}`;
}
const escHtml = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
/** The picture of the page: a browser, its bookmarks bar, an arrow from the button up to it. The
 * button itself is the real bookmark, laid over the picture (`.bm`): the one to drag. */
function bookmarkletPicture(href) {
  const name = escHtml(T("bm.name"));
  const drag = escHtml(T("bm.svg_drag"));
  return `<div class="shot"><svg viewBox="0 0 640 300" role="img" aria-label="${drag}" xmlns="http://www.w3.org/2000/svg">
<defs><marker id="tip" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
<path d="M0 0L10 5L0 10z" fill="#1a73e8"/></marker></defs>
<rect x="1" y="1" width="638" height="298" rx="12" fill="#fff" stroke="#c9ced6"/>
<path d="M1 13a12 12 0 0 1 12-12h614a12 12 0 0 1 12 12v33H1z" fill="#e8eaed"/>
<rect x="16" y="12" width="170" height="34" rx="8" fill="#fff"/>
<rect x="30" y="25" width="110" height="8" rx="4" fill="#dadce0"/>
<circle cx="584" cy="25" r="6" fill="#bdc1c6"/><circle cx="604" cy="25" r="6" fill="#bdc1c6"/>
<circle cx="624" cy="25" r="6" fill="#bdc1c6"/>
<rect x="16" y="56" width="608" height="30" rx="15" fill="#f1f3f4"/>
<text x="38" y="76" font-family="system-ui,sans-serif" font-size="13" fill="#5f6368">www.odoo.com/odoo/project/…/tasks/…</text>
<rect x="16" y="101" width="70" height="20" rx="10" fill="#e8eaed"/>
<rect x="94" y="101" width="56" height="20" rx="10" fill="#e8eaed"/>
<rect x="162" y="98" width="128" height="26" rx="13" fill="#e8f0fe" stroke="#1a73e8" stroke-width="1.5" stroke-dasharray="5 4"/>
<text x="226" y="115" text-anchor="middle" font-family="system-ui,sans-serif" font-size="12" font-weight="600" fill="#1a73e8">${name}</text>
<text x="302" y="115" font-family="system-ui,sans-serif" font-size="12" fill="#5f6368">← ${escHtml(T("bm.svg_bar"))}</text>
<line x1="1" y1="132" x2="639" y2="132" stroke="#dadce0"/>
<rect x="40" y="160" width="220" height="10" rx="5" fill="#eceef1"/><rect x="40" y="182" width="180" height="10" rx="5" fill="#eceef1"/>
<rect x="40" y="204" width="200" height="10" rx="5" fill="#eceef1"/>
<path d="M410 214C400 168 300 176 236 134" fill="none" stroke="#1a73e8" stroke-width="2.5" stroke-dasharray="7 5" marker-end="url(#tip)"/>
<text x="435" y="284" text-anchor="middle" font-family="system-ui,sans-serif" font-size="13" fill="#1a73e8">${drag}</text>
</svg><a class="bm" href="${href}" title="${escHtml(T("bm.drag_tip"))}">${name}</a></div>`;
}
const BOOKMARKLET_CSS = `body{margin:0;background:#f6f7f9;color:#1f2328;font:16px/1.55 system-ui,sans-serif}
main{max-width:720px;margin:40px auto;padding:0 24px}h1{font-size:1.6rem;margin:0 0 8px}.lead{color:#57606a;margin:0}
.shot{position:relative;margin:24px 0}.shot svg{display:block;width:100%;height:auto}ol{padding-left:22px}li{margin:14px 0}
.bm{position:absolute;left:56.25%;top:73.33%;width:23.44%;height:12.67%;display:flex;align-items:center;
justify-content:center;border-radius:999px;background:#714b67;color:#fff;font-weight:600;text-decoration:none;
font-size:clamp(12px,2.2vw,15px);cursor:grab;box-shadow:0 2px 8px rgba(113,75,103,.45)}.bm:hover{background:#5e3d55}
details{margin-top:32px;color:#57606a}summary{cursor:pointer}textarea{box-sizing:border-box;width:100%;margin-top:8px;
font:12px/1.4 monospace}`;
/** The install page, opened in the browser: the button can only be dragged to its bar from there. */
function bookmarkletPage() {
  const t = (key, vars) => escHtml(T(key, vars));
  const href = escHtml(bookmarkletHref());
  const keys = (letter) => (IS_MAC ? `⌘ ⇧ ${letter}` : `Ctrl + Shift + ${letter}`);
  return `<!DOCTYPE html>
<html lang="${escHtml(getLang())}"><head><meta charset="utf-8"><title>${t("bm.page_title")}</title>
<style>${BOOKMARKLET_CSS}</style></head><body><main>
<h1>${t("bm.page_title")}</h1><p class="lead">${t("bm.page_lead")}</p>
${bookmarkletPicture(href)}
<ol><li>${t("bm.step_bar", { keys: keys("B") })}</li>
<li>${t("bm.step_drag")}</li>
<li>${t("bm.step_use")} ${t("bm.step_allow")}</li></ol>
<details><summary>${t("bm.manual")}</summary><p>${t("bm.manual_how", { keys: IS_MAC ? "⌘ D" : "Ctrl + D" })}</p>
<textarea readonly rows="5">${href}</textarea></details>
</main></body></html>`;
}
$("#bookmarkletInstall").onclick = () => {
  const browser = browserForUrl("https://www.odoo.com/");
  call("open_bookmarklet_page", { html: bookmarkletPage(), browser, lang: getLang() }).catch(() => {});
};
const BOOKMARKLET_SEEN = "odesk.bookmarkletSeen";
/** A task copied with the browser button, offered once per click: in the open task wizard its id
 * fills the empty field, elsewhere a banner offers the ways to start that odev knows. */
/** The empty fields of the draft filled from the copied task: its id, and its database, checked
 * at once (with the task as the reason Odoo's support asks for) so the folder of its repository
 * is picked before the user starts. */
function fillFromTaskCopy(d) {
  if (!d || !taskCopy) return;
  const { task, db } = taskCopy;
  if (task && !d.taskId?.trim()) d.taskId = task;
  const check = db && hasHostedInfo() && !d.taskDbUrl?.trim();
  if (check) {
    d.taskDbUrl = db;
    d.taskUrlOpen = true;
    d.driveOpen = false;
    resetTaskDb(d);
  }
  renderWizard();
  if (check && wiz.draft === d) checkTaskDbUrl();
}
function offerTaskCopy() {
  if (!state.bookmarkletOk) return;
  const stamp = taskCopy?.stamp;
  if (!stamp || localStorage.getItem(BOOKMARKLET_SEEN) === stamp) return;
  localStorage.setItem(BOOKMARKLET_SEEN, stamp);
  const id = taskCopy.task || "";
  if (wizVisible() && isTaskMode()) {
    $("#taskBanner").hidden = true;
    fillFromTaskCopy(wiz.draft);
    return;
  }
  const bar = $("#taskBanner");
  const modes = ["analyze", "scaffold"].filter((m) => wizModesOn()[m]);
  const buttons = modes.map((mode, i) => {
    const btn = el("button", i ? "btn sm" : "btn sm primary", T(`wiz.mode_${mode}`));
    btn.onclick = () => {
      bar.hidden = true;
      openWizard(undefined, mode);
      fillFromTaskCopy(wiz.draft);
    };
    return btn;
  });
  const close = el("button", "btn sm", T("bm.dismiss"));
  close.onclick = () => (bar.hidden = true);
  const db = taskCopy.db || "";
  const title = taskCopy.title ? ` “${taskCopy.title}”` : "";
  const text = id ? T(db ? "bm.ready_db" : "bm.ready", { id: id + title, db }) : T("bm.ready_noid");
  bar.replaceChildren(el("span", "upd-ic", "✓"), el("span", "upd-txt", text), ...buttons, close);
  bar.hidden = false;
}

function initWizDraft(cwd) {
  loadWizTargets();
  loadWizNetFilter();
  loadAiServers();
  // Global "+ New conversation" starts with no workspace selected (so a new client never
  // accidentally lands in the previous client's folder). Explicit "+" on a workspace pre-fills it.
  if (cwd === undefined) cwd = PROJECT || "";
  if (state.playground === undefined) {
    state.playground = null;
    invoke("check_workdir", { path: "~" })
      .then((r) => {
        state.playground = r?.playground || null;
        if (wizVisible()) renderWizard();
      })
      .catch(() => {});
  }
  if (state.defaultProjectsDir === undefined) {
    state.defaultProjectsDir = "";
    invoke("default_projects_dir")
      .then((p) => {
        state.defaultProjectsDir = p || "";
        renderProjectsDirSetting();
        if (wizVisible()) renderWizard();
        renderList();
      })
      .catch(() => {});
  }
  wiz.mode = "conv";
  wiz.step = 0;
  wiz.panel = "";
  wiz.dirty = false;
  resetWizScan();
  wiz.draft = {
    cwd: "",
    dirs: [],
    model: "",
    effort: "",
    mode: "",
    yolo: false,
    net: "",
    server: "", // Claude's: "" the default one, "anthropic", or a settings file
    cli: "",
    db: "",
    dbConfirm: "",
    version: "",
    prompt: "",
    taskUrlOpen: false,
    taskDbUrl: "",
    taskDb: { status: "idle", info: null, error: "", auth: false, seq: 0 },
    taskPlan: true,
    files: [], // documents to hand over: { name, path } picked or dropped, { name, data } pasted
    feed: {
      url: "",
      login: "",
      db: "",
      scope: "",
      company: "",
      website: "",
      size: "medium",
      template: "",
      ...(state.prefs.lastFeed || {}),
    },
    demo: demoDraft(),
  };
  if (typeof cwd === "string" && cwd && !isStandaloneCwd(cwd)) {
    wiz.mode = "conv";
    setWizCwd(wiz.draft, cwd);
  }
  refreshYoloOk().then((changed) => {
    if (!changed || !wiz.draft) return;
    // Its default follows: a folder that starts in yolo gets the box ticked once authorized.
    if (wiz.draft.cwd) wiz.draft.yolo = yoloFor(wiz.draft.cwd);
    if (wizVisible()) renderWizard();
  });
}
function focusWizard() {
  if (!wiz.draft) initWizDraft();
  wiz.open = true;
  wiz.active = true;
  closeWizDocks();
  applyBrand();
  renderProfileBadge();
  for (const t of state.terms.values()) {
    if (!t.el.hidden) {
      t.scrollLine = t.term.scrollAnchor().line;
    }
    t.el.hidden = true;
  }
  $("#empty").hidden = false;
  $("#termSecGate").hidden = true;
  wizFindCwd.clear();
  wizFindDirs.clear();
  renderWizard();
  loadFolders(() => wizVisible() && wiz.draft && renderWizard());
  renderWizFiles();
  renderTabs();
  syncConvBar();
  checkTaskCopy();
  renderTip();
  // A conversation starts with what to ask: the cursor waits there.
  $(wiz.mode === "conv" ? "#wizPrompt" : "#wizNext").focus();
}
/** New conversation has no side panel: what they show is the conversation left's, which finds its own
 * again. */
function closeWizDocks() {
  showPanel();
  updateGitButton();
  updateFilesButton();
}
/** `mode`: conv, or one of the other ways to start picked in the ▾ menu of "+". */
function openWizard(cwd, mode = "conv") {
  // Reuse the open New conversation tab if the user already started editing it; otherwise
  // pre-fill from the active conversation (or the requested folder).
  if (!wiz.open || !wiz.dirty || cwd !== undefined) initWizDraft(cwd);
  if (wiz.mode !== mode) Object.assign(wiz, { mode, step: 0 });
  focusWizard();
}
/** The ways to start besides a conversation: the demo database once switched on in Settings →
 * Interface, the task ones when the installed odev reads a pasted task. */
function wizModesOn() {
  const tc = state.taskCommands || {};
  return {
    conv: true,
    analyze: !!tc.analyze,
    scaffold: !!tc.scaffold,
    feed: !!state.prefs.feeder,
    demo: !!state.prefs.demo,
  };
}
const WIZ_MODE_MENU = [
  ["analyze", "wiz.mode_analyze", "file"],
  ["scaffold", "wiz.mode_scaffold", "code"],
  ["feed", "wiz.mode_feed", "sparkles"],
  ["demo", "wiz.mode_demo", "film"],
];
/** The ▾ of "+": the other ways to start, then the windows. */
function showNewMenu(anchor) {
  const cwd = currentCwd();
  const on = wizModesOn();
  showMenu(
    [
      [T("head.new"), "Ctrl+N", () => openWizard(), "plus"],
      [T("head.quick_new"), "Ctrl+Alt+N", () => quickCreate(), "zap"],
      ...WIZ_MODE_MENU.filter(([m]) => on[m]).map(([m, key, ic]) => [T(key), "", () => openWizard(undefined, m), ic]),
      "-",
      cwd &&
        PROJECT !== cwd && [T("win.open_here", { name: baseName(cwd) }), "", () => openProjectWindow(cwd), "window"],
      [T("win.open_pick"), "", pickProjectWindow, "window"],
    ],
    anchor,
  );
}
function closeWizard() {
  wiz.open = false;
  wiz.active = false;
  wiz.dirty = false;
  if (state.current && state.terms.has(state.current.key)) {
    showCurrent();
    renderTabs();
  } else if (state.terms.size > 0) {
    openTabKey(neighborKey(null) ?? tabOrder().at(-1));
  } else {
    initWizDraft();
    renderWizard();
    renderWizFiles();
    renderTabs();
  }
}
/** The AI last started in `cwd`'s profile, else anywhere: each profile (work, personal…) has
 * its usual one. */
const lastCliFor = (cwd) => state.prefs.lastCliByProfile?.[profileForCwd(cwd)?.id] || state.prefs.lastCli || "";
function rememberCli(cwd, cli) {
  state.prefs.lastCli = cli;
  const id = profileForCwd(cwd)?.id;
  if (id) state.prefs.lastCliByProfile = { ...state.prefs.lastCliByProfile, [id]: cli };
}
/** A conversation starts in `cwd` with `cli`: the AI offered next time, in a folder offered again. */
function noteStart(cwd, cli) {
  if (cli) rememberCli(cwd, cli);
  if (isHiddenFolder(cwd)) setHiddenFolder(cwd, false);
  savePrefs();
}
/** With one AI there is nothing to pick: odev's own default, unless the project names this very AI
 * or it is Claude with a choice of server, which has to be started as such. */
function onlyAgent(on, project) {
  if (project && on.includes(project)) return project;
  return on[0] === "claude" && state.aiOptions?.settings ? "claude" : "";
}
function pickQuickAgent(cwd, preferred) {
  const on = usableAgents();
  const project = agentFor(cwd);
  if (on.length < 2) return onlyAgent(on, project);
  const cli = preferred || project || lastCliFor(cwd);
  return on.includes(cli) ? cli : on[0];
}
async function ensureConvCwd(cwd) {
  if (cwd) return cwd;
  try {
    return await invoke("create_conv_folder", {
      projectsDir: state.prefs.projectsDir || null,
      name: null,
    });
  } catch (e) {
    toast(String(e), true);
    return "";
  }
}
/** New conversation, in a folder that asks for a look first: with the AI picked, if one was. */
function openWizardWith(cwd, ai) {
  openWizard(cwd);
  if (!ai) return;
  wiz.draft.cli = ai;
  renderWizard();
}
/** Start a new conversation right away in `cwd`, with its project folders, yolo and profile's last AI,
 * or with `ai`. */
async function quickCreateIn(cwd, ai = "") {
  if (cwd && (await workdirRisk(cwd))?.risky) return openWizardWith(cwd, ai);
  cwd = await ensureConvCwd(cwd);
  if (!cwd) return;
  if (!state.aiServers) await loadAiServers();
  const dirs = [...projectDirsFor(cwd)];
  const cli = pickQuickAgent(cwd, ai);
  noteStart(cwd, cli);
  const yoloAllowed = (state.yoloOk && state.prefs.allowYolo) || yoloFor(cwd);
  const yolo = yoloAllowed && !!yoloFor(cwd);
  wiz.open = wiz.active = wiz.dirty = false;
  wiz.draft = null;
  state.current = {
    key: `new-${Date.now()}`,
    session: null,
    task: null,
    draft: { cwd, dirs, yolo, cli, db: "", version: "", prompt: "", files: [] },
  };
  Object.assign(state.current.draft, startPicks({ ...state.current.draft, ...lastStartWith(cli) }));
  await launch();
}
/** What a new conversation takes over from another one: not its model nor its thinking, chosen for that one. */
const sameStart = ({ mode = "", server = "" }) => ({ model: "", effort: "", mode, server });
/** Start a new conversation right away with the same folder, AI, extra folders and yolo as the current one. */
/** Mode and server of the conversation a new one is started from; those of another AI are not its own. */
function quickStartWith(src, cli, ai) {
  return ai ? startPicks({ cli, ...lastStartWith(cli) }) : sameStart(src);
}
/** `ai`: another AI than the conversation's. */
async function quickCreate(fromSession = null, ai = "") {
  const s = fromSession || currentSession();
  let cwd = s?.cwd || currentCwd() || PROJECT || "";
  if (isStandaloneCwd(cwd)) cwd = "";
  if (cwd && (await workdirRisk(cwd))?.risky) return openWizardWith(cwd, ai);
  cwd = await ensureConvCwd(cwd);
  if (!cwd) return;
  if (!state.aiServers) await loadAiServers();
  const src = s ? state.settings[s.id] || {} : state.current?.draft || {};
  const dirs = [...(src.dirs?.length ? src.dirs : projectDirsFor(cwd))];
  const cli = pickQuickAgent(cwd, ai || s?.agent || src.cli);
  noteStart(cwd, cli);
  const yoloAllowed = (state.yoloOk && state.prefs.allowYolo) || yoloFor(cwd);
  const yolo = yoloAllowed && !!(src.yolo ?? yoloFor(cwd));
  wiz.open = wiz.active = wiz.dirty = false;
  wiz.draft = null;
  state.current = {
    key: `new-${Date.now()}`,
    session: null,
    task: null,
    draft: {
      cwd,
      dirs,
      ...quickStartWith(src, cli, ai),
      yolo,
      cli,
      db: "",
      version: "",
      prompt: "",
      files: [],
    },
  };
  await launch();
}

// ------------------------------------------------------------------ risky folders
// Same rule as odev (odev-plugin-ai, _resolve_sandbox_dirs): the home folder, its personal
// top-level folders (Documents, Downloads…) and odev's own folder are too broad: odev then
// silently runs in its playground instead. The wizard says so and refuses to go on.
const workdirCache = new Map();
/** Add `path` to the extra folders `dirs`, unless it is a broad personal folder (home, Downloads,
 * Documents…, odev's home): odev ai binds extra folders read-write, so the agent could change
 * or delete anything in them. A sub-folder, or the documents attached to the conversation, do. */
async function addDir(dirs, path, cwd = "") {
  if (!path || dirs.includes(path)) return false;
  const [r, w] = await Promise.all([workdirRisk(path), workdirRisk(cwd)]);
  if (r?.risky) {
    const msg =
      r.reason === "desk_config"
        ? T("risk.desk_config", { path: shortPath(r.resolved) })
        : T("risk.dir_refused", { path: shortPath(r.resolved) });
    toast(msg, true);
    return false;
  }
  // The working directory again: nothing more is opened, and its odev plugins stay read-only.
  if (r && w && r.resolved === w.resolved) {
    toast(T("risk.dir_is_cwd", { path: shortPath(r.resolved) }), true);
    return false;
  }
  // odev ai mounts its plugins read-only over any folder holding them: adding the parent of
  // one (odoo-odev for odev-plugin-ai) does not let Claude change it, only adding it does.
  if (r?.readonly_inside?.length)
    toast(T("risk.dir_plugins_ro", { paths: r.readonly_inside.map(shortPath).join(", ") }), true);
  dirs.push(path);
  return true;
}
const missingDirs = (dirs) =>
  dirs.length
    ? invoke("missing_folders", { dirs })
        .then((l) => l || [])
        .catch(() => [])
    : Promise.resolve([]);
/** The extra folders minus those deleted since, and broad personal ones (kept in settings saved
 * before they were refused). */
async function safeDirs(all) {
  const gone = await missingDirs(all);
  if (gone.length) toast(T("risk.dir_missing", { paths: gone.map(shortPath).join(", ") }), true);
  const dirs = all.filter((d) => !gone.includes(d));
  const risks = await Promise.all(dirs.map(workdirRisk));
  const kept = dirs.filter((_, i) => !risks[i]?.risky);
  if (kept.length < dirs.length)
    toast(
      T("risk.dir_dropped", {
        paths: dirs
          .filter((d) => !kept.includes(d))
          .map(shortPath)
          .join(", "),
      }),
      true,
    );
  return kept;
}
function workdirRisk(path) {
  if (!path) return Promise.resolve(null);
  if (!workdirCache.has(path))
    workdirCache.set(
      path,
      invoke("check_workdir", { path }).catch(() => null),
    );
  return workdirCache.get(path);
}
function riskMessage(r) {
  const odev = shortPath(r.playground.replace(/\/playground\/?$/, ""));
  return T(`risk.${r.reason}`, { path: shortPath(r.resolved), odev });
}
const wizScan = { sig: "", status: "idle", report: null, allow: false, seq: 0 };
const wizScanFolders = (d) => [...new Set([d?.cwd, ...(d?.dirs || [])].filter(Boolean))].sort();
const wizScanSig = (paths) => [...new Set((paths || []).filter(Boolean))].sort().join("\0");
function resetWizScan() {
  wizScan.sig = "";
  wizScan.status = "idle";
  wizScan.report = null;
  wizScan.allow = false;
  wizScan.seq += 1;
}
function wizSecretsBlocked(d) {
  // No scan (Settings → Advanced): nothing to wait for.
  if (state.prefs.scanMode === "off") return false;
  const paths = wizScanFolders(d);
  if (!paths.length) return false;
  if (wizScan.sig !== wizScanSig(paths)) return true;
  if (wizScan.status === "running") return true;
  return wizScan.status === "findings" && !wizScan.allow;
}
/** The Start button carries the secret scan: a spinner while it runs, the result in its tooltip.
 * Both labels stay in the button, one hidden, so it keeps its width and Cancel does not move under the pointer. */
function renderWizNextLabel() {
  const btn = $("#wizNext");
  const lbl = $("#wizNextLabel");
  if (lbl) lbl.textContent = T(needsTaskClone(wiz.draft) ? "task.clone_start" : "wiz.launch");
  const scanning = wiz.mode === "conv" && !!wizScan.sig && wizScan.status === "running";
  btn.classList.toggle("busy", scanning);
  btn.setAttribute("aria-busy", String(scanning));
  if (scanning) {
    btn.title = T("sec.scanning");
    return;
  }
  btn.title = wiz.mode === "conv" && wizScan.status === "clean" ? `✓ ${T("sec.wiz_clean")}` : "";
}
function renderWizSecrets() {
  const box = $("#wizSecrets");
  if (!box) return;
  if (wiz.mode !== "conv" || !wizScan.sig || wizScan.status === "idle") {
    renderWizNextLabel();
    box.hidden = true;
    box.replaceChildren();
    return;
  }
  renderWizNextLabel();
  // Only findings need room here: the scan in progress and a clean result show on the Start button.
  box.hidden = false;
  if (wizScan.status !== "findings") {
    box.hidden = true;
    box.replaceChildren();
    return;
  }
  const findings = wizScan.report?.findings || [];
  const card = el("div", "risk");
  card.setAttribute("role", "alert");
  const list = el("div", "sec-rows");
  list.replaceChildren(...secretRows(findings));
  const lbl = el("label", "yolo-inline");
  const cb = el("input");
  cb.type = "checkbox";
  cb.checked = wizScan.allow;
  cb.onchange = () => {
    wizScan.allow = cb.checked;
    updateWizRisk();
  };
  lbl.append(cb, el("span", "", T("sec.wiz_allow")));
  card.append(el("b", "", T("sec.wiz_found", { n: findings.length })), list, lbl);
  box.replaceChildren(card);
}
function scheduleWizScan(d, risky) {
  const paths = risky || wiz.mode !== "conv" || state.prefs.scanMode === "off" ? [] : wizScanFolders(d);
  const sig = wizScanSig(paths);
  if (!sig) {
    resetWizScan();
    return renderWizSecrets();
  }
  if (sig === wizScan.sig) return renderWizSecrets();
  const seq = ++wizScan.seq;
  wizScan.sig = sig;
  wizScan.status = "running";
  wizScan.report = null;
  wizScan.allow = false;
  renderWizSecrets();
  invoke("secrets_scan", { paths, command: (state.prefs.scanCmd || "").trim() || null, lang: getLang() })
    .catch(() => ({ status: "error", scanned: [], findings: [], failed: [] }))
    .then((found) => {
      if (seq !== wizScan.seq || !wiz.draft) return;
      const report = sortFindings(found);
      wizScan.report = report;
      wizScan.status = report?.status || "error";
      renderWizSecrets();
      updateWizRisk();
    });
}
async function updateWizRisk() {
  const d = wiz.draft;
  const r = needsTaskClone(d) ? null : await workdirRisk(d.cwd);
  if (wiz.draft !== d) return;
  const risky = !!r?.risky;
  const box = $("#wizRisk");
  box.hidden = !risky;
  $("#wizChips .chip-folder")?.classList.toggle("warn", risky);
  // Start waits on the folder: its panel opens, to say why.
  if (risky && wiz.mode === "conv" && wiz.panel !== "folder") {
    wiz.panel = "folder";
    $("#wizFolder").hidden = false;
    $("#wizChips .chip-folder")?.setAttribute("aria-expanded", "true");
  }
  if (wizVisible()) scheduleWizScan(d, risky);
  // A task has no playground to fall back on: Start waits for a folder, and says so.
  const needCwd = isTaskMode() && !d.cwd;
  $("#wizCwdHint").classList.toggle("need", needCwd);
  if (needCwd) $("#wizNext").title = T(taskUrlActive(d) ? "task.url_required" : "wiz.cwd_required");
  $("#wizNext").disabled = risky || needCwd || (wiz.mode === "conv" && (wizDbBlocked(d) || wizSecretsBlocked(d)));
  if (!risky) return;
  const example = `${shortPath(r.resolved)}/<project>`;
  box.replaceChildren(
    el("b", "", T("risk.title")),
    el("p", "", riskMessage(r)),
    el("p", "", T("risk.fallback", { playground: shortPath(r.playground), example })),
    el("p", "risk-block", T("risk.blocked")),
  );
}
/** Warnings for added folders that are too broad (not blocking: odev mounts them as asked). */
async function renderDirRisks(box, dirs) {
  const results = await Promise.all(dirs.map(workdirRisk));
  box.replaceChildren(
    ...results
      .filter((r) => r?.risky)
      .map((r) => el("p", "risk-line", T("risk.dir_warn", { path: shortPath(r.resolved) }))),
  );
}

// Quoted as the backend does (pty::shell_quote), so a preview is the line that will run.
const shq = (v) => (/^[\w@=:,./~-]+$/.test(v) ? v : `'${String(v ?? "").replace(/'/g, "'\\''")}'`);

function feedMissing(f) {
  return !f.url.trim() || !f.login.trim() || (!f.scope.trim() && !f.template.trim());
}

function renderWizard() {
  if (!wiz.draft) initWizDraft();
  const d = wiz.draft;
  const step = wizStep();
  // The demo-database mode only when switched on in Settings → Experimental; the task modes only
  // when the installed odev has analysis / scaffold reading a pasted task.
  if (!wizModesOn()[wiz.mode]) Object.assign(wiz, { mode: "conv", step: 0 });
  // Named on top, as its tab: what "+" or its ▾ menu opened.
  $("#wizModeTitle").textContent = T(wiz.mode === "conv" ? "wiz.title" : `wiz.mode_${wiz.mode}`);
  $$(".wiz-step").forEach((sec) => (sec.hidden = sec.dataset.step !== step));
  renderWizNextLabel();
  $("#wizNext").disabled = wiz.mode === "conv" && (wizDbBlocked(d) || wizSecretsBlocked(d));
  $("#wizCancel").hidden = state.terms.size === 0;
  // For a conversation the folder is a chip's panel (dashed "No folder" when empty); a task always shows it.
  $("#wizFolder").hidden = step === "feed" || step === "demo" || (step === "cwd" && wiz.panel !== "folder");
  $("#wizDirsPanel").hidden = wiz.panel !== "dirs";
  if (step !== "cwd") $("#wizSecrets").hidden = true;
  if (step === "feed" || step === "demo") {
    $("#wizAgentRow").hidden = true;
    syncWizTop();
    $("#wizYoloBox").hidden = true;
    return step === "feed" ? renderWizFeed(d) : renderWizDemo(d);
  }
  if (step === "task") {
    $("#wizYoloBox").hidden = true;
    renderWizAgent(d);
    renderWizCwd(d);
    renderTaskUrl(d);
    renderWizTask(d);
    fillFileList($("#taskFiles"));
    return updateWizRisk();
  }
  renderTaskUrl(d);
  renderWizAgent(d);
  renderWizCwd(d);
  renderWizAccess(d);
  renderWizDb(d);
  renderWizChips(d);
  renderWizSolo(d);
  $("#wizPrompt").value = d.prompt;
  renderWizVoice();
  // Yolo is offered only once authorized (command line) and allowed in Settings → Advanced;
  // ticked in advance only where the folder or its group starts with it.
  const yoloShown = (state.yoloOk && state.prefs.allowYolo) || yoloFor(d.cwd);
  $("#wizYoloBox").hidden = !yoloShown;
  $("#wizYolo").checked = yoloShown && !!d.yolo;
  renderWizNet(d);
  updateWizRisk();
}

// ------------------------------------------------------------------ network filter of a new conversation
// Odev's setting (Settings → Network) by default; the switch sets it for this conversation only,
// with a plugin that knows --net-filter and a launcher that passes it.
/** What the installed odev AI plugin can do (ai_options.rs): the chat view needs --structured, the
 * AI server setting --settings. Read at start and each time Settings opens. */
async function loadAiOptions() {
  state.aiOptions = await invoke("ai_options").catch(() => ({}));
  $("#chatViewOld").hidden = !!state.aiOptions.structured;
  return state.aiOptions;
}
/** The chat view asks for something the installed odev may not have yet: offered with its test
 * version, once the user agrees. Kept off until it is there. */
$("[data-pref-bool='chatView']").onchange = async (e) => {
  const on = e.target.checked;
  if (!on || (state.aiOptions || (await loadAiOptions())).structured) return setPref("chatView", on);
  e.target.checked = false;
  if (!(await confirmAction(T("chat.beta_ask"), T("chat.beta_ok"), { note: T("chat.beta_note") }))) return;
  await call("set_odev_cfg", { section: "update", key: "release", value: "beta" });
  $("#overlay").hidden = true;
  await runUpdateKeys(["odev"], async () => {
    if (!(await loadAiOptions()).structured) return toast(T("chat.beta_missing"), true);
    setPref("chatView", true);
    toast(T("chat.beta_done"));
  });
};
async function loadWizNetFilter() {
  const [option, mode] = await Promise.all([
    invoke("net_filter_option").catch(() => false),
    invoke("net_filter_get").catch(() => "on"),
  ]);
  Object.assign(state, { netOption: option, netMode: mode });
  if (wizVisible()) renderWizard();
}
function renderWizNet(d) {
  const shown = !!state.netOption && launcherFor(d.cwd).includes("{net}");
  const on = (d.net || state.netMode || "on") !== "off";
  $("#wizNetBox").hidden = !shown;
  $("#wizNet").checked = on;
  $("#wizNetOff").hidden = !shown || on;
  $("#wizNetBox").classList.toggle("warn", shown && !on);
}

// ------------------------------------------------------------------ database of a new conversation
// The session gets a throw-away copy (odev's own sandbox cluster), gone when it ends. A database is
// offered from the local ones. Like odev, a database
// without demo data or neutralized is taken for a customer's copy: its name must be typed back
// before the AI may read it.
const wizDatabases = () => wiz.targets?.databases || [];
const wizDbInfo = (d) => wizDatabases().find((x) => x.name === d.db);
const dbNeedsConfirm = (d) => {
  const info = wizDbInfo(d);
  return !!info && (info.neutralized || !info.demo);
};
/** The database choices that keep the conversation from starting yet. */
function wizDbBlocked(d) {
  if (!d.db) return false;
  return dbNeedsConfirm(d) && d.dbConfirm !== d.db;
}
async function loadWizTargets() {
  const targets = await invoke("list_odoo_targets").catch(() => null);
  wiz.targets = targets;
  if (wizVisible() && wiz.draft) renderWizard();
}
/** One list: no database first, then the demo ones (safe), then the customers' copies. */
function wizDbOptions() {
  const group = (key, list) => {
    const g = document.createElement("optgroup");
    g.label = T(key);
    g.append(...list.map((x) => new Option(x.version ? `${x.name} (${x.version})` : x.name, x.name)));
    return list.length ? [g] : [];
  };
  const all = wizDatabases();
  const customer = all.filter((x) => dbNeedsConfirm({ db: x.name }));
  return [
    new Option(T("wiz.db_none"), ""),
    ...group(
      "wiz.db_group_demo",
      all.filter((x) => !customer.includes(x)),
    ),
    ...group("wiz.db_group_customer", customer),
  ];
}
function renderWizDb(d) {
  const box = $("#wizDb");
  box.hidden = !wizDbOffered(d) || wiz.panel !== "db";
  if (box.hidden) return;
  const select = $("#wizDbName");
  select.replaceChildren(...wizDbOptions());
  select.value = d.db;
  if (select.value !== d.db) d.db = select.value;
  const risky = dbNeedsConfirm(d);
  $("#wizDbRisk").hidden = !risky;
  if (risky && $("#wizDbConfirm").value !== d.dbConfirm) $("#wizDbConfirm").value = d.dbConfirm;
}
$("#wizDbName").onchange = (e) => {
  const d = wiz.draft;
  Object.assign(d, { db: e.target.value, dbConfirm: "" });
  wiz.dirty = true;
  renderWizard();
};
$("#wizDbConfirm").oninput = (e) => {
  wiz.draft.dbConfirm = e.target.value;
  updateWizRisk();
};
/** Journal the database the conversation starts with (what the AI will be able to read). */
function auditDbChoice(d) {
  const info = wizDbInfo(d);
  invoke("audit_add", {
    kind: "db.choice",
    detail: {
      db: d.db,
      neutralized: !!info?.neutralized,
      demo: !!info?.demo,
      confirmed: dbNeedsConfirm(d),
      cwd: d.cwd,
    },
  }).catch(() => {});
}
/** The database is offered when there are local ones, unless the folder's profile turned its
 * Odoo features off (a personal profile). */
const wizDbOffered = (d) => wizDatabases().length > 0 && profileForCwd(d.cwd)?.odoo_features !== false;
function wizChip(panel, ic, label, cls = "") {
  const b = el("button", `chip-btn chip-${panel}${cls ? ` ${cls}` : ""}`);
  b.type = "button";
  b.setAttribute("aria-expanded", String(wiz.panel === panel));
  b.append(icon(ic), el("span", "chip-l", label), icon("chevron", "chip-caret"));
  b.onclick = () => {
    wiz.panel = wiz.panel === panel ? "" : panel;
    renderWizard();
  };
  return b;
}
function wizDbLabel(d) {
  return d.db || T("wiz.chip_no_db");
}
/** With no folder, what that means and the way to one: said, never asked, so that a quick question
 * still starts at once. Not over the folder's panel, which explains it too. */
function renderWizSolo(d) {
  $("#wizSolo").hidden = !!d.cwd || wiz.panel === "folder";
}
$("#wizSoloPick").onclick = () => {
  wiz.panel = "folder";
  renderWizard();
};
/** The conversation's settings in one line under the message: each chip says the current choice
 * and opens its panel below. */
function renderWizChips(d) {
  const folder = d.cwd ? baseName(d.cwd) : T("wiz.no_workspace");
  const n = d.dirs.length;
  const dirs = T(n ? `wiz.chip_dirs_${n === 1 ? "one" : "other"}` : "wiz.chip_add_dirs", { n });
  const chips = [
    wizChip("folder", "folder", folder, d.cwd ? "" : "quiet"),
    wizChip("dirs", "folder-plus", dirs, d.dirs.length ? "" : "quiet"),
  ];
  if (wizDbOffered(d)) chips.push(wizChip("db", "database", wizDbLabel(d), wizDbBlocked(d) ? "warn" : ""));
  $("#wizChips").replaceChildren(...chips, ...wizStartChips(d));
  $("#wizChips .chip-folder").title = d.cwd
    ? shortPath(d.cwd)
    : T("wiz.no_workspace_sub", { projects: projectsDirLabel() });
}

// ------------------------------------------------------------------ model, thinking and mode of a new conversation
// What an agent offers is only known once it runs: the wizard offers what it announced in the last
// chat (prefs.agentChoices). In a terminal, odev passes the model alone, and Claude's names only.
/** Claude's own names for the latest of each family, until a chat has given its list. */
const CLAUDE_MODELS = ["Opus", "Fable", "Sonnet", "Haiku"];
const claudeChoice = (m) => ({
  value: m.value,
  label: m.displayName || m.value,
  hint: m.description || "",
  efforts: m.supportedEffortLevels || [],
});
function rememberChoices(agent, choices) {
  const known = state.prefs.agentChoices || {};
  if (JSON.stringify(known[agent]) === JSON.stringify(choices)) return;
  state.prefs.agentChoices = { ...known, [agent]: choices };
  savePrefs();
}
/** The model a new session of an ACP agent opens on, before the one asked is applied. */
function rememberDefaultModel(c) {
  const { list, current } = c.opts.model;
  const name = list.find((x) => x.value === current)?.label || current;
  if (!name || state.prefs.defaultModels?.[c.agent] === name) return;
  state.prefs.defaultModels = { ...state.prefs.defaultModels, [c.agent]: name };
  savePrefs();
}
const startAgentOf = (cli) => cli || usableAgents()[0] || "claude";
/** What a new conversation starts this AI with: its default model and thinking, as one picked for a
 * hard task would else be used (and paid for) everywhere, and the mode last chosen. Claude's is
 * the one last used in a chat. */
function lastStartWith(cli) {
  const agent = startAgentOf(cli);
  const mode = agent === "claude" ? state.prefs.chatMode : state.prefs.startWith?.[agent]?.mode;
  return { model: "", effort: "", mode: mode || "" };
}
function rememberStartWith(d) {
  const { mode } = d;
  const agent = startAgentOf(d.cli);
  state.prefs.startWith = { ...state.prefs.startWith, [agent]: { mode } };
  if (agent === "claude" && mode) state.prefs.chatMode = mode;
}
/** The models to offer, the agent's own default first (""); none when there is nothing to choose. */
function startModels(d, agent, chat) {
  const claude = agent === "claude";
  if (claude ? !launcherFor(d.cwd).includes("{model}") : !chat) return [];
  const server = claude && aiServerAt(d.server || defaultAiServer());
  if (server?.model) return [];
  const known = (!server && state.prefs.agentChoices?.[agent]?.models) || [];
  const plain = CLAUDE_MODELS.map((label) => ({
    value: label.toLowerCase(),
    label,
    efforts: Object.keys(EFFORT_LABEL),
  }));
  const list = known.length || !claude ? known : plain;
  const own = list.find((m) => m.value === "default") || { hint: "", efforts: Object.keys(EFFORT_LABEL) };
  const others = list.filter((m) => m !== own);
  return others.length ? [{ ...own, value: "", label: T("chat.model_default") }, ...others] : [];
}
function startModes(d, agent) {
  if (d.yolo && state.yoloOk) return []; // asks nothing at all
  if (agent === "claude") return chatModeList({ proto: claudeProto });
  return chatModeList({ proto: acpProto, acp: { modes: state.prefs.agentChoices?.[agent]?.modes } });
}
/** What can be chosen for the conversation `d`; the thinking levels are those of its model. */
function startOffer(d) {
  const agent = startAgentOf(d.cli);
  const chat = wantsChat({ draft: d });
  const models = startModels(d, agent, chat);
  if (!chat) return { models, efforts: [], modes: [] };
  const model = models.find((m) => m.value === d.model) || models[0];
  const efforts = (agent === "claude" ? model?.efforts : state.prefs.agentChoices?.[agent]?.efforts) || [];
  return { models, efforts, modes: startModes(d, agent) };
}
/** The choices of `d` that can be applied: another folder, server or model may not have them. */
function startPicks(d, offer = startOffer(d)) {
  const keep = (list, value) => (list.some((x) => (x.value ?? x) === value) ? value : "");
  return {
    model: keep(offer.models, d.model),
    effort: keep(offer.efforts, d.effort),
    mode: keep(offer.modes, d.mode),
  };
}
/** One chip for the model, the thinking and the mode: it names what was chosen and opens a menu
 * with one entry each, so that the settings of a conversation stay on one line. `kinds` are
 * { kind, ic, name, tip, unset, choices: [value, label, hint], current }, those offered only. */
function wizStartChip(d, kinds) {
  const named = (k) => (k.current && k.choices.find(([value]) => value === k.current)?.[1]) || "";
  const b = el("button", `chip-btn chip-start${kinds.some(named) ? "" : " quiet"}`);
  b.type = "button";
  b.title = kinds.length > 1 ? T("wiz.chip_start_tip") : kinds[0].tip;
  b.setAttribute("aria-haspopup", "menu");
  const label = kinds.map((k, i) => named(k) || (i ? "" : k.unset)).filter(Boolean);
  b.append(icon(kinds[0].ic), el("span", "chip-l", label.join(" · ")), icon("chevron", "chip-caret"));
  const pick = (kind, value) => {
    d[kind] = value;
    wiz.dirty = true;
    renderWizard();
    $("#wizChips .chip-start")?.focus();
  };
  const entries = (k) =>
    k.choices.map(([value, name, hint]) => [
      name,
      hint || "",
      () => pick(k.kind, value),
      value === k.current ? "tick" : "",
    ]);
  b.onclick = (e) => {
    e.stopPropagation();
    const menu = kinds.map((k) => [k.name, named(k) || T("wiz.start_default"), entries(k), k.ic]);
    showMenu(kinds.length > 1 ? menu : entries(kinds[0]), b);
  };
  return b;
}
function wizStartChips(d) {
  const agent = startAgentOf(d.cli);
  if (d.startFor !== agent) Object.assign(d, { startFor: agent }, lastStartWith(agent));
  const offer = startOffer(d);
  const now = startPicks(d, offer);
  const kinds = [];
  const add = (kind, ic, name, tip, unset, choices) =>
    kinds.push({ kind, ic, name: T(name), tip: T(tip), unset: T(unset), choices, current: now[kind] });
  if (offer.models.length) {
    const models = offer.models.map((m) => [m.value, m.label, m.hint]);
    add("model", "sparkles", "wiz.start_model", "wiz.chip_model_tip", "chat.model_default", models);
  }
  if (offer.efforts.length) {
    const levels = [["", T("wiz.start_default")], ...offer.efforts.map((v) => [v, effortName(v)])];
    add("effort", "clock", "wiz.start_effort", "chat.effort_tip", "chat.effort_default", levels);
  }
  if (offer.modes.length > 1) {
    const modes = offer.modes.map((m) => [m.value, m.label, m.hint]);
    add("mode", "zap", "wiz.start_mode", "chat.mode_tip", "wiz.chip_mode_default", modes);
  }
  return kinds.length ? [wizStartChip(d, kinds)] : [];
}
const syncWizTop = () => ($(".wiz-top").hidden = $(".wiz-mode").hidden && $("#wizAgentRow").hidden);
/** The AI to start, offered when Settings → Conversations → "Conversations from" lists several. */
function renderWizAgent(d) {
  const on = usableAgents();
  const project = agentFor(d.cwd);
  if (on.length < 2) d.cli = onlyAgent(on, project);
  $("#wizAgentRow").hidden = on.length < 2 && !takesAiServer({ draft: d }, isTaskMode());
  syncWizTop();
  if ($("#wizAgentRow").hidden) return;
  if (!on.includes(d.cli))
    d.cli = on.includes(project) ? project : on.includes(lastCliFor(d.cwd)) ? lastCliFor(d.cwd) : on[0];
  $("#wizAgent").replaceChildren(
    ...on.flatMap((a) => {
      const b = el("button");
      b.role = "radio";
      b.setAttribute("aria-checked", a === d.cli);
      const ic = svgIcon(a);
      ic.classList.add(`a-${a}`);
      b.append(ic, AGENT_LABEL[a]);
      b.onclick = () => {
        d.cli = a;
        wiz.dirty = true;
        renderWizard();
      };
      return a === "claude" && takesAiServer({ draft: { ...d, cli: a } }, isTaskMode()) ? [b, aiServerButton(d, b)] : b;
    }),
  );
}
const wizFindCwd = folderFinder($("#wizFindCwd"), $("#wizCwds"), () => renderWizCwd(wiz.draft));
const wizFindDirs = folderFinder($("#wizFindDirs"), $("#wizOtherDirs"), () => renderWizAccess(wiz.draft));
/** The folders to choose from: those searched, else the last used, the spaces' and the one picked. */
function wizCwdOffer(d) {
  if (wizFindCwd.q) return wizFindCwd.folders();
  // A space's own folders too: the one made for a client is offered before its first conversation.
  const usable = profileFolders().filter((f) => !isHiddenFolder(f) && (!state.folders || state.folders.includes(f)));
  const known = knownFolders();
  const place = (f) => (isPinnedFolder(f) ? -1 : known.includes(f) ? known.indexOf(f) : known.length);
  const offer = new Set([...recentFolders(6), ...usable, d.cwd].filter(Boolean));
  return [...offer].sort((a, b) => place(a) - place(b));
}
/** A button that takes the folder picked out of those offered, and leaves none picked. */
function wizHideButton(d) {
  const b = el("button", "choice other", T("folder.hide"));
  b.title = T("folder.hide_tip");
  b.onclick = () => {
    const f = d.cwd;
    setWizCwd(d, "");
    hideFolder(f, () => wizVisible() && wiz.draft && renderWizard());
  };
  return b;
}
function renderWizCwd(d) {
  const box = $("#wizCwds");
  box.innerHTML = "";
  const task = isTaskMode();
  $("#wizCwdHint").textContent = T(task ? "wiz.cwd_hint_task" : "wiz.cwd_hint");
  if (d.cwd && isStandaloneCwd(d.cwd)) d.cwd = "";
  const offer = wizCwdOffer(d);
  const actions = $("#wizCwdActions");
  actions.innerHTML = "";
  for (const f of offer) {
    const c = el("button", "choice");
    c.role = "radio";
    c.setAttribute("aria-checked", f === d.cwd);
    c.append(...folderLabel(f, wizFindCwd));
    c.title = shortPath(f);
    c.onclick = () => {
      wizFindCwd.clear();
      setWizCwd(d, !task && f === d.cwd ? "" : f);
      d.taskUrlOpen = false;
      wiz.dirty = true;
      if (wiz.panel === "folder") wiz.panel = "";
      renderWizard();
      renderTabs();
    };
    c.ondblclick = () => {
      setWizCwd(d, f);
      $("#wizNext").click();
    };
    workdirRisk(f).then((r) => {
      if (!r?.risky) return;
      c.classList.add("risky");
      c.title = riskMessage(r);
    });
    box.append(c);
  }
  box.append(...wizFindCwd.note(offer.length));
  const other = el("button", "choice other", T("wiz.other_folder"));
  other.onclick = () => $("#wizPickCwd").click();
  actions.append(other);
  if (d.cwd) actions.append(pinFolderButton(d.cwd, renderWizard, "choice other"), wizHideButton(d));
  if (!task) {
    const drive = el("button", "choice other", T("drive.btn"));
    drive.setAttribute("aria-expanded", String(!!d.driveOpen));
    drive.classList.toggle("active", !!d.driveOpen);
    drive.onclick = () => {
      d.driveOpen = !d.driveOpen;
      d.taskUrlOpen = false;
      renderWizard();
      if (d.driveOpen) refreshWizDriveStatus(true);
    };
    actions.append(drive);
  }
  if (hasHostedInfo()) {
    const byUrl = el("button", "choice other", T("task.from_url"));
    byUrl.setAttribute("aria-expanded", String(!!d.taskUrlOpen));
    byUrl.classList.toggle("active", !!d.taskUrlOpen);
    byUrl.onclick = () => {
      d.taskUrlOpen = !d.taskUrlOpen;
      d.driveOpen = false;
      renderWizard();
      if (d.taskUrlOpen) $("#taskDbUrl").focus();
    };
    actions.append(byUrl);
  }
  $("#wizDrivePanel").hidden = task || !d.driveOpen;
}
/** The additional folders the AI will not get, deleted or too broad, said before Start. Most come
 * from the folder's settings or its space: that is where they are taken out for good. */
async function renderWizDirWarn(d) {
  const box = $("#wizDirWarn");
  const dirs = [...d.dirs];
  const [missing, ...risks] = await Promise.all([missingDirs(dirs), ...dirs.map(workdirRisk)]);
  if (wiz.draft !== d || dirsSig(d.dirs) !== dirsSig(dirs)) return;
  const bad = dirs
    .map((f, i) => [f, missing.includes(f) ? "missing" : risks[i]?.risky ? "broad" : ""])
    .filter((x) => x[1]);
  box.hidden = !bad.length;
  box.replaceChildren(
    ...bad.map(([f, why]) => {
      const row = el("p");
      const name = el("b", "", baseName(f));
      name.title = shortPath(f);
      const out = el("button", "btn sm", T("wiz.dir_out"));
      out.type = "button";
      out.onclick = () => {
        d.dirs = d.dirs.filter((x) => x !== f);
        wiz.dirty = true;
        renderWizard();
      };
      row.append(name, el("span", "", T(`wiz.dir_${why}`)), out, ...wizDirSource(d.cwd, f));
      return row;
    }),
  );
}
/** The way to the settings that bring folder `f` in conversations of `cwd`, if any do. */
function wizDirSource(cwd, f) {
  const owner = Object.entries(state.prefs.projectDirs || {}).find(
    ([p, dirs]) => (cwd === p || cwd.startsWith(`${p}/`)) && dirs.includes(f),
  )?.[0];
  if (!owner && !profileForCwd(cwd)?.dirs?.includes(f)) return [];
  const b = el("button", "btn sm", T(owner ? "proj.title" : "wiz.dir_space"));
  b.type = "button";
  b.onclick = () => (owner ? openProjectSettings(owner, "dirs") : openTab("profiles"));
  return [b];
}
function renderWizAccess(d) {
  // Same grid of pills as Working folder, with multi-select (dashed accent border when active).
  renderDirChoices($("#wizOtherDirs"), {
    cwd: d.cwd,
    dirs: d.dirs,
    find: wizFindDirs,
    onChange: () => {
      wiz.dirty = true;
      renderWizard();
    },
  });
  void renderWizDirWarn(d);
}
function renderWizFeed(d) {
  const f = d.feed;
  for (const [id, key] of [
    ["feedUrl", "url"],
    ["feedLogin", "login"],
    ["feedDb", "db"],
    ["feedScope", "scope"],
    ["feedCompany", "company"],
    ["feedWebsite", "website"],
    ["feedTemplate", "template"],
  ])
    $(`#${id}`).value = f[key];
  $$("#feedSize button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === f.size));
  $("#wizNext").disabled = feedMissing(f);
}
$("#wizPickCwd").onclick = async () => {
  const p = await pickDir();
  if (p) {
    setWizCwd(wiz.draft, p);
    wiz.draft.taskUrlOpen = false;
    wiz.dirty = true;
    renderWizard();
    renderTabs();
  }
};
$("#wizCancel").onclick = () => closeWizard();
$("#wizPrompt").oninput = (e) => {
  wiz.draft.prompt = e.target.value;
  wiz.dirty = true;
};
$("#wizPrompt").addEventListener("voicetext", $("#wizPrompt").oninput);
/** Dictation of the first message, as in a chat, except that it never starts the conversation by
 * itself: its folder and the rest are still to be checked. */
const wizVoice = { input: $("#wizPrompt"), root: $("#wizPrompt"), neverSends: true, draft: () => wiz.draft };
function renderWizVoice() {
  if (wizVoice.mic) return;
  const mic = voiceButton(wizVoice);
  // On the microphone's own line: a line of its own resized the window and moved its buttons.
  $("#wizAttach").append(wizVoice.voiceBar, mic);
}
$("#wizYolo").onchange = (e) => {
  wiz.draft.yolo = e.target.checked;
  wiz.dirty = true;
  renderWizChips(wiz.draft);
};
$("#wizNet").onchange = async (e) => {
  // Off lets the AI reach any site: asked first, as in Settings.
  if (!e.target.checked && !(await confirmAction(T("dom.filter_off_confirm"), T("dom.filter_off_ok")))) {
    e.target.checked = true;
    return;
  }
  wiz.draft.net = e.target.checked ? "on" : "off";
  wiz.dirty = true;
  renderWizNet(wiz.draft);
};
for (const [id, key] of [
  ["feedUrl", "url"],
  ["feedLogin", "login"],
  ["feedDb", "db"],
  ["feedScope", "scope"],
  ["feedCompany", "company"],
  ["feedWebsite", "website"],
  ["feedTemplate", "template"],
])
  $(`#${id}`).oninput = (e) => {
    wiz.draft.feed[key] = e.target.value;
    $("#wizNext").disabled = feedMissing(wiz.draft.feed);
  };
$$("#feedSize button").forEach((b) => (b.onclick = () => ((wiz.draft.feed.size = b.dataset.val), renderWizard())));
/** The folder of a conversation started with none chosen: the Google Drive link typed in its open
 * panel but not synced yet, else its own. "" when it cannot be made. */
async function startFolder(draft) {
  const folderInput = $("#wizDriveFilter").value.trim();
  if (draft.driveOpen && isDriveUrlInput(folderInput)) return linkDriveFolder(draft, folderInput);
  return ensureConvCwd("");
}
/** Sync the Google Drive folder at `folderInput`: where it is on this computer, "" when it failed. */
async function linkDriveFolder(draft, folderInput) {
  setWizDriveStatus(T("drive.syncing"), { busy: true });
  try {
    const res = await linkDrive(folderInput);
    setWizDriveStatus("");
    draft.driveOpen = false;
    return res.path;
  } catch (e) {
    setWizDriveStatus(driveError(e), { isErr: true });
    return "";
  }
}
$("#wizNext").onclick = async () => {
  const draft = wiz.draft;
  await voiceSettle(wizVoice);
  if (!draft || wiz.draft !== draft) return; // closed, or started by a first click, in the meantime
  if (await wizBlocked(draft)) return;
  const found = findSecrets(draft.prompt);
  if (found.length && !(await secretMayGo(found, "send"))) return;
  if (wiz.draft !== draft) return;
  if (wiz.mode !== "feed" && !(await settleAiServer({ draft }, isTaskMode()))) return;
  const mode = wiz.mode;
  if (mode === "conv" && !draft.cwd) {
    draft.cwd = await startFolder(draft);
    if (!draft.cwd) return;
  }
  const preScan = wizPreScan(draft);
  wiz.open = false;
  wiz.active = false;
  wiz.dirty = false;
  wiz.draft = null;
  noteStart(draft.cwd, draft.cli);
  if (mode === "analyze" || mode === "scaffold") return launchWizTask(mode, draft);
  if (mode === "conv" && draft.db) auditDbChoice(draft);
  if (mode === "feed") return launchWizFeed(draft);
  if (mode === "demo") return launchWizDemo(draft);
  rememberStartWith(draft);
  Object.assign(draft, startPicks(draft));
  savePrefs();
  if (draft.files.length) await stageWizFiles(draft);
  draft.preScan = preScan;
  state.current = { key: `new-${Date.now()}`, session: null, task: null, draft };
  await launch();
};

/** True when the dialog cannot go on yet; the reason is then shown in it. */
async function wizBlocked(draft) {
  if ((wiz.mode === "conv" || isTaskMode()) && !needsTaskClone(draft) && (await workdirRisk(draft.cwd))?.risky)
    return (updateWizRisk(), true);
  if (wiz.mode === "conv" && wizSecretsBlocked(draft)) return (updateWizRisk(), true);
  if (wiz.mode === "feed" && feedMissing(draft.feed)) return true;
  if (wiz.mode === "demo" && demoMissing(draft.demo)) return true;
  if (isTaskMode() && !draft.cwd) return (updateWizRisk(), true);
  return false;
}

/** The secrets scan already run in the dialog, reused at launch when the folders did not change. */
function wizPreScan(draft) {
  if (wiz.mode !== "conv") return null;
  const scanPaths = wizScanFolders(draft);
  if (!wizScan.report || wizScan.sig !== wizScanSig(scanPaths)) return null;
  const preScan = { paths: scanPaths, report: wizScan.report, allowed: wizScan.allow };
  if (preScan.report.status === "findings" && wizScan.allow) auditSecretsOverride(preScan.report, scanPaths);
  return preScan;
}

async function launchWizTask(mode, draft) {
  savePrefs();
  const docs = draft.files.length ? await stageAttachments(draft) : undefined;
  const args = taskArgs(draft, docs);
  // The documents' folder stays one of the conversation's: a restart or a resume opens it again.
  const opts = { conv: true, cli: draft.cli, server: draft.server, dirs: docs?.names.length ? [docs.dir] : [] };
  const start = () =>
    taskInChat(draft)
      ? startTaskChat(draft, args, opts.dirs)
      : runOdevTask(T(`task.title_${mode}`), args, undefined, draft.cwd, opts);
  if (!needsTaskClone(draft)) return start();
  const info = draft.taskDb.info;
  const cloneArgs = ["clone", info.target];
  if (info.branch) cloneArgs.push("-b", info.branch);
  return runOdevTask(T("task.title_clone", { name: info.name }), cloneArgs, (ok) => {
    if (ok === true) start();
  });
}
/** Whether the task opens as a chat: the chat view is on, the agent can be shown as one, and the
 * plugin hands over the prompt it composes (the task stays in its file, the chat sends the note). */
function taskInChat(draft) {
  const cur = { draft };
  return !!state.aiOptions?.structured_prompt && isDefaultLauncher(cur) && wantsChat(cur);
}
/** The task as a conversation shown as a chat: odev composes the prompt, the chat sends it. */
function startTaskChat(draft, args, dirs) {
  const conv = { ...draft, odevArgs: args, dirs, files: [], prompt: "", db: "", version: "", yolo: false };
  Object.assign(conv, { model: "", effort: "", mode: "" }); // odev's command for a task takes none
  state.current = { key: `new-${Date.now()}`, session: null, task: null, draft: conv };
  return launch();
}
$("#taskDbUrl").oninput = (e) => {
  const d = wiz.draft;
  if (!d) return;
  d.taskDbUrl = e.target.value;
  if (d.taskDb?.status !== "idle") {
    const prevPath = d.taskDb.info?.repo_path;
    resetTaskDb(d);
    if (prevPath && d.cwd === prevPath) d.cwd = "";
  }
  renderWizard();
};
$("#taskDbUrl").onkeydown = (e) => {
  if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) {
    e.preventDefault();
    checkTaskDbUrl();
  }
};
$("#taskDbUrl").onblur = () => {
  const d = wiz.draft;
  if (d && taskUrlActive(d) && d.taskDbUrl?.trim() && d.taskDb?.status === "idle") checkTaskDbUrl();
};
$("#taskDbCheck").onclick = () => checkTaskDbUrl();

function launchWizFeed(draft) {
  const keep = { ...draft.feed };
  delete keep.template;
  state.prefs.lastFeed = keep;
  savePrefs();
  return runFeeder(draft.feed);
}

// ------------------------------------------------------------------ demo video
// The AI follows a kit shipped inside Odesk (src-tauri/demo: instructions and the renderer) and
// speaks with the natural voice downloaded from here. Both are in one folder handed to the
// conversation; the answers of the form are its first message.
const DEMO_FIELDS = [
  ["demoTitle", "title"],
  ["demoAudience", "audience"],
  ["demoApps", "apps"],
  ["demoFlows", "flows"],
];
const DEMO_VOICE = { natural: "piper", robotic: "espeak", none: "none" };
const demoMissing = (m) => !m.title.trim() || !m.flows.trim();
function demoDraft() {
  const last = state.prefs.lastDemo || {};
  return {
    title: "",
    audience: "",
    apps: "",
    flows: "",
    lang: last.lang || (state.prefs.lang === "fr" ? "fr" : "en"),
    voice: last.voice || "natural",
    outputs: last.outputs || ["subtitled", "clean", "srt", "cards"],
  };
}
/** What this computer has for demo videos (natural voices, ffmpeg); asked again after a download. */
async function refreshDemoStatus() {
  state.demoStatus = await invoke("demo_status").catch(() => null);
  if (wizVisible() && wizStep() === "demo") renderWizard();
  renderDemoSettings();
}
const demoVoiceReady = (lang) => !!state.demoStatus?.piper && !!state.demoStatus.voices.includes(lang);
function renderWizDemo(d) {
  const m = d.demo;
  for (const [id, key] of DEMO_FIELDS) $(`#${id}`).value = m[key];
  $$("#demoLang button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === m.lang));
  $$("#demoVoice button").forEach((b) => b.setAttribute("aria-checked", b.dataset.val === m.voice));
  $$("#demoOutputs input").forEach((i) => (i.checked = m.outputs.includes(i.dataset.out)));
  if (state.demoStatus === undefined) {
    state.demoStatus = null;
    refreshDemoStatus();
  }
  const st = state.demoStatus;
  const missing = !!st && m.voice === "natural" && !demoVoiceReady(m.lang);
  $("#demoVoiceState").hidden = !missing;
  if (missing) $("#demoVoiceMsg").textContent = T("demo.voice_missing");
  $("#demoTools").hidden = !st || st.ffmpeg;
  $("#wizNext").disabled = demoMissing(m);
}
for (const [id, key] of DEMO_FIELDS)
  $(`#${id}`).oninput = (e) => {
    wiz.draft.demo[key] = e.target.value;
    $("#wizNext").disabled = demoMissing(wiz.draft.demo);
  };
$$("#demoLang button").forEach((b) => (b.onclick = () => ((wiz.draft.demo.lang = b.dataset.val), renderWizard())));
$$("#demoVoice button").forEach((b) => (b.onclick = () => ((wiz.draft.demo.voice = b.dataset.val), renderWizard())));
$$("#demoOutputs input").forEach(
  (i) =>
    (i.onchange = () => {
      const m = wiz.draft.demo;
      m.outputs = [...$$("#demoOutputs input")].filter((c) => c.checked).map((c) => c.dataset.out);
      renderWizard();
    }),
);
$("#demoVoiceGet").onclick = () => getDemoVoice(wiz.draft.demo.lang);

/** Download the natural voice of `lang` in a task terminal, once the user agreed to the download. */
async function getDemoVoice(lang) {
  if (!window.confirm(T("demo.voice_confirm", { lang: T(`demo.lang_${lang}`) }))) return;
  const command = await call("demo_voice_command", { lang }).catch(() => null);
  if (!command) return;
  runTask(T("demo.voice_task", { lang: T(`demo.lang_${lang}`) }), command, () => refreshDemoStatus());
}
function renderDemoSettings() {
  const ready = ["fr", "en"].filter(demoVoiceReady).map((l) => T(`demo.lang_${l}`));
  $("#demoVoiceSub").textContent = ready.length
    ? T("ui.demo_voice_ready", { langs: ready.join(", ") })
    : T("ui.demo_voice_none");
  $("#demoGetFr").hidden = demoVoiceReady("fr");
  $("#demoGetEn").hidden = demoVoiceReady("en");
}
$("#demoGetFr").onclick = () => getDemoVoice("fr");
$("#demoGetEn").onclick = () => getDemoVoice("en");

async function launchWizDemo(draft) {
  const m = draft.demo;
  state.prefs.lastDemo = { lang: m.lang, voice: m.voice, outputs: m.outputs };
  savePrefs();
  const kit = await call("demo_prepare").catch(() => null);
  if (!kit) return;
  const name = T("demo.folder", { title: m.title.trim() });
  const cwd = await call("create_conv_folder", { projectsDir: state.prefs.projectsDir || null, name }).catch(() => "");
  if (!cwd) return;
  const prompt = T("demo.prompt", {
    skill: kit.skill,
    title: m.title.trim(),
    audience: m.audience.trim() || "—",
    apps: m.apps.trim() || "—",
    flows: m.flows.trim(),
    lang: m.lang,
    voice: DEMO_VOICE[m.voice],
    outputs: m.outputs.join(", ") || "subtitled",
  });
  state.current = {
    key: `new-${Date.now()}`,
    session: null,
    task: null,
    draft: { cwd, dirs: [kit.root], model: "", yolo: false, cli: "", db: "", version: "", prompt, files: [] },
  };
  await launch();
}

// ------------------------------------------------------------------ documents of a new conversation
// Picked, dropped or pasted in the dialog; copied into the working folder at launch and
// mentioned (@name) at the start of the first message.
const LONG_PASTE = 1500;
function renderWizFiles() {
  for (const ul of [$("#wizFiles"), $("#taskFiles")]) fillFileList(ul);
  if (isTaskMode()) renderWizTask(wiz.draft);
}
function fillFileList(ul) {
  ul.replaceChildren(
    ...wiz.draft.files.map((f, i) => {
      const li = el("li", "file-chip");
      li.title = f.path || f.name;
      li.append(svgIcon("file"), el("span", "fn", f.name));
      const x = el("button", "fx", "✕");
      x.type = "button";
      x.setAttribute("aria-label", T("wiz.attach_remove", { name: f.name }));
      x.onclick = () => {
        wiz.draft.files.splice(i, 1);
        renderWizFiles();
      };
      li.append(x);
      return li;
    }),
  );
  ul.hidden = !wiz.draft.files.length;
}
function addWizPaths(paths) {
  for (const path of paths || []) {
    if (wiz.draft.files.some((f) => f.path === path)) continue;
    wiz.draft.files.push({ name: path.split(/[\\/]/).pop(), path });
  }
  renderWizFiles();
}
const pickWizFiles = async () => {
  const picked = await dialog.open({ multiple: true, directory: false }).catch(() => null);
  if (picked) addWizPaths(Array.isArray(picked) ? picked : [picked]);
};
$("#wizAddFiles").onclick = pickWizFiles;
$("#taskAddFiles").onclick = pickWizFiles;
// Pasted images become files; a long pasted text (a transcript, a spec) too, so the first
// message stays a short request instead of pages of text.
$("#wizPrompt").addEventListener("paste", async (e) => {
  const cd = e.clipboardData;
  const images = [...(cd?.files || [])];
  if (images.length) {
    e.preventDefault();
    for (const f of images) {
      const ext = (f.type.split("/")[1] || "png").replace("jpeg", "jpg");
      const name = f.name && f.name !== "image.png" ? f.name : `${T("wiz.pasted_image")}.${ext}`;
      wiz.draft.files.push({ name, data: new Uint8Array(await f.arrayBuffer()) });
    }
    return renderWizFiles();
  }
  const text = cd?.getData("text/plain") || "";
  notePasted(text);
  if (text.length < LONG_PASTE) return;
  e.preventDefault();
  // A file of its own, not looked at again when the conversation starts.
  const found = findSecrets(text);
  if (found.length && !(await secretMayGo(found, "paste"))) return;
  const n = wiz.draft.files.filter((f) => f.data && f.text).length;
  const base = T("wiz.pasted_name");
  const name = n ? base.replace(/\.md$/, `-${n + 1}.md`) : base;
  wiz.draft.files.push({ name, text: true, data: new TextEncoder().encode(text) });
  renderWizFiles();
  toast(T("wiz.pasted_as_file", { name }));
});
/** Open the documents to a new conversation: their folder joins its folders (so a restart opens
 * it again), and the first message names them. */
async function stageWizFiles(d) {
  const docs = await stageAttachments(d);
  if (!docs.names.length) return;
  d.dirs = [...d.dirs, docs.dir];
  d.prompt = `${T("wiz.files_note", { files: docs.names.join(", ") })} ${d.prompt?.trim() || ""}`.trim();
}
/** Copy the documents to a folder of their own, new for each run, out of the working folder (a
 * repository, where they could end up committed): { dir, names }, names as full paths. */
async function stageAttachments(d) {
  const files = d.files;
  d.files = [];
  const dir = await call("attachments_dir").catch(() => null);
  if (!dir) {
    toast(T("wiz.files_failed", { n: files.length }), true);
    return { dir, names: [] };
  }
  const names = await copyWizFiles(files, dir);
  return { dir, names: names.map((n) => `${dir}/${n}`) };
}
async function copyWizFiles(files, dir) {
  const names = [];
  let failed = 0;
  for (const f of files) {
    try {
      names.push(
        f.path
          ? await invoke("add_file", { src: f.path, dir })
          : await invoke("write_file", { dir, name: f.name, data: Array.from(f.data) }),
      );
    } catch {
      failed++;
    }
  }
  if (failed) toast(T("wiz.files_failed", { n: failed }), true);
  return names;
}
/** Feed the demo database, then open a conversation about it in the playground. */
async function runFeeder(f) {
  const label = f.company || f.scope || f.url;
  const command = await call("feeder_command", { feed: f }).catch(() => null);
  if (!command) return;
  runTask(T("feed.task", { label }), command, () => {
    const prompt = T("feed.prompt", { url: f.url, label, scope: f.scope || "—" });
    state.current = {
      key: `new-${Date.now()}`,
      session: null,
      task: null,
      draft: { cwd: "", dirs: [], model: "", db: "", version: "", prompt },
    };
    launch();
  });
}
$("#newConv").onclick = () => openWizard();
// Ctrl+Enter starts from anywhere in the New conversation tab (the first message included).
$("#wizard").addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === "Enter" && !$("#wizNext").disabled) {
    e.preventDefault();
    $("#wizNext").click();
  }
});

// ------------------------------------------------------------------ update menu
const UPDATES = {
  odev: "upd.title_odev",
  claude: "upd.title_claude",
  copilot: "upd.title_copilot",
  agy: "upd.title_agy",
  odesk: "upd.title_odesk",
  all: "upd.title_all",
};
const UPDATE_TOOLS = [
  ["odev", "odev"],
  ["claude", "Claude Code"],
  ["copilot", "Copilot"],
  ["agy", "Antigravity"],
  ["opencode", "OpenCode"],
  ["odesk", "Odesk"],
];
let lastUpdates = null;
/** Restart Odesk on the version already installed. Always asks: it closes every window. */
async function restartOdesk() {
  if (!(await confirmAction(T("upd.restart_confirm"), T("upd.restart")))) return;
  // The tabs open now are the ones to find again, not those left while everything stops.
  openSetReady = false;
  toast(T("upd.restarting"));
  await call("odesk_restart").catch(() => {});
}
/** macOS: Odesk replaces its own app, no terminal; the new version starts with the next launch. */
async function installOdesk() {
  toast(T("upd.odesk_downloading"));
  const ok = await call("odesk_install").then(
    () => true,
    () => false,
  );
  if (ok) checkUpdates(true);
}
async function runUpdateKeys(keys, then) {
  let valid = keys.filter((k) => UPDATES[k]);
  if (IS_MAC && valid.includes("odesk")) {
    valid = valid.filter((k) => k !== "odesk");
    installOdesk();
  }
  if (!valid.length) return;
  const title = valid.length > 1 ? T("upd.title_all") : T(UPDATES[valid[0]]);
  // The new Odesk is downloaded and checked before the terminal opens.
  if (valid.includes("odesk")) toast(T("upd.odesk_downloading"));
  const cmd = await call("update_command", { keys: valid }).catch(() => null);
  // The new Odesk is installed, not running: it starts with the next launch.
  const after = () => {
    if (valid.includes("odesk")) checkUpdates(true);
    void then?.();
  };
  if (cmd) runTask(title, cmd, after);
}
function toggleMenu(open) {
  if (open) closeMenus();
  $("#updMenu").hidden = !open;
  $("#updBtn").setAttribute("aria-expanded", open);
  if (open) $("#updMenu button:not([hidden])")?.focus();
}
$("#updBtn").onclick = (e) => {
  e.stopPropagation();
  toggleMenu($("#updMenu").hidden);
};
$$("#updMenu [data-upd]").forEach(
  (b) =>
    (b.onclick = () => {
      toggleMenu(false);
      const which = b.dataset.upd;
      if (which === "odesk" && lastUpdates?.odesk?.restart) return restartOdesk();
      if (which === "all") {
        const avail = UPDATE_TOOLS.map(([k]) => k).filter((k) => lastUpdates?.[k]?.update_available);
        return runUpdateKeys(avail.length ? avail : ["odev", "claude"]);
      }
      runUpdateKeys([which]);
    }),
);
function clickedInside(e, ...els) {
  const path = e.composedPath ? e.composedPath() : [];
  return els.some((node) => node && (path.includes(node) || node.contains(e.target)));
}
document.addEventListener("click", (e) => {
  if (!e.target.closest(".menu-wrap")) closeMenus();
  if (!$("#dirsPop").hidden && !clickedInside(e, $("#dirsPop"), $("#filesAddDir"))) $("#dirsPop").hidden = true;
  if (hooksState.open && !clickedInside(e, $("#hooksDrawer"), $("#sbHooks"))) {
    hooksState.open = false;
    renderHooksDrawer();
    renderHooksPill();
  }
  if (servicesState.open && !clickedInside(e, $("#servicesDrawer"), $("#sbServices"))) {
    servicesState.open = false;
    renderServicesDrawer();
    renderServicesPill();
  }
  if (!clickedInside(e, $("#runningDrawer"), ...runningPills())) closeRunning();
  if (secrets.open && !clickedInside(e, $("#secretsDrawer"), $("#sbSecrets"))) {
    secrets.open = false;
    renderSecretsDrawer();
  }
  if (net.drawerOpen && !clickedInside(e, $("#netDrawer"), $("#sbNet"), $("#askModal"))) {
    net.drawerOpen = false;
    renderNet();
  }
});

// ------------------------------------------------------------------ settings modal
const TABS = [
  "ui",
  "convs",
  "exp",
  "profiles",
  "term",
  "chat",
  "keys",
  "adv",
  "hist",
  "system",
  "news",
  "debug",
  "skills",
  "odev",
  "github",
  "claude",
  "domains",
];
/** What a settings tab loads as it opens: only the awaited ones hold the opening up. */
const TAB_LOAD = {
  ui: () => syncPrefControls(),
  convs: () => void (syncPrefControls(), loadBrowsers(), refreshWizDriveStatus()),
  exp: () => void (syncPrefControls(), loadAiOptions(), refreshDemoStatus()),
  term: () => syncPrefControls(),
  chat: () => syncPrefControls(),
  profiles: () => loadProfilesEditor(),
  system: () => void (renderCheck(state.check) || runCheck()),
  keys: () => void renderShortcuts(),
  adv: () => void (syncPrefControls(), renderLaunchers(), loadUpdateChannel(), loadPrices()),
  hist: () => void renderHistory(),
  domains: () => void renderDomains(),
  news: () => void loadNews(),
  debug: () => loadDebug(),
  skills: () => loadSkills(),
  odev: async () => {
    await loadCfg();
    loadOdevReleaseNotes();
  },
  claude: () => loadClaudeMd(),
};
async function openTab(tab) {
  $("#overlay").hidden = false;
  const gatesChanged = [await refreshYoloOk(), await refreshBookmarkletOk()].some(Boolean);
  if (gatesChanged) syncPrefControls();
  // Before Advanced itself is opened: the search must not find what this computer does not offer.
  $("#advYoloCard").hidden = !state.yoloOk;
  // The editors' full screen is kept between openings (and launches); other tabs never use it.
  setMdFull((tab === "claude" || tab === "skills") && !!state.prefs.mdFull);
  $("#mdLayout").classList.toggle("no-hist", state.prefs.mdHist === false);
  $("#toggleHist").setAttribute("aria-pressed", state.prefs.mdHist !== false);
  for (const k of TABS) $(`#pane-${k}`).hidden = k !== tab;
  $$("#overlay nav [data-tab]").forEach((b) => b.setAttribute("aria-selected", b.dataset.tab === tab));
  await TAB_LOAD[tab]?.();
  refreshGithubTab(tab === "github");
}
$$("#overlay nav [data-tab]").forEach((b) => (b.onclick = () => openTab(b.dataset.tab)));
$("#openSettings").onclick = (e) => {
  e.stopPropagation();
  showMenu(appMenuEntries(), $("#openSettings"));
};
// The search above the sections: what the panes say is what is searched, in the language shown, so
// a new setting is found without being listed anywhere.
/** The text that goes with the label `lbl`: its whole row, or what follows it up to the next label. */
function settingText(lbl) {
  const row = lbl.closest(".field, .keys-row");
  if (row) return row.textContent;
  let text = lbl.textContent;
  for (let e = lbl.nextElementSibling; e && !e.matches(".f-lbl"); e = e.nextElementSibling) text += ` ${e.textContent}`;
  return text;
}
/** The heading a setting is under in its section ("Secret scanning"), or "". */
function settingHeading(lbl) {
  const inCard = $("h4", lbl.closest(".card, .keys-sec") || lbl);
  if (inCard) return inCard.textContent.trim();
  let e = lbl.closest(".card");
  while (e && !e.matches(".set-sec-h")) e = e.previousElementSibling;
  return e?.textContent.trim() || "";
}
/** The settings of a section, but those hidden inside it (not offered on this computer). */
function settingsIn(pane) {
  return $$(".f-lbl, .keys-row > span:first-child", pane).filter((lbl) => {
    const hidden = lbl.closest("[hidden]");
    return !hidden || hidden === pane || !pane.contains(hidden);
  });
}
function settingsMatching(query) {
  if (!$("#keysList").childElementCount) renderShortcuts();
  const words = searchWords(query);
  const found = new Map();
  const add = (tab, section, label, text, heading = "") => {
    const name = foldText(label);
    const all = foldText(`${section} ${heading} ${label} ${text}`);
    const key = `${tab}|${label}`;
    if (!label || found.has(key) || !words.every((w) => all.includes(w))) return;
    found.set(key, { tab, section, label, heading, named: words.every((w) => name.includes(w)) });
  };
  for (const b of $$("#overlay nav [data-tab]").filter((x) => !x.hidden)) {
    const { tab } = b.dataset;
    const pane = $(`#pane-${tab}`);
    const section = $("[data-i18n]", b).textContent;
    add(tab, section, section, $(".pane-head", pane)?.textContent || "");
    for (const lbl of settingsIn(pane))
      add(tab, section, lbl.textContent.trim(), settingText(lbl), settingHeading(lbl));
  }
  // Those named as searched before those only mentioning it; the order of the sections otherwise.
  return [...found.values()].sort((a, b) => b.named - a.named);
}
async function showSetting({ tab, section, label }) {
  await openTab(tab);
  const pane = $(`#pane-${tab}`);
  // Looked up again: opening the section may have drawn it anew.
  const lbl = label !== section && settingsIn(pane).find((x) => x.textContent.trim() === label);
  if (!lbl) return void (pane.scrollTop = 0);
  const row = lbl.closest(".field, .keys-row") || lbl;
  row.scrollIntoView({ block: "center" });
  row.classList.remove("set-found");
  void row.offsetWidth; // the highlight plays again on a second pick
  row.classList.add("set-found");
}
function renderSettingsSearch() {
  const query = $("#setSearch").value.trim();
  const box = $("#setResults");
  box.hidden = !query;
  $("#overlay nav").hidden = !!query;
  if (!query) return box.replaceChildren();
  const rows = settingsMatching(query).map((hit) => {
    const b = el("button", "set-result");
    b.type = "button";
    b.append(el("span", "", hit.label));
    const where = [hit.section, hit.heading].filter(Boolean).join(" › ");
    if (hit.label !== hit.section) b.append(el("span", "set-result-in", where));
    b.onclick = () => showSetting(hit);
    return b;
  });
  box.replaceChildren(...(rows.length ? rows : [el("p", "hint", T("set.search_none", { q: query }))]));
}
function clearSettingsSearch() {
  $("#setSearch").value = "";
  renderSettingsSearch();
}
$("#setSearch").oninput = renderSettingsSearch;
$("#setSearch").onkeydown = (e) => {
  const first = $("#setResults .set-result");
  if (e.key === "Escape" && e.target.value) {
    e.stopPropagation();
    clearSettingsSearch();
  } else if (e.key === "Enter") first?.click();
  else if (e.key === "ArrowDown" && first) {
    e.preventDefault();
    first.focus();
  }
};
$("#setResults").onkeydown = (e) => {
  const to = { ArrowDown: "nextElementSibling", ArrowUp: "previousElementSibling" }[e.key];
  if (!to) return;
  e.preventDefault();
  (document.activeElement[to] || (e.key === "ArrowUp" ? $("#setSearch") : null))?.focus();
};
/** Hide overlay `o`, unless it holds unsaved edits the user chooses to keep. */
async function closeOverlay(o) {
  if (o.hidden) return true;
  if (!(await mayDiscard(o))) return false;
  o.hidden = true;
  if (o.id === "overlay") clearSettingsSearch();
  return true;
}
$$("[data-close]").forEach((b) => (b.onclick = () => closeOverlay(b.closest(".overlay"))));
// An open overlay takes the focus and makes the app behind it inert (keys no longer reach a
// terminal under an aria-modal); the focus goes back where it was when the last one closes.
const overlayFocus = new Map();
const FOCUSABLE = "[autofocus], input:not([type=hidden]), select, textarea, button:not([data-close]), [tabindex='0']";
new MutationObserver((changes) => {
  const overlays = changes.map((c) => c.target).filter((o) => o.classList.contains("overlay"));
  if (!overlays.length) return;
  for (const o of overlays) {
    if (!o.hidden && !overlayFocus.has(o)) {
      overlayFocus.set(o, document.activeElement);
      requestAnimationFrame(() => {
        const shown = [...o.querySelectorAll(FOCUSABLE)].filter((e) => e.offsetParent);
        // Settings open on their section, not in the search: typing there is a choice.
        const section = o.id === "overlay" && $("nav [aria-selected='true']", o);
        (shown.find((e) => e.autofocus) || section || shown[0])?.focus();
      });
    } else if (o.hidden && overlayFocus.has(o)) {
      const back = overlayFocus.get(o);
      overlayFocus.delete(o);
      if (back?.isConnected) back.focus({ preventScroll: true });
      refocusTerm();
    }
  }
  $(".app").inert = $$(".overlay").some((o) => !o.hidden);
}).observe(document.body, { subtree: true, attributes: true, attributeFilter: ["hidden"] });
$$(".overlay").forEach((o) => o.addEventListener("click", (e) => e.target === o && closeOverlay(o)));
$$("#prefTheme button").forEach((b) => (b.onclick = () => setPref("theme", b.dataset.val)));
$$("#prefLang button").forEach((b) => (b.onclick = () => setPref("lang", b.dataset.val)));
$("#prefFeeder").onchange = (e) => setPref("feeder", e.target.checked);
$("#prefDemo").onchange = (e) => setPref("demo", e.target.checked);
// Ticked later ("forgotten" at setup): the assistant shows the documentation step to run.
$("#prefDocs").onchange = (e) => {
  setPref("docs", e.target.checked);
  if (e.target.checked) openSetup();
};
$$("#prefDensity button").forEach((b) => (b.onclick = () => setPref("density", b.dataset.val)));
function renderProjectsDirSetting() {
  const elDir = $("#prefProjectsDir");
  if (!elDir) return;
  const cur = effectiveProjectsDir();
  elDir.textContent = cur ? shortPath(cur) : "";
  elDir.title = cur;
  $("#prefProjectsReset").hidden = !state.prefs.projectsDir;
}
$("#prefProjectsPick").onclick = async () => {
  const picked = await dialog
    .open({ directory: true, defaultPath: effectiveProjectsDir() || undefined })
    .catch(() => null);
  if (!picked || typeof picked !== "string") return;
  const r = await workdirRisk(picked);
  if (r?.risky) return toast(riskMessage(r), true);
  setPref("projectsDir", picked);
  renderProjectsDirSetting();
  renderList();
  if (wizVisible()) renderWizard();
};
$("#prefProjectsReset").onclick = () => {
  setPref("projectsDir", "");
  renderProjectsDirSetting();
  renderList();
  if (wizVisible()) renderWizard();
};
$$("#prefStart button").forEach((b) => (b.onclick = () => setPref("startOn", b.dataset.val)));
$$("#prefLabel button").forEach((b) => (b.onclick = () => setPref("label", b.dataset.val)));
$$("#prefOpenAs button").forEach((b) => (b.onclick = () => setPref("openAs", b.dataset.val)));
$$("#termCursor button").forEach((b) => (b.onclick = () => setPref("termCursor", b.dataset.val)));
$("#termBlink").onchange = (e) => setPref("termBlink", e.target.checked);
$$("[data-tcolor]").forEach((i) => (i.oninput = () => setPref(i.dataset.tcolor, i.value)));
$("#termColorsReset").onclick = () => {
  for (const k of ["termBg", "termFg", "termCursorColor"]) state.prefs[k] = "";
  setPref("termOpacity", state.prefs.termOpacity);
};
$("#termOpacity").oninput = (e) => setPref("termOpacity", e.target.value);
$("#sidePeekDelay").oninput = (e) => setPref("sidePeekDelay", e.target.value);
function syncTermThemeSelect() {
  const sel = $("#termThemeSel");
  const v = state.prefs.termTheme || "app";
  // A Ghostty theme picked in an earlier version stays, its colours kept in the preferences.
  if (v.startsWith("ghostty:") && ![...sel.options].some((o) => o.value === v)) sel.append(new Option(v.slice(8), v));
  sel.value = v;
}
$("#termThemeSel").onchange = (e) => setPref("termTheme", e.target.value);
$$("#prefAgents [data-agent]").forEach(
  (c) => (c.onchange = () => setPref("agents", { ...(state.prefs.agents || {}), [c.dataset.agent]: c.checked })),
);
$$("#brandPresets [data-accent]").forEach(
  (b) => (b.onclick = () => setBrand(b.dataset.accent ? { accent: b.dataset.accent, action: b.dataset.action } : null)),
);
$("#brandAccent").oninput = (e) => setBrand({ ...currentBrand(), accent: e.target.value });
$("#brandAction").oninput = (e) => setBrand({ ...currentBrand(), action: e.target.value });
$("#launcherDefault").onchange = (e) => {
  const v = e.target.value.trim();
  state.prefs.launcher = !v || v === DEFAULT_LAUNCHER ? null : v;
  savePrefs();
  renderLaunchers();
};
$("#launcherReset").onclick = () => {
  state.prefs.launcher = null;
  savePrefs();
  renderLaunchers();
};
$("#launcherAdd").onclick = async () => {
  const folder = await pickDir();
  if (folder) addFolderLauncher(folder);
};
/** Settings → Advanced with a command row for `folder` (created from the default one), focused. */
function addFolderLauncher(folder) {
  const list = state.prefs.launchers || [];
  if (!list.some((l) => l.folder === folder)) {
    state.prefs.launchers = [...list, { folder, template: state.prefs.launcher || DEFAULT_LAUNCHER }];
    saveProjectConfig();
  }
  openTab("adv").then(() => {
    const i = state.prefs.launchers.findIndex((l) => l.folder === folder);
    const input = $$("#launcherList .launcher-row input")[i];
    input?.focus();
    input?.select();
  });
}
$("#editorCmd").onchange = (e) => {
  state.prefs.editorCmd = e.target.value.trim() || "code {dir}";
  savePrefs();
};
$("#folderCmd").onchange = (e) => {
  state.prefs.folderCmd = e.target.value.trim();
  savePrefs();
};
$("#scanCmd").onchange = (e) => {
  state.prefs.scanCmd = e.target.value.trim();
  secrets.cache.clear();
  savePrefs();
};
$("#scanReset").onclick = () => {
  state.prefs.scanCmd = "";
  $("#scanCmd").value = "";
  secrets.cache.clear();
  savePrefs();
};
$("#pickDirPref").onchange = (e) => {
  state.prefs.pickDir = e.target.value.trim();
  savePrefs();
};
$("#pickDirBrowse").onclick = async () => {
  const dir = await pickDir();
  if (!dir) return;
  state.prefs.pickDir = shortPath(dir);
  $("#pickDirPref").value = state.prefs.pickDir;
  savePrefs();
};
$("#prefYolo").onchange = (e) => {
  state.prefs.allowYolo = e.target.checked;
  saveProjectConfig();
};
$("#prefNotify").addEventListener("change", (e) => e.target.value !== "off" && askNotifyPermission());

// ------------------------------------------------------------------ activity history
// Every command the app runs for the user (fix and update tasks, git, AI commit messages,
// editor): kept in this browser storage, newest first, 100 at most. Its output, which may show a
// password or a client's data, is only kept in memory, until Odesk is closed.
const HIST_KEY = "odev-desk.history";
const HIST_OUT_CAP = 20000;
// eslint-disable-next-line no-control-regex -- matching terminal escape sequences is the point
const stripAnsi = (s) => s.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*(\x07|\x1b\\)/g, "");
/** Output of the runs since Odesk started, by the run's `id`. */
const histOutputs = new Map();
function loadHistoryLog() {
  try {
    return JSON.parse(localStorage.getItem(HIST_KEY) || "[]");
  } catch {
    return [];
  }
}
function saveHistoryLog(list) {
  try {
    localStorage.setItem(HIST_KEY, JSON.stringify(list));
  } catch {
    /* not kept */
  }
}
/** Earlier versions kept the outputs: they are removed. */
function forgetStoredOutputs() {
  const list = loadHistoryLog();
  if (list.some((h) => "output" in h)) saveHistoryLog(list.map((h) => ({ ...h, output: undefined })));
}
forgetStoredOutputs();
function logRun({ title, command, cwd, ok, output, echo = true }) {
  // Not blind: what Odesk ran also shows in the bottom panel's Output.
  if (echo) outBlock({ command, cwd, ok, output });
  const out = stripAnsi(output || "");
  const id = crypto.randomUUID();
  const list = [{ id, at: Date.now(), title, command, cwd, ok }, ...loadHistoryLog()].slice(0, 100);
  saveHistoryLog(list);
  histOutputs.set(id, out.slice(-HIST_OUT_CAP));
  const kept = new Set(list.map((h) => h.id));
  for (const old of histOutputs.keys()) if (!kept.has(old)) histOutputs.delete(old);
  if (!$("#pane-hist").hidden) void renderHistory();
}
/** A command Odesk ran, in the history: what it printed is there until Odesk is closed. */
function histCommand(h) {
  const d = el("details", "hist-run");
  const sum = el("summary");
  const st = h.ok === true ? "✓" : h.ok === false ? "✗" : "•";
  sum.append(
    el("span", `hr-st ${h.ok === true ? "ok" : h.ok === false ? "ko" : ""}`, st),
    el("span", "hr-title", h.title),
    histWhen(h.at),
  );
  const output = histOutputs.get(h.id);
  const out = el("pre", "hr-out", output || T(output === undefined ? "hist.output_gone" : "hist.no_output"));
  const copy = el("button", "btn sm", T("hist.copy"));
  copy.onclick = () => copyText([`$ ${h.command}`, output].filter(Boolean).join("\n"), T("hist.copied"));
  d.append(
    sum,
    h.cwd ? el("div", "hr-cwd mono", shortPath(h.cwd)) : "",
    el("code", "hr-cmd", h.command || ""),
    out,
    copy,
  );
  return d;
}
/** Something allowed or sent out, as the backend wrote it down (audit.rs). */
function histDecision({ at, kind, ...detail }) {
  const d = el("details", "hist-run");
  const sum = el("summary");
  const mark = el("span", "hr-st");
  mark.append(icon(kind.startsWith("net.") ? "globe" : kind.startsWith("dirs.") ? "folder" : "check"));
  const title = el("span", "hr-title", T(`audit.k.${kind}`, {}, kind));
  // Which site, without opening the line.
  if (typeof detail.host === "string") title.append(el("span", "hr-what", detail.host));
  sum.append(mark, title, histWhen(at));
  const text = Object.entries(detail)
    .filter(([, v]) => v !== null && v !== "")
    .map(([k, v]) => `${k}: ${typeof v === "object" ? JSON.stringify(v) : v}`)
    .join("\n");
  d.append(sum, el("pre", "hr-out", text));
  return d;
}
const histWhen = (at) =>
  el("span", "hr-when", new Date(at).toLocaleTimeString(getLang(), { hour: "2-digit", minute: "2-digit" }));
const HIST_MAX = 300;
let histKind = "";
/** Settings → History: the commands and the decisions together, day by day. */
async function renderHistory() {
  const kind = histKind;
  $$("#histKind button").forEach((b) => b.setAttribute("aria-checked", String(b.dataset.val === kind)));
  const said = kind === "cmd" ? [] : (await call("audit_log", { prefix: kind, limit: 500 }).catch(() => null)) || [];
  if (kind !== histKind) return;
  const ran = kind && kind !== "cmd" ? [] : loadHistoryLog();
  const list = [
    ...ran.map((h) => [+new Date(h.at), histCommand, h]),
    ...said.map((a) => [+new Date(a.at), histDecision, a]),
  ]
    .sort((a, b) => b[0] - a[0])
    .slice(0, HIST_MAX);
  $("#histEmpty").hidden = list.length > 0;
  let day = "";
  const rows = [];
  for (const [at, draw, item] of list) {
    const date = new Date(at).toLocaleDateString(getLang(), { weekday: "long", day: "numeric", month: "long" });
    if (date !== day) rows.push(el("h4", "hist-day", (day = date)));
    rows.push(draw(item));
  }
  $("#histList").replaceChildren(...rows);
}
$$("#histKind button").forEach(
  (b) =>
    (b.onclick = () => {
      histKind = b.dataset.val;
      void renderHistory();
    }),
);
$("#auditExport").onclick = async () => {
  const list = await call("audit_log", { prefix: "", limit: 2000 });
  copyText(JSON.stringify(list, null, 2), T("audit.copied"));
};
$("#histClear").onclick = () => {
  try {
    localStorage.removeItem(HIST_KEY);
  } catch {
    /* nothing kept */
  }
  histOutputs.clear();
  void renderHistory();
};
$("#sbHist").onclick = () => openTab("hist");
// odev keeps its own command history (no output) in its database: shown as it is, in a task.
$("#histOdev").onclick = () => {
  $("#overlay").hidden = true;
  runOdevTask(T("hist.odev"), ["history"]);
};

// ------------------------------------------------------------------ brand colours
// Accent (buttons, selection) and action (links, live state) colours; the soft and hover
// variants derive from them so both themes keep working.
const BRAND_DEFAULT = { accent: "#714b67", action: "#017e84" };
const currentBrand = () => state.prefs.brand || BRAND_DEFAULT;
function applyBrand() {
  // Only the two base colours are set: style.css derives every other shade (hover, soft,
  // text, selection, logo) from them, in both themes.
  const root = document.documentElement.style;
  const b = state.prefs.brand;
  const profAccent = effectiveProfile()?.accent || "";
  if (profAccent) {
    root.setProperty("--accent", profAccent);
    root.setProperty("--action", profAccent);
  } else if (!b) {
    ["--accent", "--action"].forEach((v) => root.removeProperty(v));
  } else {
    root.setProperty("--accent", b.accent);
    root.setProperty("--action", b.action);
  }
  const cur = currentBrand();
  $("#brandAccent").value = cur.accent;
  $("#brandAction").value = cur.action;
  const locked = !!profAccent;
  $("#brandField").classList.toggle("is-locked", locked);
  $("#brandSub").textContent = locked
    ? T("ui.brand_by_profile", { name: effectiveProfile()?.name || "" })
    : T("ui.brand_sub");
  $("#brandAccent").disabled = locked;
  $("#brandAction").disabled = locked;
  $$("#brandPresets [data-accent]").forEach((x) => {
    x.disabled = locked;
    x.setAttribute(
      "aria-checked",
      b ? x.dataset.accent === b.accent && x.dataset.action === b.action : !x.dataset.accent,
    );
  });
}
/** The window's zoom (Settings → Interface → Interface size); the terminals refit on the resize it causes. */
function applyUiZoom() {
  call("set_ui_zoom", { scale: (Number(state.prefs.uiZoom) || 100) / 100 }).catch(() => {});
}
function setBrand(b) {
  state.prefs.brand = b;
  savePrefs();
  applyTheme();
}

// ------------------------------------------------------------------ launchers (Settings → Advanced)
function renderLaunchers() {
  $("#launcherDefault").value = state.prefs.launcher || DEFAULT_LAUNCHER;
  const list = state.prefs.launchers || [];
  $("#launcherList").replaceChildren(
    ...list.map((l, i) => {
      const row = el("div", "launcher-row");
      const folder = el("span", "mono lf", shortPath(l.folder));
      folder.title = l.folder;
      const input = el("input", "input mono");
      input.value = l.template;
      input.setAttribute("aria-label", T("adv.template_for", { folder: l.folder }));
      input.onchange = () => {
        list[i].template = input.value.trim();
        saveProjectConfig();
        renderLaunchPreview();
      };
      const del = el("button", "icon-btn sm", "✕");
      del.setAttribute("aria-label", T("adv.remove"));
      del.onclick = () => {
        list.splice(i, 1);
        saveProjectConfig();
        renderLaunchers();
      };
      row.append(folder, input, del);
      return row;
    }),
  );
  $("#launcherNone").hidden = list.length > 0;
  $("#editorCmd").value = state.prefs.editorCmd || "code {dir}";
  $("#folderCmd").value = state.prefs.folderCmd || "";
  $("#scanCmd").value = state.prefs.scanCmd || "";
  $("#pickDirPref").value = state.prefs.pickDir || "";
  $("#prefYolo").checked = !!state.prefs.allowYolo;
  // Not even shown until the command line authorized yolo.
  $("#advYoloCard").hidden = !state.yoloOk;
  renderLaunchPreview();
}
function renderLaunchPreview() {
  const sample = {
    session: { id: "7c1f…", agent: "claude" },
    draft: { cwd: (state.prefs.launchers || [])[0]?.folder || "", dirs: [], model: "opus" },
  };
  $("#launcherPreview").textContent = launchLine(sample);
}

// ------------------------------------------------------------------ approvals from the keyboard
/* The keys answer one request at a time, the one whose buttons show them: the oldest of the
   conversation shown, else the oldest network card. */
const asked = { card: null, at: 0 };
/** A request just shown takes no key yet: the keys pressed were meant for the one before. */
const ASK_KEYS_MS = 500;
const overlayOpen = () => !$("#palette").hidden || $$(".overlay").some((o) => !o.hidden);
function markAnswer(btn, allows, refuses) {
  if (allows) btn.dataset.answer = "allow";
  else if (refuses) btn.dataset.answer = "deny";
}
function showAskKeys() {
  const card = [...$$(".cv-approval"), ...$$(".net-card.ask")].find((x) => x.offsetParent) || null;
  if (card !== asked.card) Object.assign(asked, { card, at: performance.now() });
  $$(".ask-key").forEach((k) => k.remove());
  for (const btn of card?.querySelectorAll("[data-answer]") || [])
    btn.append(el("kbd", "ask-key", keyLabel(keysOfShortcut(`sc.${btn.dataset.answer}`))));
}
const askKeysSoon = () => requestAnimationFrame(showAskKeys);
function answerAsk(answer) {
  const { card, at } = asked;
  if (!card?.isConnected || !card.offsetParent || overlayOpen() || performance.now() - at < ASK_KEYS_MS) return;
  card.querySelector(`[data-answer="${answer}"]`)?.click();
}

// ------------------------------------------------------------------ keyboard shortcuts
// IDE-style shortcuts. Ctrl+N/K/P/B also mean something to the shell and to Claude's prompt
// (readline), so in a terminal they need Shift, as in VS Code's terminal; the other ones work
// everywhere and are kept from the terminal so they don't reach the conversation.
const currentSession = () => state.current?.session;
function moveInList(step) {
  const ids = $$(".conv[data-id]").map((li) => li.dataset.id);
  if (!ids.length) return;
  const i = ids.indexOf(state.current?.key);
  const s = state.sessions.find((x) => x.id === ids[(i + step + ids.length) % ids.length]);
  if (s) openSession(s);
}
function cycleOpen(step) {
  const keys = tabOrder();
  if (keys.length < 2) return;
  const next = keys[(keys.indexOf(state.current?.key) + step + keys.length) % keys.length];
  openTabKey(next);
}
function zoomTerminal(delta) {
  const size = delta ? Math.min(22, Math.max(10, Number(state.prefs.fontSize || 13) + delta)) : 13;
  setPref("fontSize", String(size));
}
function toggleSidebar() {
  setPeek(false);
  state.prefs.sideHidden = !state.prefs.sideHidden;
  document.body.classList.toggle("no-side", state.prefs.sideHidden);
  savePrefs();
  requestAnimationFrame(applySideWidth);
}
$("#hideSide").onclick = toggleSidebar;

// ------------------------------------------------------------------ header (Settings → Interface → Icons in the header)
// As in GNOME Console: + (and ▾ for more) on the left, the title in the middle, the overview of
// the open conversations and the ☰ menu on the right; tabs get their own row underneath.
// File and Quit move into ☰ (Restart is in the conversation's own menu, on its tab); the other
// buttons go to the bar under the tabs, in their groups.
// On Linux the header is the title bar too (client-side decorations, as GNOME apps): the system
// one is turned off, the header drags the window (double-click maximises) and has its own ✕.
// macOS keeps its own title bar and traffic lights, and so does WSL (state.wsl), whose window
// sits among Windows ones. The first-run setup covers the header: the system title bar is back
// while it is shown, or the window could be neither moved nor closed.
const csdOk = () => /Linux/.test(navigator.userAgent) && !state.wsl;
/** Between the groups of the conversation's buttons, in the bar under the tabs. */
const HEAD_SEPS = [el("span", "head-sep")];
// Buttons that go together drawn as one: the panel's Files and Git, and Git's push.
const HEAD_GROUPS = [el("span", "btn-group")];
function syncConvBar() {
  askKeysSoon();
  const bar = $("#convBar");
  if (!bar) return;
  const inBar = !!state.prefs.headIcons && document.body.classList.contains("tabs-mode");
  if (inBar) {
    $("#convBarPills").append($("#status"), $("#yoloPill"));
    HEAD_GROUPS[0].append($("#filesBtn"), $("#gitBtn"), $("#agentsBtn"), $("#quickPush"));
    $("#convBarActions").append($("#instrBtn"), HEAD_SEPS[0], HEAD_GROUPS[0]);
    const cwd = currentCwd();
    const cwdEl = $("#convCwd");
    cwdEl.textContent = cwd ? shortPath(cwd) : "";
    cwdEl.title = cwd || "";
    cwdEl.hidden = !cwd;
    syncCmdChip();
  } else {
    const ttlWrap = $(".chat-head .ttl-wrap");
    if (ttlWrap) ttlWrap.after($("#status"), $("#yoloPill"), $("#instrBtn"));
    const addFile = $("#addFileBtn");
    if (addFile) addFile.after($("#filesBtn"), $("#gitBtn"), $("#agentsBtn"), $("#quickPush"));
    [...HEAD_SEPS, ...HEAD_GROUPS].forEach((s) => s.remove());
  }
  bar.hidden = !inBar || !state.current || wiz.active;
  if (bar.hidden) $("#convCmdBox").hidden = true;
  void syncRecapBar();
}
/** The command line a terminal was started with, apart from the folder it ran in: the backend
 * returns them as "folder $ command". */
function splitLaunch(launch) {
  const at = launch.indexOf(" $ ");
  return at < 0 ? { dir: "", line: launch } : { dir: launch.slice(0, at), line: launch.slice(at + 3) };
}
/** A path as the shell reads it: quoted only when it has to be. */
const shellArg = (s) => (/^[\w@%+=:,./~-]+$/.test(s) ? s : `'${s.replace(/'/g, "'\\''")}'`);
/** The program that started the open conversation (odev ai, sarang…), next to its folder: a
 * click shows its whole command line, one option per line, to check what was run. */
function syncCmdChip() {
  const cmd = (state.current && state.terms.get(state.current.key)?.launchCmd) || "";
  const chip = $("#convCmd");
  const words = shellWords(splitLaunch(cmd).line);
  chip.hidden = !words.length;
  chip.textContent = words[0] === "odev" && words[1] === "ai" ? "odev ai" : (words[0] || "").split("/").pop();
  if ($("#convCmdBox").dataset.cmd !== cmd || !words.length) closeCmdBox();
  chip.setAttribute("aria-expanded", String(!$("#convCmdBox").hidden));
}
/** Hide the command, and give the keyboard back to the terminal rather than leave the chip
 * looking selected. */
function closeCmdBox(refocus) {
  const box = $("#convCmdBox");
  if (box.hidden) return;
  box.hidden = true;
  $("#convCmd").setAttribute("aria-expanded", "false");
  $("#convCmd").blur();
  const t = refocus && state.terms.get(state.current?.key);
  if (t) focusTerm(t);
}
/** Split a command line as the shell would, for display only: quotes kept out, one word each. */
function shellWords(line) {
  return [...line.matchAll(/'((?:[^']|'\\'')*)'|"((?:[^"\\]|\\.)*)"|(\S+)/g)].map((m) =>
    m[1] !== undefined ? m[1].replace(/'\\''/g, "'") : (m[2] ?? m[3]),
  );
}
/** The command line, an option and its value on one line each, ready to read or copy. */
function commandLines(cmd) {
  const words = cmd.match(/'(?:[^']|'\\'')*'|"(?:[^"\\]|\\.)*"|\S+/g) || [];
  const lines = [];
  // A word after an option is its value, except the last one: the message, after a switch like -y.
  words.forEach((w, i) => {
    const last = lines.at(-1);
    const joins = /^-/.test(last || "") && !last.includes(" ") && !/^-/.test(w) && i < words.length - 1;
    if (joins) lines[lines.length - 1] = `${last} ${w}`;
    else lines.push(w);
  });
  const [prog = "", ...rest] = lines;
  const head = /^odev$/.test(prog) && rest[0] === "ai" ? `${prog} ${rest.shift()}` : prog;
  return [head, ...rest].join(" \\\n    ");
}
/** The command as typed in a terminal: a prompt, the cd into its folder, then the command. */
function shellBlock(dir, line) {
  const pre = el("pre", "cmd-shell");
  const prompt = (text) => pre.append(el("span", "ps", "$ "), `${text}\n`);
  if (dir) prompt(`cd ${shellArg(dir)}`);
  prompt(commandLines(line));
  return pre;
}
$("#convCmd").onclick = () => {
  const box = $("#convCmdBox");
  const cmd = state.terms.get(state.current?.key)?.launchCmd || "";
  if (!box.hidden || !cmd) return closeCmdBox(true);
  const { dir, line } = splitLaunch(cmd);
  const copy = el("button", "btn sm cmd-copy");
  copy.type = "button";
  copy.append(svgIcon("copy"), el("span", "", T("term.copy")));
  copy.onclick = async () => {
    await copyText(dir ? `cd ${shellArg(dir)} && ${line}` : line);
    copy.replaceChildren(svgIcon("tick"), el("span", "", T("cmd.copied")));
    setTimeout(() => copy.replaceChildren(svgIcon("copy"), el("span", "", T("term.copy"))), 1500);
  };
  const close = el("button", "icon-btn");
  close.type = "button";
  close.title = T("task.close");
  close.setAttribute("aria-label", T("task.close"));
  close.append(svgIcon("close"));
  close.onclick = () => closeCmdBox(true);
  const head = el("div", "row");
  head.append(el("b", "", T("cmd.title")), el("span", "grow"), close);
  const shell = el("div", "cmd-shell-wrap");
  shell.append(shellBlock(dir, line), copy);
  box.replaceChildren(head, shell);
  box.dataset.cmd = cmd;
  box.hidden = false;
  syncCmdChip();
};
$("#convCmdBox").onkeydown = (e) => {
  if (e.key === "Escape") closeCmdBox(true);
};
function applyHeadLayout() {
  const on = !!state.prefs.headIcons;
  const csd = on && csdOk() && $("#setup").hidden;
  document.body.classList.toggle("head-icons", on);
  document.body.classList.toggle("tab-chrome", state.prefs.tabStyle === "chrome");
  document.body.classList.toggle("tab-scroll", state.prefs.tabOverflow === "scroll");
  document.body.classList.toggle("csd", csd);
  document.body.classList.toggle("win-buttons", !!state.prefs.winButtons);
  // Only where Odesk draws the title bar: elsewhere the system's own already has its buttons.
  $("#winButtonsField").hidden = !(on && csdOk());
  syncMaxButton();
  syncConvBar();
  if (/Linux/.test(navigator.userAgent))
    try {
      window.__TAURI__.window
        .getCurrentWindow()
        .setDecorations(!csd)
        .catch(() => document.body.classList.remove("csd"));
    } catch {
      document.body.classList.remove("csd");
    }
}
/** The maximize button turns into "restore" on a maximized window, however it got there. */
async function syncMaxButton() {
  if (!document.body.matches(".csd.win-buttons")) return;
  const max = await window.__TAURI__.window
    .getCurrentWindow()
    .isMaximized()
    .catch(() => false);
  const btn = $("#winMax");
  const key = max ? "head.win_restore" : "head.win_max";
  if (btn.dataset.i18nTitle === key) return;
  btn.dataset.i18nTitle = btn.dataset.i18nAria = key; // read again when the language changes
  btn.title = T(key);
  btn.setAttribute("aria-label", T(key));
  btn.dataset.icon = max ? "win-restore" : "win-max"; // same for applyIcons
  btn.replaceChildren(svgIcon(btn.dataset.icon));
}
let maxTimer;
window.addEventListener("resize", () => {
  clearTimeout(maxTimer);
  maxTimer = setTimeout(syncMaxButton, 100);
});
$("#winMin").onclick = () => window.__TAURI__.window.getCurrentWindow().minimize();
$("#winMax").onclick = () => window.__TAURI__.window.getCurrentWindow().toggleMaximize();
$("#winClose").onclick = () => window.__TAURI__.window.getCurrentWindow().close();
// Without the system title bar, GTK no longer resizes the window from its edges: do it here.
$$(".win-resize [data-dir]").forEach(
  (h) =>
    (h.onmousedown = (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      window.__TAURI__.window
        .getCurrentWindow()
        .startResizeDragging(h.dataset.dir)
        .catch(() => {});
    }),
);
const currentCwd = () => state.current?.session?.cwd || state.current?.draft?.cwd || "";
const usable = (sel) => !$(sel).hidden && !$(sel).disabled;
$("#headNew").onclick = (e) => (e.shiftKey || e.ctrlKey || e.metaKey ? quickCreate() : openWizard());
$("#headNew").onauxclick = (e) => e.button === 1 && quickCreate();
for (const id of ["#headNewMore", "#newConvMore"])
  $(id).onclick = (e) => {
    e.stopPropagation();
    // Under the whole "+ ▾" of the header, not its ▾ only.
    showNewMenu(id === "#headNewMore" ? $("#headNewWrap") : $(id));
  };
$("#mainMenuBtn").onclick = (e) => {
  e.stopPropagation();
  const cwd = currentCwd();
  const folders = convFolders();
  showMenu(
    [
      !$("#renameBtn").hidden && [T("conv.rename"), "F2", startHeaderRename, "pencil"],
      usable("#addFileBtn") && [T("menu.addfile"), "", () => $("#addFileBtn").click(), "paperclip"],
      "-",
      // With the command of Settings → Advanced, else in the file manager.
      perFolder(folders, (d) => T("menu.folder", { name: baseName(d) }), T("menu.folders"), openFolder, "folder"),
      perFolder(
        folders,
        (d) => T("menu.terminal", { name: baseName(d) }),
        T("menu.terminals"),
        openTerminalIn,
        "terminal",
        "Ctrl+Alt+T",
      ),
      (cwd || PROJECT) && [T("editor.open"), "Ctrl+Alt+E", () => openInEditor(cwd || PROJECT), "code"],
      (cwd || PROJECT) && [T("proj.menu"), "", () => openProjectSettings(cwd || PROJECT), "sliders"],
      // The list hidden, its "Settings & help" is too: Odesk's own entries come here.
      ...(state.prefs.sideHidden ? ["-", ...appMenuEntries()] : []),
      "-",
      usable("#stopBtn") && [T("conv.stop"), "", () => $("#stopBtn").click(), "stop", true],
    ],
    $("#mainMenuBtn"),
  );
};

/** Odesk's own entries, under "Settings & help" at the bottom of the list. */
function appMenuEntries() {
  return [
    [T("menu.settings"), "Ctrl+,", () => openTab("ui"), "settings"],
    newWindowEntry(currentCwd()),
    [T("sc.palette"), "Ctrl+P", () => openPalette(), "search"],
    "-",
    [T("nav.keys"), "F1", () => openTab("keys"), "keyboard"],
    [T("nav.news"), "", () => openTab("news"), "sparkles"],
  ];
}

/* ---- The quota of the open conversation's agent, under the list (quota.rs asks the agent). */
const QUOTA_EVERY_MS = 5 * 60 * 1000;
function quotaRow(label, w) {
  const row = el("span", "q-row");
  row.classList.toggle("warn", w.percent >= 75 && w.percent < 95);
  row.classList.toggle("full", w.percent >= 95);
  const bar = el("span", "q-bar");
  const fill = el("span", "q-fill");
  fill.style.width = `${Math.min(100, Math.max(0, w.percent))}%`;
  bar.append(fill);
  row.append(el("span", "q-l", label), bar, el("span", "q-p", quotaPercent(w.percent)));
  return row;
}
/** "44%" in English, "44 %" in French, never split over two lines. */
const quotaPercent = (n) =>
  new Intl.NumberFormat(getLang(), { style: "percent", maximumFractionDigits: 0 }).format(n / 100);
/** When a limit starts again: its time today, else its day and time. */
function quotaWhen(iso) {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const today = at.toDateString() === new Date().toDateString();
  const opts = today
    ? { hour: "2-digit", minute: "2-digit" }
    : { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" };
  return at.toLocaleString(getLang(), opts);
}
// cache: agent → { at, limits, failed }; asking: agent → its question under way; open: the card shows every assistant.
const quota = { cache: new Map(), asking: new Map(), open: false };
/** Still worth showing without asking again; no answer is asked again sooner, the user may have signed in. */
const quotaFresh = (known) => !!known && Date.now() - known.at < (known.failed ? 60_000 : QUOTA_EVERY_MS);
/** Asks an agent its quota, one question at a time, and brings the card up to date. */
function askQuota(agent) {
  if (!quota.asking.has(agent)) quota.asking.set(agent, askQuotaNow(agent));
  return quota.asking.get(agent);
}
async function askQuotaNow(agent) {
  const answer = await invoke("agent_quota", { agent }).then(
    (limits) => ({ limits: limits || [], failed: false }),
    () => ({ limits: [], failed: true }),
  );
  const known = { at: Date.now(), ...answer };
  quota.cache.set(agent, known);
  quota.asking.delete(agent);
  redrawQuota();
  return known;
}
const quotaAgent = () => (state.current ? agentOf(state.current.key) : "claude");
/** The model of the conversation in front of the user, by its name, for Antigravity's families. */
function quotaModel() {
  const c = chats.get(state.current?.key);
  const model = c?.opts?.model.current || c?.runModel || state.current?.draft?.model;
  if (!model) return quotaStartModel();
  // Until its agent is ready, a chat has no list: the one the agent gave last time names its model.
  const list = c?.opts?.model.list.length ? c.opts.model.list : state.prefs.agentChoices?.[quotaAgent()]?.models;
  return list?.find((x) => x.value === model)?.label || model;
}
/** A new conversation getting ready, no model asked: the one its agent starts with. A resumed one
 * may have another: not guessed. */
const quotaStartModel = () => (state.current?.session ? "" : state.prefs.defaultModels?.[quotaAgent()] || "");
/** "Gemini Models" → "Gemini". */
const quotaFamilyName = (group) => group.replace(/\s*\bmodels?$/i, "").trim() || group;
/** Limits without a family apply to every model; Claude adds the week of a model with its own (Fable),
 * shown when that model is in use or nearly used up. */
function quotaFamily(limits, inUse = quotaModel()) {
  const shared = limits.filter((l) => !l.group);
  const own = limits.filter((l) => l.group);
  if (!shared.length) return quotaPickFamily(own, inUse);
  const model = inUse.toLowerCase();
  return [...shared, ...own.filter((l) => l.percent >= 75 || model.includes(l.group.toLowerCase()))];
}
/** Antigravity counts per model family: the family of the model in use, else all of them (the most
 * used one alone would announce Claude's limit to someone working with Gemini). */
function quotaPickFamily(limits, inUse) {
  const groups = [...new Set(limits.map((l) => l.group))];
  if (groups.length < 2) return limits;
  const model = inUse.toLowerCase();
  const word = (g) =>
    g
      .toLowerCase()
      .split(/\W+/)
      .filter((w) => w.length > 2 && w !== "models" && w !== "and");
  const mine = groups.find((g) => model && word(g).some((w) => model.includes(w)));
  return mine ? limits.filter((l) => l.group === mine) : limits;
}
/** In the open card, when a limit starts again goes under its bar. */
function quotaDated(row, l) {
  if (!quota.open || !l.resets_at) return row;
  row.classList.add("q-dated");
  row.append(el("span", "q-when", T("chat.usage_reset", { when: quotaWhen(l.resets_at) })));
  return row;
}
/** Several families: one row each, its fullest limit; the others are in the tip. */
function quotaRows(shown, families, what) {
  if (families.length < 2) return shown.map((l) => quotaDated(quotaRow(what(l), l), l));
  return families.map((g) => {
    const fullest = shown.filter((l) => l.group === g).reduce((x, y) => (y.percent > x.percent ? y : x));
    const row = quotaRow(quotaFamilyName(g), fullest);
    row.classList.add("q-family");
    return quotaDated(row, fullest);
  });
}
const QUOTA_ORDER = ["session", "week", "month"];
/** The open conversation's context, as a row of the box under the list; null when unknown. */
function quotaCtxRow(agent) {
  const c = state.current && chats.get(state.current.key);
  const u = c && !c.ended && c.agent === agent ? chatContextOf(c) : null;
  if (!u) return null;
  const row = quotaRow(T("quota.context"), { percent: ctxPercent(u) });
  row.classList.add("q-ctx");
  row.title = T("quota.context_tip", { used: compactNum(u.used), max: compactNum(u.max) });
  return row;
}
function quotaHead(agent, family = "") {
  const head = el("span", "q-head");
  const who = el("span", "q-head-who");
  if (agent in ICONS) who.append(icon(agent, `a-${agent}`));
  who.append(el("span", "q-head-name", `${AGENT_LABEL[agent] || agent}${family}`));
  head.append(who);
  return head;
}
/** An assistant's name and limits, and the same in words. */
function quotaBlock(agent, limits, inUse) {
  const shown = quotaFamily(limits, inUse).sort(
    (x, y) => !!x.group - !!y.group || QUOTA_ORDER.indexOf(x.window) - QUOTA_ORDER.indexOf(y.window),
  );
  const families = shown[0].group ? [...new Set(shown.map((l) => l.group))] : [];
  const family = families.length === 1 ? ` (${quotaFamilyName(families[0])})` : "";
  // Next to the shared limits, a model's own week is named after the model.
  const what = (l) => (l.group && !families.length ? l.group : T(`quota.${l.window}`));
  const whatFull = (l) => (families.length > 1 ? `${quotaFamilyName(l.group)}, ${what(l).toLowerCase()}` : what(l));
  const head = quotaHead(agent, family);
  // Of several families, one date would not say whose it is; in the open card each limit has its own.
  const firstReset = !quota.open && families.length < 2 && shown.find((l) => l.resets_at)?.resets_at;
  if (firstReset) head.append(el("span", "q-head-when", T("chat.usage_reset", { when: quotaWhen(firstReset) })));
  const words = [
    T("quota.tip_head", { agent: `${AGENT_LABEL[agent] || agent}${family}` }),
    ...shown.map((l) =>
      T(l.resets_at ? "quota.tip_line" : "quota.tip_line_full", {
        what: whatFull(l),
        n: Math.round(l.percent),
        when: quotaWhen(l.resets_at),
      }),
    ),
  ].join("\n");
  return { nodes: [head, ...quotaRows(shown, families, what)], words };
}
/** The assistants the open card adds to the one in use: those that count something. Claude's own
 * subscription is one of them when the conversation is on another server. */
const quotaOthers = (agent) => usableAgents().filter((a) => a !== "opencode" && (a !== agent || !!otherAiServer()));
/** Another assistant in the open card; nothing once it is known to have no limits. */
function quotaOther(agent) {
  const known = quota.cache.get(agent);
  if (known?.limits.length) return quotaBlock(agent, known.limits, "");
  if (known && !known.failed) return null;
  const words = T(known ? "quota.failed_short" : "chat.usage_loading");
  return { nodes: [quotaHead(agent), el("span", "q-note", words)], words: `${AGENT_LABEL[agent]}: ${words}` };
}
function drawQuota(agent, limits) {
  const box = $("#quotaBox");
  const ctx = quotaCtxRow(agent);
  box.hidden = !limits.length && !ctx;
  if (box.hidden) return foldQuota();
  const mine = limits.length ? quotaBlock(agent, limits, quotaModel()) : { nodes: [], words: ctx.title };
  if (ctx) mine.nodes.push(ctx);
  const others = quota.open ? quotaOthers(agent).map(quotaOther).filter(Boolean) : [];
  const blocks = [...others, mine].map(({ nodes }) => {
    const block = el("span", "q-block");
    block.append(...nodes);
    return block;
  });
  box.replaceChildren(...blocks);
  // Said, not shown: the open card has it all.
  box.setAttribute("aria-description", [...others, mine].map((b) => b.words).join("\n"));
}
/** The card again, from what is known. */
function redrawQuota() {
  if (state.prefs.showQuota === false) return;
  const agent = quotaAgent();
  drawQuota(agent, otherAiServer() ? [] : quota.cache.get(agent)?.limits || []);
}
/** Pointed at, the card grows over the list with the other assistants; its place in the page stays the same. */
function unfoldQuota() {
  const box = $("#quotaBox");
  if (quota.open || box.hidden || !quotaPop.infoPop.hidden) return;
  box.parentElement.style.height = `${box.offsetHeight}px`;
  box.classList.add("open");
  quota.open = true;
  redrawQuota();
  for (const a of quotaOthers(quotaAgent())) if (!quotaFresh(quota.cache.get(a))) void askQuota(a);
}
function foldQuota() {
  clearTimeout(quota.timer);
  if (!quota.open) return;
  quota.open = false;
  $("#quotaBox").classList.remove("open");
  $("#quotaBox").parentElement.style.height = "";
  redrawQuota();
}
/** The quota of the open conversation's agent: what is known at once, asked again past 5 minutes. */
async function refreshQuota(force = false) {
  const agent = quotaAgent();
  const installed = !state.installedAgents || state.installedAgents.includes(agent);
  if (state.prefs.showQuota === false || !installed) {
    $("#quotaBox").hidden = true;
    return;
  }
  if (otherAiServer()) return drawQuota(agent, []);
  const known = quota.cache.get(agent);
  drawQuota(agent, known?.limits || []);
  if (force || !quotaFresh(known)) await askQuota(agent);
}
/** The details above the card when no chat is open to show them in: the same window as /usage. */
const quotaPop = { infoPop: $("#quotaPop") };
// Not at once: a pointer only passing by opens nothing.
$("#quotaBox").onmouseenter = () => {
  clearTimeout(quota.timer);
  quota.timer = setTimeout(unfoldQuota, 250);
};
$("#quotaBox").onmouseleave = foldQuota;
$("#quotaBox").onfocus = (e) => e.target.matches(":focus-visible") && unfoldQuota();
$("#quotaBox").onblur = foldQuota;
$("#quotaBox").onclick = (e) => {
  const onContext = !!e.target.closest(".q-ctx"); // before folding, which draws the rows anew
  foldQuota();
  const c = state.current && chats.get(state.current.key);
  if (c && !c.ended && onContext) return void chatContextPop(c);
  if (c && !c.ended) return void chatUsagePop(c, true);
  if (!quotaPop.infoPop.hidden) return chatInfoHide(quotaPop);
  const agent = quotaAgent();
  Object.assign(quotaPop, { agent, agentName: AGENT_LABEL[agent] || agent, acpUsage: null });
  chatUsagePop(quotaPop, true);
};
document.addEventListener("pointerdown", (e) => {
  if (!quotaPop.infoPop.hidden && !e.target.closest("#quotaPop, #quotaBox")) chatInfoHide(quotaPop);
});
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  foldQuota();
  if (!quotaPop.infoPop.hidden) chatInfoHide(quotaPop);
});
setTimeout(refreshQuota, 4000);
setInterval(() => refreshQuota(true), QUOTA_EVERY_MS);

// List hidden: a click on the handle at the window's left edge (or the pointer on it, with Settings →
// Interface → Open the list on hover) slides the list over the terminal, for a quick switch; it goes
// away once the pointer leaves it or a conversation is opened. The handle has its own column, beside
// the terminal, so working near the terminal's edge never brings the list in.
let peekTimer;
function setPeek(on) {
  clearTimeout(peekTimer);
  document.body.classList.toggle("side-peek", on && !!state.prefs.sideHidden);
}
$("#sideEdge").onclick = () => setPeek(!document.body.classList.contains("side-peek"));
$("#sideEdge").onmouseenter = (e) => {
  // Selecting text in the terminal drags the pointer toward the left edge: do not slide the list in.
  if (e.buttons || !state.prefs.sidePeekHover) return;
  clearTimeout(peekTimer);
  // Not at once: a pointer only passing by, or going to select text near the edge, is left alone.
  peekTimer = setTimeout(
    () => pointerOnEdge() && setPeek(true),
    Number(state.prefs.sidePeekDelay ?? PREF_DEFAULTS.sidePeekDelay),
  );
};
// Where the pointer was last seen in the window. With a screen on the left, leaving toward it
// crosses the handle, and WebKitGTK does not always say the pointer left: the list slid in
// while the pointer was on the other screen. It now slides in only if the pointer is still on
// the handle, not on the window's very first column (the last point seen when it left).
const lastPointer = { x: -1, y: -1, inside: false };
document.addEventListener(
  "mousemove",
  (e) => Object.assign(lastPointer, { x: e.clientX, y: e.clientY, inside: true }),
  { capture: true, passive: true },
);
document.documentElement.addEventListener("mouseleave", () => {
  lastPointer.inside = false;
  if (!document.body.classList.contains("side-peek")) clearTimeout(peekTimer);
});
window.addEventListener("blur", () => !document.body.classList.contains("side-peek") && clearTimeout(peekTimer));
function pointerOnEdge() {
  const { x, y, inside } = lastPointer;
  const r = $("#sideEdge").getBoundingClientRect();
  return inside && x >= 1 && x <= r.right && y >= r.top && y <= r.bottom;
}
document.addEventListener(
  "mousedown",
  () => !document.body.classList.contains("side-peek") && clearTimeout(peekTimer),
  true,
);
$("#sideEdge").onmouseleave = () => !document.body.classList.contains("side-peek") && clearTimeout(peekTimer);
$(".side").onmouseenter = () => clearTimeout(peekTimer);
$(".side").onmouseleave = (e) => {
  // Menus and popovers opened from the list sit outside it: keep the list while one is open.
  if (!document.body.classList.contains("side-peek") || $(".menu:not([hidden])")) return;
  if (e.relatedTarget?.closest?.("#sideEdge")) return;
  peekTimer = setTimeout(() => setPeek(false), 250);
};
$("#showSide").onclick = toggleSidebar;
/** The search field, under the header's 🔍: open while asked for or while it holds a search. */
function setSearchOpen(on) {
  $("#searchRow").hidden = !on;
  $("#searchBtn").setAttribute("aria-expanded", String(on));
}
const focusSearch = () => {
  if (state.prefs.sideHidden) toggleSidebar();
  setSearchOpen(true);
  $("#q").focus();
  $("#q").select();
};
$("#searchBtn").onclick = () => ($("#searchRow").hidden ? focusSearch() : closeSearch());
/** Closed, the search is cleared: a hidden filter would leave the list short for no visible reason. */
function closeSearch() {
  if ($("#q").value) {
    $("#q").value = "";
    $("#q").dispatchEvent(new Event("input"));
  }
  setSearchOpen(false);
}
$("#q").addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  e.stopPropagation();
  closeSearch();
});
$("#q").addEventListener("blur", () => !$("#q").value && setSearchOpen(false));
// [group, label key, keys shown, keys accepted outside a terminal, keys accepted in a terminal, action]
const SHORTCUTS = [
  ["sc.g_conv", "sc.new", "Ctrl+N", ["ctrl+n"], ["ctrl+shift+n"], () => openWizard()],
  ["sc.g_conv", "sc.quick_new", "Ctrl+Alt+N", ["ctrl+alt+n"], ["ctrl+alt+n"], () => quickCreate()],
  ["sc.g_conv", "sc.palette", "Ctrl+P", ["ctrl+p"], ["ctrl+shift+p"], () => openPalette()],
  [
    "sc.g_conv",
    "sc.search",
    "Ctrl+K · Ctrl+Shift+F",
    ["ctrl+k", "ctrl+shift+f"],
    ["ctrl+shift+k", "ctrl+shift+f"],
    focusSearch,
  ],
  ["sc.g_conv", "sc.next", "Ctrl+PageDown", ["ctrl+pagedown"], ["ctrl+pagedown"], () => moveInList(1)],
  ["sc.g_conv", "sc.prev", "Ctrl+PageUp", ["ctrl+pageup"], ["ctrl+pageup"], () => moveInList(-1)],
  ["sc.g_conv", "sc.cycle", "Ctrl+Tab · Ctrl+Shift+Tab", ["ctrl+tab"], ["ctrl+tab"], () => cycleOpen(1)],
  ["sc.g_conv", null, null, ["ctrl+shift+tab"], ["ctrl+shift+tab"], () => cycleOpen(-1)],
  ["sc.g_conv", "sc.reopen", "Ctrl+Shift+T", ["ctrl+shift+t"], ["ctrl+shift+t"], reopenClosed],
  [
    "sc.g_conv",
    "sc.close_tab",
    "Ctrl+W",
    ["ctrl+w"],
    ["ctrl+w"],
    () => (wizVisible() ? state.terms.size > 0 && closeWizard() : closeTabKey(state.current.key)),
  ],
  // The last item: once per press, so that a key held down does not answer the next requests too.
  ["sc.g_open", "sc.allow", "Ctrl+Shift+A", ["ctrl+shift+a"], ["ctrl+shift+a"], () => answerAsk("allow"), true],
  ["sc.g_open", "sc.deny", "Ctrl+Shift+X", ["ctrl+shift+x"], ["ctrl+shift+x"], () => answerAsk("deny"), true],
  ["sc.g_open", "sc.drive_sync", "Ctrl+Shift+D", ["ctrl+shift+d"], ["ctrl+shift+d"], syncDriveByKey, true],
  ["sc.g_open", "sc.rename", "F2", ["f2"], ["f2"], () => currentSession() && startHeaderRename()],
  ["sc.g_open", "sc.restart", "Ctrl+Shift+R", ["ctrl+shift+r"], ["ctrl+shift+r"], () => state.current && relaunch()],
  [
    "sc.g_open",
    "sc.export",
    "Ctrl+Shift+S",
    ["ctrl+shift+s"],
    ["ctrl+shift+s"],
    () => currentSession() && exportSession(currentSession()),
  ],
  [
    "sc.g_open",
    "sc.folders",
    "Ctrl+Shift+O",
    ["ctrl+shift+o"],
    ["ctrl+shift+o"],
    () => currentSession() && openDirsPop(),
  ],
  [
    "sc.g_open",
    "sc.git",
    "Ctrl+Shift+G",
    ["ctrl+shift+g"],
    ["ctrl+shift+g"],
    () => (dockOpen() || !$("#gitBtn").disabled) && $("#gitBtn").click(),
  ],
  ["sc.g_open", "sc.editor", "Ctrl+Alt+E", ["ctrl+alt+e"], ["ctrl+alt+e"], () => openInEditor(curCwd())],
  ["sc.g_open", "sc.terminal", "Ctrl+Alt+T", ["ctrl+alt+t"], ["ctrl+alt+t"], () => openTerminalIn(termDir())],
  [
    "sc.g_open",
    "sc.push",
    "Ctrl+Alt+P",
    ["ctrl+alt+p"],
    ["ctrl+alt+p"],
    () => !$("#quickPush").disabled && quickPush(),
  ],
  ["sc.g_view", "sc.panel", "Ctrl+J", ["ctrl+j"], ["ctrl+shift+j"], toggleBp],
  ["sc.g_view", "sc.sidebar", "Ctrl+B", ["ctrl+b"], ["ctrl+shift+b"], toggleSidebar],
  ["sc.g_view", "sc.space", "Ctrl+1 · Ctrl+2 · Ctrl+3", ["ctrl+1"], ["ctrl+1"], () => switchSpace(0)],
  ...[1, 2, 3, 4, 5, 6, 7, 8].map((n) => [
    "sc.g_view",
    null,
    null,
    [`ctrl+${n + 1}`],
    [`ctrl+${n + 1}`],
    () => switchSpace(n),
  ]),
  ["sc.g_view", "sc.zoom_in", "Ctrl+=", ["ctrl+=", "ctrl++"], ["ctrl+=", "ctrl++"], () => zoomTerminal(1)],
  ["sc.g_view", "sc.zoom_out", "Ctrl+-", ["ctrl+-"], ["ctrl+-"], () => zoomTerminal(-1)],
  ["sc.g_view", "sc.zoom_reset", "Ctrl+0", ["ctrl+0"], ["ctrl+0"], () => zoomTerminal(0)],
  ["sc.g_app", "sc.settings", "Ctrl+,", ["ctrl+,"], ["ctrl+,"], () => openTab("ui")],
  ["sc.g_app", "sc.help", "F1 · Ctrl+/", ["f1", "ctrl+/"], ["f1", "ctrl+/"], () => openTab("keys")],
  ["sc.g_app", "sc.close", "Esc", [], [], null],
  ["sc.g_app", "sc.chat_mode", "Shift+Tab", [], [], null],
];
/** "ctrl+shift+n" for a key event. On macOS "ctrl" is Cmd, except for Ctrl+Tab and Ctrl+PageUp/Down
 * (see IS_MAC): Ctrl+W, Ctrl+N... reach the terminal. */
function comboOf(e) {
  const raw = e.key === "ISO_Left_Tab" ? "Tab" : e.key;
  const k = raw.length === 1 ? raw.toLowerCase() : raw.toLowerCase().replace("arrow", "");
  const ctrl = IS_MAC ? e.metaKey || (e.ctrlKey && /^(tab|pageup|pagedown)$/.test(k)) : e.ctrlKey || e.metaKey;
  return [
    ctrl && "ctrl",
    e.shiftKey && raw.length > 1 && "shift",
    e.shiftKey && /^[a-z]$/.test(k) && "shift",
    e.altKey && "alt",
    k,
  ]
    .filter(Boolean)
    .join("+");
}
/** Outside a terminal, its own keys work too (Ctrl+Shift+P as well as Ctrl+P): whichever has
 * the focus, the keys learned in the terminal keep working. */
function shortcutFor(e, inTerminal) {
  const combo = comboOf(e);
  const own = SHORTCUTS.find((sc) => customKey(sc) === combo);
  if (own) return own;
  const find = (i) => SHORTCUTS.find((sc) => sc[5] && !customKey(sc) && sc[i].includes(combo));
  return inTerminal ? find(4) : find(3) || find(4);
}
/** The keys the user chose for a shortcut in Settings ("ctrl+shift+n"), in place of its own, or "". */
const customKey = (sc) => (sc[1] && sc[5] && state.prefs.keys?.[sc[1]]) || "";
/** Every key a shortcut answers to, in a terminal or not. */
const shortcutKeys = (sc) => (customKey(sc) ? [customKey(sc)] : [...sc[3], ...sc[4]]);
/** The keys a shortcut is shown with ("Ctrl+N · Ctrl+K"), the chosen ones if any. */
const shortcutText = (sc) => (customKey(sc) ? comboText(customKey(sc)) : sc[2]);
const keysOfShortcut = (label) => shortcutText(SHORTCUTS.find((sc) => sc[1] === label));
/** A menu's hint ("Ctrl+N") as the user remapped it, if they did. */
function menuHint(hint) {
  const sc = SHORTCUTS.find((x) => x[2] === hint && customKey(x));
  return sc ? shortcutText(sc) : hint;
}
const KEY_NAMES = { ctrl: "Ctrl", shift: "Shift", alt: "Alt", " ": "Space", pageup: "PageUp", pagedown: "PageDown" };
/** "ctrl+shift+n" written as the texts write a shortcut: "Ctrl+Shift+N". */
function comboText(combo) {
  const parts = [];
  let rest = combo;
  for (const mod of ["ctrl", "shift", "alt"]) {
    if (rest.length > mod.length + 1 && rest.startsWith(`${mod}+`)) {
      parts.push(KEY_NAMES[mod]);
      rest = rest.slice(mod.length + 1);
    }
  }
  parts.push(KEY_NAMES[rest] || (rest.length === 1 ? rest.toUpperCase() : rest[0].toUpperCase() + rest.slice(1)));
  return parts.join("+");
}
/** The cursor back where the user was: the bottom panel's terminal, else the open conversation. */
function focusLastTerm() {
  const t = bpInUse() || state.terms.get(state.current?.key);
  if (t) focusKeepScroll(t.term);
}
/** Back to the open conversation's terminal when the focus is nowhere (a palette, a menu or a
 * dialog just closed): typing and the terminal's shortcuts reach it again without a click. */
function refocusTerm() {
  requestAnimationFrame(() => {
    const a = document.activeElement;
    if ((a && a !== document.body) || !$("#palette").hidden || $$(".overlay").some((o) => !o.hidden)) return;
    focusLastTerm();
  });
}
/** Back in the window: the cursor goes to the open conversation, wherever a click had left it (a row,
 * a tab, a button), but never out of a field, a menu or a dialog, nor over a selected text. */
function focusOnReturn() {
  let pressed = false;
  const press = () => (pressed = true);
  // The click that brought the window back decides by itself.
  window.addEventListener("pointerdown", press, { capture: true, once: true });
  setTimeout(() => {
    window.removeEventListener("pointerdown", press, true);
    const a = document.activeElement;
    if (pressed || wizVisible() || !getSelection().isCollapsed || overlayOpen()) return;
    if (a?.closest("input, textarea, select, [contenteditable], .menu, .overlay, [tabindex='-1']")) return;
    focusLastTerm();
  }, 100);
}
/** For xterm's attachCustomKeyEventHandler: false keeps an app shortcut from reaching the shell. */
const terminalKeyFilter = (e) => !(e.type === "keydown" && shortcutFor(e, true));

// No link is followed in place: it would replace Odesk's own page by one that could pass for it. Capture:
// before any handler, and whatever the link (one of an answer, of a preview, drawn in an SVG) or the button
// (the middle one fires no click). A link nobody opens (an answer's and the page's own have their handler)
// goes to the browser, but for one being edited.
const XLINK = "http://www.w3.org/1999/xlink";
function keepLinkOut(e) {
  const a = e.target.closest?.("a, area");
  const href = a && (a.getAttribute("href") ?? a.getAttributeNS(XLINK, "href"));
  if (href == null) return;
  e.preventDefault();
  const handled = e.type === "click" && (a.onclick || a.closest(".cv-text"));
  if (!handled && !a.isContentEditable && /^https?:\/\//i.test(href)) void openUrl(href).catch(() => {});
}
document.addEventListener("click", keepLinkOut, true);
document.addEventListener("auxclick", (e) => e.button === 1 && keepLinkOut(e), true);
document.addEventListener("contextmenu", (e) => {
  if (!e.target.closest("input, textarea, [contenteditable], .xterm, .toastui-editor-defaultUI, pre"))
    e.preventDefault();
});
// macOS takes an Escape the page leaves to the window, and the window then leaves full screen:
// the app's Escape (a dialog, a menu, stopping an answer) is never that. Capture: before any
// handler of the page stops it on its way.
window.addEventListener("keydown", (e) => IS_MAC && e.key === "Escape" && e.preventDefault(), true);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (askDone) return askDone(false);
    if ($(".modal.settings").classList.contains("full")) return $("[data-fullscreen]").click();
    // Only the topmost overlay: one opened from another goes back to it.
    const open = $$(".overlay").filter((o) => !o.hidden);
    const hadOverlay = open.length > 0;
    if (hadOverlay) closeOverlay(open.at(-1));
    closeSetup();
    $("#dirsPop").hidden = true;
    if (!hadOverlay && wiz.active && state.terms.size > 0) closeWizard();
    if (hooksState.open) {
      hooksState.open = false;
      renderHooksDrawer();
      renderHooksPill();
    }
    if (servicesState.open) {
      servicesState.open = false;
      renderServicesDrawer();
      renderServicesPill();
    }
    closeRunning();
    if ($("#gitPanel").classList.contains("diff-max") && !e.target.closest?.(".xterm")) {
      $("#gitPanel").classList.remove("diff-max");
      applyGitWidth();
    }
    closeMenus();
    refocusTerm();
    return;
  }
  const inTerminal = !!e.target.closest?.(".xterm");
  const inField = !inTerminal && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) && !e.ctrlKey && !e.metaKey;
  const sc = !inField && shortcutFor(e, inTerminal);
  if (!sc) return;
  e.preventDefault();
  if (!(e.repeat && sc[6])) sc[5]();
});

function renderShortcuts() {
  const groups = new Map();
  for (const sc of SHORTCUTS) {
    if (!sc[1]) continue;
    if (!groups.has(sc[0])) groups.set(sc[0], []);
    groups.get(sc[0]).push(sc);
  }
  const box = $("#keysList");
  const section = (g) => {
    const sec = el("section", "keys-sec");
    sec.append(el("h4", "", T(g)), ...groups.get(g).map(shortcutRow));
    return sec;
  };
  // Two columns of about the same height.
  const columns = [
    ["sc.g_conv", "sc.g_view"],
    ["sc.g_open", "sc.g_app"],
  ];
  box.replaceChildren(
    ...columns.map((names) => {
      const col = el("div", "keys-col");
      col.append(...names.map(section));
      return col;
    }),
  );
  if (Object.keys(state.prefs.keys || {}).length) {
    const reset = el("button", "btn sm keys-reset-all", T("sc.reset_all"));
    reset.type = "button";
    reset.onclick = () => setCustomKey(null);
    box.append(reset);
  }
}
/** A shortcut of the list: its keys, and the buttons to choose others (not for Esc or Shift+Tab). */
function shortcutRow(sc) {
  const row = el("div", "keys-row");
  const kb = el("span", "keys-k");
  if (keysRec?.label === sc[1]) {
    kb.append(el("span", keysRec.error ? "keys-msg err" : "keys-msg", keysRec.error || T("sc.press")));
  } else shortcutKbds(kb, shortcutText(sc));
  if (sc[5]) kb.append(...shortcutButtons(sc));
  row.classList.toggle("custom", !!customKey(sc));
  row.append(el("span", "", T(sc[1])), kb);
  return row;
}
function shortcutKbds(kb, keys) {
  keys.split(" · ").forEach((combo, i) => {
    if (i) kb.append(el("span", "keys-or", T("sc.or")));
    // A Mac writes the modifiers as symbols, glued to the key (⇧⌘N).
    if (IS_MAC) return kb.append(el("kbd", "", keyLabel(combo)));
    combo.split("+").forEach((part, j) => {
      if (j) kb.append("+");
      kb.append(el("kbd", "", part));
    });
  });
}
function shortcutButtons(sc) {
  const recording = keysRec?.label === sc[1];
  const change = recording ? el("button", "btn sm", T("sc.cancel")) : el("button", "icon-btn xs keys-edit");
  change.type = "button";
  if (!recording) {
    change.append(icon("pencil"));
    change.title = T("sc.change");
    change.setAttribute("aria-label", `${T("sc.change")}: ${T(sc[1])}`);
  }
  change.onclick = () => {
    keysRec = recording ? null : { label: sc[1], error: "" };
    renderShortcuts();
  };
  if (!customKey(sc) || recording) return [change];
  const reset = el("button", "btn sm", T("sc.reset"));
  reset.type = "button";
  reset.title = T("sc.reset_tip", { keys: keyLabel(sc[2]) });
  reset.onclick = () => setCustomKey(sc[1], null);
  return [change, reset];
}
/** Saves the keys chosen for a shortcut (none: its own again); no label resets them all. */
function setCustomKey(label, combo) {
  const keys = label ? { ...state.prefs.keys } : {};
  if (label && combo) keys[label] = combo;
  else if (label) delete keys[label];
  state.prefs.keys = keys;
  keysRec = null;
  savePrefs();
  renderShortcuts();
  askKeysSoon();
}
// The shortcut waiting for its new keys, in Settings: the next keys pressed are taken for it.
let keysRec = null;
/** Why these keys cannot be a shortcut, or "": a key alone would be lost to typing. */
function comboProblem(combo, label) {
  if (!/^(ctrl|alt)\+/.test(combo) && !/^(shift\+)?f\d+$/.test(combo))
    return T("sc.need_mod", { mods: IS_MAC ? "⌘ / ⌥" : "Ctrl / Alt" });
  const owner = SHORTCUTS.findIndex((sc) => sc[1] !== label && sc[5] && shortcutKeys(sc).includes(combo));
  if (owner < 0) return "";
  // A row without a label is the hidden half of the one above it (Ctrl+Shift+Tab, Ctrl+3…).
  const name = SHORTCUTS.slice(0, owner + 1).findLast((sc) => sc[1])[1];
  return T("sc.taken", { name: T(name) });
}
window.addEventListener(
  "keydown",
  (e) => {
    if (!keysRec) return;
    // Settings closed or another tab open: the keys go where they would have gone.
    if (!$("#keysList").offsetParent) {
      keysRec = null;
      return;
    }
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.key === "Escape") {
      keysRec = null;
      return renderShortcuts();
    }
    if (/^(Control|Shift|Alt|AltGraph|Meta|OS|CapsLock|Dead)$/.test(e.key)) return;
    const combo = comboOf(e);
    const error = comboProblem(combo, keysRec.label);
    if (!error) return setCustomKey(keysRec.label, combo);
    keysRec.error = error;
    renderShortcuts();
  },
  true,
);

// ------------------------------------------------------------------ system check
async function runCheck() {
  $("#sysList").replaceChildren(el("div", "loading", T("sys.running")));
  $("#sbCheck").textContent = T("sb.checking");
  $("#sbCheck").className = "sb";
  try {
    state.check = await invoke("check_system");
  } catch (e) {
    $("#sysList").innerHTML = "";
    $("#sysList").append(el("div", "loading", T("sys.failed", { err: e })));
    $("#sbCheck").textContent = T("sb.check_failed");
    return;
  }
  renderCheck(state.check);
  updateCheckBadges();
}
function renderCheck(c) {
  if (!c) return false;
  const os = c.os;
  $("#sysOs").textContent =
    `${os.name || os.id || os.family}${os.pkg_manager ? T("sys.pkg", { pm: os.pkg_manager }) : T("sys.no_pkg")}`;
  const box = $("#sysList");
  box.innerHTML = "";
  const cats = new Map();
  for (const ch of c.checks) {
    if (!cats.has(ch.category)) cats.set(ch.category, []);
    cats.get(ch.category).push(ch);
  }
  for (const [cat, list] of cats) {
    const sec = el("section", "chk-sec");
    const bad = list.filter((x) => !x.ok).length;
    const h = el("h4");
    h.append(el("span", "", T(`cat.${cat}`, {}, cat)), el("span", "", bad ? T("sys.to_fix", { n: bad }) : T("sys.ok")));
    sec.append(h);
    for (const ch of list) {
      const row = el("div", `chk ${ch.ok ? "ok" : "ko"}`);
      const label = T(`check.${ch.id}`);
      row.append(el("span", "st", ch.ok ? "✓" : "✗"), el("span", "", label));
      if (!ch.ok && ch.fix) {
        const b = el("button", "btn sm fx", T("sys.fix"));
        b.title = ch.fix;
        b.onclick = () => fix(T("sys.fix_title", { label }), ch.fix);
        row.append(b);
      } else {
        row.append(el("span", "fx"));
      }
      const d = el("span", "d", ch.detail || "");
      d.title = ch.fix ? `${ch.detail}\n\n${T("sys.fix_cmd", { cmd: ch.fix })}` : ch.detail;
      row.append(d);
      sec.append(row);
    }
    box.append(sec);
  }
  $("#sysFixAll").hidden = !c.fix_all;
  $("#sysFixAll").title = c.fix_all || "";
  return true;
}
function fix(title, command) {
  $("#overlay").hidden = true;
  runTask(title, command, () => toast(T("sys.done")));
}
function updateCheckBadges() {
  const c = state.check;
  if (!c) return;
  const bad = c.checks.filter((x) => !x.ok).length;
  const sb = $("#sbCheck");
  sb.textContent = bad ? tn("sb.check_bad", bad) : T("sb.check_ok");
  sb.className = `sb ${bad ? "bad" : "ok"}`;
  const badge = $("#navCheck");
  badge.hidden = false;
  badge.textContent = bad || "✓";
  badge.className = `badge${bad ? "" : " ok"}`;
}
$("#sysRun").onclick = runCheck;
$("#sysFixAll").onclick = () => state.check?.fix_all && fix(T("sys.fix_all_title"), state.check.fix_all);

// ------------------------------------------------------------------ diagnostic
let debugText = "";
async function loadDebug() {
  const box = $("#dbgSections");
  box.replaceChildren(el("div", "loading", T("dbg.loading")));
  try {
    const info = await invoke("debug_info");
    debugText = info.text;
    box.innerHTML = "";
    for (const s of info.sections) {
      const sec = el("section");
      sec.append(el("h4", "", T(`dbg.sec.${s.title}`, {}, s.title)), el("pre", "", s.lines.join("\n")));
      box.append(sec);
    }
  } catch (e) {
    box.innerHTML = "";
    box.append(el("div", "loading", T("dbg.failed", { err: e })));
  }
}
$("#dbgRefresh").onclick = loadDebug;
$("#dbgCopy").onclick = async () => {
  if (!debugText) await loadDebug();
  try {
    await navigator.clipboard.writeText(debugText);
    toast(T("dbg.copied"));
  } catch {
    toast(T("copy.failed"), true);
  }
};

// ------------------------------------------------------------------ update banner
// odev and Claude Code cannot update themselves inside the sandbox, and Odesk's own package is
// upgraded by the system: say when one has a new version, at start, every hour, and when asked in What's new. "Later" hides the banner until a newer version comes out.
async function checkUpdates(force = false) {
  const st = await invoke("update_status", { force }).catch(() => null);
  if (!st) return;
  lastUpdates = st;
  showUpdates(st);
}
const updateText = (items) =>
  T("upd.banner", {
    items: items
      .map((u) => T("upd.banner_item", { name: u.name, latest: u.latest || "", current: u.current || "?" }))
      .join(" · "),
  });
/** What's new → Check for updates: ask now, and answer there, a version put off with "Later" included. */
async function checkUpdatesNow() {
  const btn = $("#updCheck");
  if (btn.disabled) return;
  const out = $("#updCheckOut");
  btn.disabled = true;
  out.replaceChildren(T("upd.checking"));
  const st = await invoke("update_status", { force: true }).catch(() => null);
  btn.disabled = false;
  if (st) {
    lastUpdates = st;
    showUpdates(st);
  }
  const items = UPDATE_TOOLS.filter(([k]) => st?.[k]?.update_available).map(([k, name]) => ({ k, name, ...st[k] }));
  const restart = st?.odesk?.restart;
  const lines = [];
  if (restart) lines.push(T("upd.installed", { version: restart }));
  else if (!st?.odesk?.latest) lines.push(T("upd.check_failed"));
  else if (!st.odesk.update_available) lines.push(T("upd.odesk_latest", { version: st.odesk.current }));
  if (items.length) lines.push(updateText(items));
  out.replaceChildren(...lines.map((line) => el("div", "", line)));
  if (restart) out.append(restartBtn());
  if (!items.length) return;
  const now = el("button", "btn sm primary", T("upd.now"));
  now.onclick = () => {
    $("#overlay").hidden = true;
    $("#updBanner").hidden = true;
    runUpdateKeys(items.map((u) => u.k));
  };
  out.append(now);
}
$("#updCheck").onclick = checkUpdatesNow;
async function openUpdateCheck() {
  await openTab("news");
  checkUpdatesNow();
}
function restartBtn() {
  const btn = el("button", "btn sm primary", T("upd.restart"));
  btn.onclick = restartOdesk;
  return btn;
}
/** The installed version whose restart was put off with "Later": asked again at no other time. */
let restartPutOff = "";
/** What the update menu offers for Odesk: its new version, or the restart that puts it to use. */
function showOdeskEntry(btn, u) {
  btn.hidden = !u?.update_available && !u?.restart;
  btn.querySelector("small").textContent = T(u?.restart ? "upd.odesk_restart_sub" : "upd.odesk_sub");
}
function showUpdates(st) {
  const items = [];
  const restart = st.odesk?.restart !== restartPutOff && st.odesk?.restart;
  for (const [k, name] of UPDATE_TOOLS) {
    const u = st[k];
    const btn = $(`#updMenu [data-upd="${k}"]`);
    if (btn && (k === "copilot" || k === "agy")) btn.hidden = !u?.current;
    if (btn && k === "odesk") showOdeskEntry(btn, u);
    if (u?.update_available && state.prefs.skipUpdate?.[k] !== u.latest) items.push({ k, name, ...u });
  }
  const bar = $("#updBanner");
  const shown = !!(items.length || restart);
  bar.hidden = !shown;
  // The Update menu shows only when something can be updated and the banner does not already say so:
  // after "Later" it stays the way to update.
  $("#updWrap").hidden = shown || !Object.values(st).some((u) => u?.update_available || u?.restart);
  if (!shown) return;
  const now = el("button", "btn sm primary", T("upd.now"));
  now.onclick = () => {
    bar.hidden = true;
    runUpdateKeys(items.map((u) => u.k));
  };
  const later = el("button", "btn sm", T("upd.later"));
  later.onclick = () => {
    if (restart) restartPutOff = restart;
    state.prefs.skipUpdate = {
      ...(state.prefs.skipUpdate || {}),
      ...Object.fromEntries(items.map((u) => [u.k, u.latest])),
    };
    savePrefs();
    bar.hidden = true;
    $("#updWrap").hidden = false;
  };
  const texts = [restart && T("upd.installed", { version: restart }), items.length && updateText(items)];
  bar.replaceChildren(
    el("span", "upd-ic", "⬆"),
    el("span", "upd-txt", texts.filter(Boolean).join(" ")),
    ...(restart ? [restartBtn()] : []),
    ...(items.length ? [now] : []),
    later,
  );
}

// ------------------------------------------------------------------ folders of a project
// Right-click on a folder → Project folders: other folders every conversation working there
// (or under it) can open, kept in the preferences (they are this machine's paths). A new
// conversation starts with them ticked in the wizard; a saved one gets them at each start.
function projectDirsFor(cwd) {
  if (!cwd) return [];
  const out = [...(profileForCwd(cwd)?.dirs || [])].filter((d) => d !== cwd);
  for (const [project, dirs] of Object.entries(state.prefs.projectDirs || {}))
    if (cwd === project || cwd.startsWith(`${project}/`))
      for (const d of dirs) if (!out.includes(d) && d !== cwd) out.push(d);
  return out;
}
/** Change the wizard's working folder: the old project's folders go, the new one's come. */
function setWizCwd(d, cwd) {
  const old = projectDirsFor(d.cwd);
  d.dirs = d.dirs.filter((x) => !old.includes(x));
  d.cwd = cwd;
  for (const x of projectDirsFor(cwd)) if (!d.dirs.includes(x)) d.dirs.push(x);
  const agent = agentFor(cwd);
  if (agent && usableAgents().includes(agent)) d.cli = agent;
  d.yolo = yoloFor(cwd);
  if (wiz.active && wiz.draft === d) {
    applyBrand();
    renderProfileBadge();
    renderTabs();
  }
}
// Right-click on a folder → Folder settings: a section at a time, all saved together by the
// dialog's Save.
const pdirs = { folder: "", dirs: [] };
/** Show one section of the dialog; the first one offered when `name` is not. */
function showProjSection(name) {
  const tabs = $$("#projModal [data-proj]").filter((b) => !b.hidden);
  const on = tabs.find((b) => b.dataset.proj === name) || tabs[0];
  for (const b of $$("#projModal [data-proj]")) b.setAttribute("aria-selected", b === on);
  for (const p of $$("#projModal .proj-pane")) p.hidden = p.dataset.pane !== on.dataset.proj;
  $("#projModal .proj-panes").scrollTop = 0;
}
for (const b of $$("#projModal [data-proj]")) b.onclick = () => showProjSection(b.dataset.proj);
/** How many folders or tools a section holds, next to its name. */
function projCount(name, n) {
  const tab = $(`#projTab-${name}`);
  tab.querySelector(".proj-n")?.remove();
  if (n) tab.append(el("span", "proj-n", String(n)));
}
/** What the folder gets from elsewhere, greyed, with where it comes from: [name, origin, full path]. */
function renderInherited(ul, items) {
  ul.hidden = !items.length;
  ul.replaceChildren(
    ...items.map(([name, origin, title]) => {
      const li = el("li");
      li.title = title;
      li.append(el("span", "", name), el("em", "", origin));
      return li;
    }),
  );
}
const fromFolder = (dir) => T("proj.from_folder", { path: shortPath(dir) });
/** The other folders `folder` gets from its space and from the folders above it: [path, origin]. */
function inheritedDirs(folder) {
  const space = profileForCwd(folder);
  const out = new Map((space?.dirs || []).map((d) => [d, T("proj.from_space", { name: space.name })]));
  for (const [parent, dirs] of Object.entries(state.prefs.projectDirs || {}))
    if (folder.startsWith(`${parent}/`)) for (const d of dirs) if (!out.has(d)) out.set(d, fromFolder(parent));
  return [...out].filter(([d]) => d !== folder);
}
async function openProjectSettings(folder, section = "mcp") {
  if (!(await loadMcp(folder))) return;
  await loadAiOptions();
  pdirs.folder = folder;
  pdirs.dirs = [...((state.prefs.projectDirs || {})[folder] || [])];
  $("#projSub").textContent = shortPath(folder);
  const pin = () => $("#projPin").replaceChildren(pinFolderButton(folder, pin));
  pin();
  $("#mcpError").hidden = true;
  pdirs.agent = (state.prefs.projectAgent || {})[folder] || "";
  renderProjectAgent();
  renderProjectDirs();
  renderMcp();
  pdirs.yolo = (state.prefs.projectYolo || {})[folder];
  // Set in the space; shown here only to change a choice this folder already has.
  pdirs.yoloOwn = pdirs.yolo != null;
  renderProjectYolo();
  showProjSection(section);
  $("#projModal").hidden = false;
  loadFolders(() => pdirs.folder === folder && renderProjectDirs());
}
// Yolo by default: only offered once the command line authorized yolo. A folder can also say
// no where its space says yes.
function renderProjectYolo() {
  const shown = state.yoloOk && pdirs.yoloOwn;
  $("#pyoloSec").hidden = !shown;
  if (!shown) return;
  $("#projTab-ai").hidden = false;
  const inherited = yoloFor(pdirs.folder, pdirs.folder);
  const choices = [
    [undefined, T(inherited ? "pyolo.inherit_on" : "pyolo.inherit_off")],
    [true, T("pyolo.on")],
    [false, T("pyolo.off")],
  ];
  $("#pyoloPick").replaceChildren(
    ...choices.map(([v, label]) => {
      const b = el("button", "", label);
      b.role = "radio";
      b.setAttribute("aria-checked", pdirs.yolo === v || (v === undefined && pdirs.yolo == null));
      b.onclick = () => {
        pdirs.yolo = v;
        renderProjectYolo();
      };
      return b;
    }),
  );
}
function saveProjectYolo() {
  if (!state.yoloOk) return; // what the command line has not authorized stays as it was
  const all = { ...(state.prefs.projectYolo || {}) };
  if (pdirs.yolo == null) delete all[pdirs.folder];
  else all[pdirs.folder] = pdirs.yolo;
  state.prefs.projectYolo = all;
}
function saveProjectDirs() {
  const all = { ...(state.prefs.projectDirs || {}) };
  if (pdirs.dirs.length) all[pdirs.folder] = [...pdirs.dirs];
  else delete all[pdirs.folder];
  state.prefs.projectDirs = all;
  saveProjectConfig();
}
function renderProjectDirs() {
  const rerender = () => renderProjectDirs();
  renderDirList($("#pdirsList"), pdirs.dirs, rerender);
  const inherited = inheritedDirs(pdirs.folder).filter(([d]) => !pdirs.dirs.includes(d));
  renderInherited(
    $("#pdirsInherited"),
    inherited.map(([d, origin]) => [shortPath(d), origin, d]),
  );
  const chips = $("#pdirsRecent");
  chips.replaceChildren(
    ...recentFolders(6)
      .filter((f) => f !== pdirs.folder && !pdirs.dirs.includes(f) && !inherited.some(([d]) => d === f))
      .map((f) => {
        const c = el("button", "chip", `+ ${baseName(f)}`);
        c.title = f;
        c.onclick = async () => (await addDir(pdirs.dirs, f)) && rerender();
        return c;
      }),
  );
  renderDirRisks($("#pdirsRisk"), pdirs.dirs);
  projCount("dirs", pdirs.dirs.length + inherited.length);
}
function renderProjectAgent() {
  const on = usableAgents();
  // A project AI no longer installed or ticked still shows, to be changed.
  const shown = pdirs.agent && !on.includes(pdirs.agent) ? [...on, pdirs.agent] : on;
  const inherited = agentFor(pdirs.folder, pdirs.folder);
  const choices = [
    ["", inherited ? T("pagent.inherit_from", { name: AGENT_LABEL[inherited] }) : T("pagent.inherit")],
  ].concat(shown.map((a) => [a, AGENT_LABEL[a] || a]));
  $("#pagentPick").replaceChildren(
    ...choices.map(([a, label]) => {
      const b = el("button");
      b.role = "radio";
      b.setAttribute("aria-checked", a === pdirs.agent);
      if (a) {
        const ic = svgIcon(a);
        ic.classList.add(`a-${a}`);
        b.append(ic);
      }
      b.append(label);
      b.onclick = () => {
        pdirs.agent = a;
        renderProjectAgent();
        renderProjectYolo();
      };
      return b;
    }),
  );
  $("#projTab-ai").hidden = shown.length < 2 && !pdirs.agent;
}
function saveProjectAgent() {
  const all = { ...(state.prefs.projectAgent || {}) };
  if (pdirs.agent) all[pdirs.folder] = pdirs.agent;
  else delete all[pdirs.folder];
  state.prefs.projectAgent = all;
}
$("#pdirsAdd").onclick = async () => {
  if (await addDirs(pdirs.dirs, await pickDirs())) renderProjectDirs();
};

// ------------------------------------------------------------------ MCP servers of a folder
// The folder's servers in odev's ai-mcp.json: a remote URL (with its headers) or a local command
// (with its variables), and what each may do: `access`, applied by odev (its common/mcp_proxy.py).
// Fields the editor does not know are kept as they were.
const mcp = { dir: "", config: null, rows: [], inherited: [] };
/** "a b 'c d'" → ["a", "b", "c d"]: quotes group, nothing else is interpreted. */
function splitArgs(line) {
  const out = [];
  for (const m of line.matchAll(/"((?:\\.|[^"])*)"|'([^']*)'|(\S+)/g)) out.push(m[1] ?? m[2] ?? m[3]);
  return out;
}
const joinArgs = (args) =>
  args.map((a) => (/^[\w@%+=:,./~-]+$/.test(a) ? a : `'${a.replace(/'/g, "'\\''")}'`)).join(" ");
const kvText = (obj, sep) =>
  Object.entries(obj || {})
    .map(([k, v]) => `${k}${sep}${v}`)
    .join("\n");
function kvParse(text, sep) {
  const out = {};
  for (const line of text.split("\n")) {
    const i = line.indexOf(sep);
    if (i > 0) out[line.slice(0, i).trim()] = line.slice(i + sep.length).trim();
  }
  return out;
}
/** Read the folder's servers into the dialog's rows; false (and said) when it cannot be. */
async function loadMcp(dir) {
  try {
    mcp.config = await invoke("read_project_mcp", { dir });
    mcp.inherited = await invoke("inherited_mcp", { dir });
  } catch (e) {
    toastError(e);
    return false;
  }
  mcp.dir = dir;
  mcp.rows = Object.entries(mcp.config.mcpServers || {}).map(([name, s]) => ({
    name,
    remote: !!s.url || s.type === "http" || s.type === "sse",
    line: s.command ? joinArgs([s.command, ...(s.args || [])]) : "",
    url: s.url || "",
    kv: s.url ? kvText(s.headers, ": ") : kvText(s.env, "="),
    access: s.access, // none in a server older than this choice: it may do everything
    rest: s,
  }));
  return true;
}
/** Two or more choices side by side, `current` ticked. */
function mcpSeg(choices, current, label, pick) {
  const seg = el("div", "seg");
  seg.role = "radiogroup";
  if (label) seg.setAttribute("aria-label", label);
  for (const [value, key] of choices) {
    const b = el("button", "", T(key));
    b.role = "radio";
    b.setAttribute("aria-checked", current === value);
    b.onclick = () => value !== current && pick(value);
    seg.append(b);
  }
  return seg;
}
/** What the chosen access means for this server: a warning as soon as it is not read only. */
function mcpAccessNote(r) {
  if (r.access !== "read") return el("p", "risk-line", `⚠ ${T(r.access ? "mcp.write_warn" : "mcp.old_warn")}`);
  if (!state.aiOptions?.mcp_access) return el("p", "risk-line", `⚠ ${T("mcp.not_applied")}`);
  if (r.remote && r.rest.type === "sse") return el("p", "risk-line", `⚠ ${T("mcp.sse_warn")}`);
  return el("p", "hint", T(r.remote ? "mcp.read_hint" : "mcp.read_hint_local"));
}
/** Read only, or read and change: the second is asked about first. */
function mcpAccess(r) {
  const row = el("div", "mcp-access");
  const choices = [
    ["read", "mcp.read"],
    ["write", "mcp.write"],
  ];
  const seg = mcpSeg(choices, r.access || "write", T("mcp.access"), async (access) => {
    const text = T("mcp.write_confirm", { name: r.name.trim() || T("mcp.this_one") });
    if (access === "write" && !(await confirmAction(text, T("mcp.write_ok")))) return;
    r.access = access;
    renderMcp();
  });
  row.append(el("span", "lbl", T("mcp.access")), seg);
  const note = mcpAccessNote(r);
  if (r.access === "read" && !state.prefs.mcpDodged) mcpDodge(seg.lastChild, note);
  return [row, note];
}
/** The first time, "Read and change" steps aside from the pointer and says what it gives: enough
 * to be read once. It then comes back, and works as any button (at once from the keyboard). */
function mcpDodge(button, note) {
  button.addEventListener(
    "pointerenter",
    () => {
      state.prefs.mcpDodged = true;
      savePrefs();
      button.classList.add("dodge");
      note.className = "risk-line";
      note.textContent = `😅 ${T("mcp.dodge")}`;
      setTimeout(() => button.classList.remove("dodge"), 1600);
    },
    { once: true },
  );
}
/** The tools of the folders above, but those this folder has its own of (same name). */
function renderInheritedMcp() {
  const own = new Set(mcp.rows.map((r) => r.name.trim()));
  const shown = mcp.inherited.filter((s) => !own.has(s.name));
  const origin = (s) => `${s.access === "read" ? T("mcp.read") : `⚠ ${T("mcp.write")}`} · ${fromFolder(s.from)}`;
  renderInherited(
    $("#mcpInherited"),
    shown.map((s) => [s.name, origin(s), s.from]),
  );
  projCount("mcp", mcp.rows.length + shown.length);
}
function renderMcp() {
  renderInheritedMcp();
  const list = $("#mcpList");
  if (!mcp.rows.length) return list.replaceChildren(el("p", "hint", T("mcp.empty")));
  list.replaceChildren(
    ...mcp.rows.map((r, i) => {
      const card = el("div", "mcp-card");
      const name = el("input", "input mcp-name");
      name.value = r.name;
      name.placeholder = T("mcp.name");
      name.setAttribute("aria-label", T("mcp.name"));
      name.oninput = () => {
        r.name = name.value;
        renderInheritedMcp();
      };
      const kinds = [
        [true, "mcp.remote"],
        [false, "mcp.local"],
      ];
      const seg = mcpSeg(kinds, r.remote, "", (remote) => {
        r.remote = remote;
        renderMcp();
      });
      const del = el("button", "icon-btn sm", "✕");
      del.title = T("mcp.remove");
      del.setAttribute("aria-label", T("mcp.remove"));
      del.onclick = () => {
        mcp.rows.splice(i, 1);
        renderMcp();
      };
      const head = el("div", "mcp-head");
      head.append(name, seg, del);
      const main = el("input", "input mono");
      main.value = r.remote ? r.url : r.line;
      main.placeholder = T(r.remote ? "mcp.url_ph" : "mcp.cmd_ph");
      main.setAttribute("aria-label", T(r.remote ? "mcp.url" : "mcp.cmd"));
      main.oninput = () => (r.remote ? (r.url = main.value) : (r.line = main.value));
      const kv = el("textarea", "input mono");
      kv.rows = 2;
      kv.value = r.kv;
      kv.placeholder = T(r.remote ? "mcp.headers_ph" : "mcp.env_ph");
      kv.setAttribute("aria-label", T(r.remote ? "mcp.headers" : "mcp.env"));
      kv.oninput = () => (r.kv = kv.value);
      card.append(head, main, kv, ...mcpAccess(r));
      return card;
    }),
  );
}
$("#mcpAdd").onclick = () => {
  mcp.rows.push({ name: "", remote: true, line: "", url: "", kv: "", access: "read", rest: {} });
  renderMcp();
  $$(".mcp-name").at(-1)?.focus();
};
$("#mcpSave").onclick = async () => {
  const servers = {};
  for (const r of mcp.rows) {
    const name = r.name.trim();
    if (!name && !r.line.trim() && !r.url.trim()) continue; // a row left empty
    // Fields of the other kind go: a server is either started or reached.
    const { type } = r.rest;
    const own = ["command", "args", "env", "url", "headers", "type", "access"];
    const rest = Object.fromEntries(Object.entries(r.rest).filter(([k]) => !own.includes(k)));
    if (r.access) rest.access = r.access;
    if (r.remote)
      servers[name] = {
        ...rest,
        type: type === "sse" ? "sse" : "http",
        url: r.url.trim(),
        ...(r.kv.trim() && { headers: kvParse(r.kv, ":") }),
      };
    else {
      const [cmd, ...cmdArgs] = splitArgs(r.line.trim());
      servers[name] = {
        ...rest,
        ...(type === "stdio" && { type }),
        command: cmd || "",
        args: cmdArgs,
        ...(r.kv.trim() && { env: kvParse(r.kv, "=") }),
      };
    }
  }
  try {
    await call("save_project_mcp", { dir: mcp.dir, config: { ...mcp.config, mcpServers: servers } });
  } catch (e) {
    $("#mcpError").textContent = String(e);
    $("#mcpError").hidden = false;
    showProjSection("mcp");
    return;
  }
  saveProjectAgent();
  saveProjectYolo();
  saveProjectDirs(); // saves the preferences, the AI's included
  $("#projModal").hidden = true;
  // Running here already: folders and servers only reach a conversation when it starts.
  const cwd = currentCwd();
  const running =
    state.current?.session &&
    state.terms.get(state.current.key)?.alive &&
    (cwd === mcp.dir || cwd.startsWith(`${mcp.dir}/`));
  toast(T(running ? "proj.saved_restart" : "proj.saved"));
};

// ------------------------------------------------------------------ command palette
// Ctrl+P (⌘P): one search over the open tabs, every conversation and the commands. A leading
// ">" keeps the commands only, as in VS Code. Every conversation: the list may hold only a
// page of them, so the palette fetches all of them (cached by the backend) when it opens.
// Matching is fuzzy, as in fzf or VS Code: each word's letters in order, scored (see
// fuzzyMatch); the words in any order; what was picked often and lately comes first. What was
// said in the conversations is searched too, a moment later (see searchPalette).
const pal = { all: null, items: [], sel: 0, said: [], found: [], searching: false, timer: null, ai: null, from: null };
const PAL_SAID_MIN = 3;
const PAL_SAID_MAX = 30;
const PAL_MAX = 60;
const PAL_USE_MAX = 200;
const PAL_IDLE_CONVS = 15;
const PAL_NAMED_FOLDERS = 3;
const PAL_KIND_RANK = { tab: 0, conv: 1, new: 2, cmd: 3 };
function paletteCommands() {
  const cwd = currentCwd();
  return [
    ...SHORTCUTS.filter((sc) => sc[1] && sc[5] && sc[1] !== "sc.palette").map((sc) => ({
      id: sc[1],
      label: T(sc[1]),
      hint: keyLabel(shortcutText(sc)),
      run: sc[5],
    })),
    (cwd || PROJECT) && { id: "proj.menu", label: T("proj.menu"), run: () => openProjectSettings(cwd || PROJECT) },
    cwd &&
      PROJECT !== cwd && {
        id: "win.open_here",
        label: T("win.open_here", { name: baseName(cwd) }),
        run: () => openProjectWindow(cwd),
      },
    { id: "win.open_pick", label: T("win.open_pick"), run: pickProjectWindow },
    { id: "upd.check", label: T("upd.check"), run: openUpdateCheck },
  ].filter(Boolean);
}

/** One folded letter (no accent, lower case) per character of `s`. */
const foldChars = (s) => [...(s || "")].map((c) => c.normalize("NFD")[0].toLowerCase());
const WORD_SEP = /[\s\-_/.·:,()[\]#@+]/;
/** What a letter matched at `j` of `raw` is worth beyond itself: a word's start the most. */
function boundaryBonus(raw, j) {
  if (j === 0) return 10;
  const prev = raw[j - 1];
  if (WORD_SEP.test(prev)) return 9;
  if (/\p{Ll}/u.test(prev) && /\p{Lu}/u.test(raw[j])) return 7;
  return /\d/.test(prev) === /\d/.test(raw[j]) ? 0 : 4;
}
/** Row `i` of fuzzyMatch's table: the best score of `term`'s first i+1 letters with letter i at
 * each place of `hay`, and where letter i-1 was then. Right after it (a run) or after a gap,
 * which costs 3 plus 1 a letter. */
function fuzzyRow(i, letter, hay, raw, prevRow) {
  const row = new Array(hay.length).fill(-Infinity);
  const from = new Array(hay.length).fill(-1);
  let gap = -Infinity;
  let gapAt = -1;
  for (let j = i; j < hay.length; j++) {
    gap -= 1;
    if (i > 0 && j >= 2 && prevRow[j - 2] - 3 > gap) [gap, gapAt] = [prevRow[j - 2] - 3, j - 2];
    if (hay[j] !== letter) continue;
    const bonus = boundaryBonus(raw, j);
    // The first letter: its bonus counts double, and it costs a little to start far in.
    if (i === 0) row[j] = 16 + 2 * bonus - Math.min(j, 15) * 0.3;
    else if (prevRow[j - 1] + 16 + Math.max(bonus, 6) >= gap + 16 + bonus)
      [row[j], from[j]] = [prevRow[j - 1] + 16 + Math.max(bonus, 6), j - 1];
    else [row[j], from[j]] = [gap + 16 + bonus, gapAt];
  }
  return { row, from };
}
/**
 * fzf's kind of match: the best alignment of `term`'s letters (folded), in order but not
 * necessarily together, in `text`. Letters at the start of a word and in runs score more, gaps
 * cost. `{ score, pos }` (the characters of `text` matched), or null when they are not all there.
 */
function fuzzyMatch(term, text) {
  const raw = [...(text || "")];
  const hay = foldChars(text);
  const letters = [...term];
  if (letters.length > hay.length) return null;
  const back = [];
  let row = null;
  letters.forEach((letter, i) => {
    const r = fuzzyRow(i, letter, hay, raw, row);
    back.push(r.from);
    row = r.row;
  });
  const end = row.reduce((best, v, j) => (v > (row[best] ?? -Infinity) ? j : best), -1);
  if (end < 0 || row[end] === -Infinity) return null;
  const pos = new Set();
  for (let i = letters.length - 1, j = end; i >= 0; j = back[i][j], i--) pos.add(j);
  return { score: row[end], pos };
}
/** `item`'s score for `words`, each found in its label or (worth less) below it, and the
 * characters to highlight; null when a word is in neither. */
function paletteScore(words, item) {
  const out = { score: 0, pos: new Set(), subPos: new Set() };
  for (const w of words) {
    const inLabel = fuzzyMatch(w, item.label);
    const inSub = fuzzyMatch(w, item.sub);
    if (!inLabel && !inSub) return null;
    const label = inLabel?.score ?? -Infinity;
    const sub = (inSub?.score ?? -Infinity) * 0.6;
    out.score += Math.max(label, sub);
    const into = label >= sub ? out.pos : out.subPos;
    (label >= sub ? inLabel : inSub).pos.forEach((p) => into.add(p));
  }
  return out;
}
/** How much picking `id` often and lately lifts it (VS Code's "frecency"). */
function palFrecency(id) {
  const use = state.prefs.palUse?.[id];
  if (!use) return 0;
  const days = (Date.now() - use.at) / 86400000;
  const recency = days < 1 ? 4 : days < 7 ? 2 : days < 30 ? 1 : 0.5;
  return Math.log2(1 + use.n) * recency * 3;
}
function notePalUse(id) {
  const use = { ...state.prefs.palUse, [id]: { n: (state.prefs.palUse?.[id]?.n || 0) + 1, at: Date.now() } };
  const old = Object.keys(use).sort((a, b) => use[a].at - use[b].at);
  old.slice(0, Math.max(0, old.length - PAL_USE_MAX)).forEach((k) => delete use[k]);
  state.prefs.palUse = use;
  savePrefs();
}
/** The folders the palette offers, each once: those of the tabs and conversations, the pinned ones, the
 * spaces' and those found on this computer. Not the deleted ones, nor those no longer wanted. */
function palFolderPaths() {
  const known = [
    ...[...state.terms.keys()].map(tabCwd),
    ...(pal.all || state.sessions).map((s) => s.cwd),
    ...(state.prefs.pinnedFolders || []),
    ...(PROJECT ? [] : profileFolders()),
  ].filter((f) => !state.folders || state.folders.includes(f));
  return [...new Set([...known, ...pal.found])].filter((f) => f && !isStandaloneCwd(f) && !isHiddenFolder(f));
}
/** How much each folder is worked in: its conversations, a recent one counting more (half after a month). */
function palFolderUse() {
  const use = new Map();
  const now = Date.now() / 1000;
  for (const s of pal.all || state.sessions) {
    const months = Math.max(0, now - (s.mtime || 0)) / (30 * 86400);
    use.set(s.cwd, (use.get(s.cwd) || 0) + 1 / (1 + months));
  }
  return use;
}
/** The folders of palFolderPaths as "New conversation in …" palette entries.
 * `ais`: the AIs it can start with, when there is a choice. `use`: see palFolderUse; `onDisk`: only
 * found on this computer, never worked in. */
function paletteFolders() {
  const ais = usableAgents();
  const use = palFolderUse();
  const mine = new Set([
    ...use.keys(),
    ...[...state.terms.keys()].map(tabCwd),
    ...(state.prefs.pinnedFolders || []),
    ...profileFolders(),
  ]);
  return palFolderPaths().map((cwd) => ({
    use: use.get(cwd) || 0,
    onDisk: !mine.has(cwd),
    id: `n:${cwd}`,
    kind: "new",
    label: T("pal.new_in", { name: baseName(cwd) }),
    sub: shortPath(cwd),
    cwd,
    ais: ais.length > 1 ? ais : null,
    run: (ai) => quickCreateIn(cwd, ai),
  }));
}
/** First while nothing is typed: a new conversation like the one shown, as Ctrl+Alt+N starts it. Another
 * AI can be picked for it, as on a folder. */
function paletteSame() {
  const key = state.current?.key;
  if (!key || wiz.active || state.current.task) return [];
  const cwd = tabCwd(key) || currentCwd() || "";
  const own = pickQuickAgent(cwd, agentOf(key));
  const ais = usableAgents();
  const named = own || (ais.length === 1 ? ais[0] : ""); // the only one is left to odev to start
  const where = cwd && !isStandaloneCwd(cwd) ? [shortPath(cwd)] : [];
  return [
    {
      id: "same",
      kind: "new",
      same: true,
      label: T("pal.same"),
      sub: [...where, AGENT_LABEL[named], T("pal.same_model")].filter(Boolean).join(" · "),
      cwd,
      ai: own,
      ais: ais.length > 1 ? ais : null,
      run: (ai) => quickCreate(null, ai === own ? "" : ai),
    },
  ];
}
const PAL_AI_NAMES = {
  claude: "claude",
  copilot: "copilot",
  agy: "agy",
  antigravity: "agy",
  opencode: "opencode",
};
/** "infra copilot": the AI named last, and the words before it, which name the folder. */
function palAskedAi(words) {
  const cli = Object.hasOwn(PAL_AI_NAMES, words.at(-1) || "") ? PAL_AI_NAMES[words.at(-1)] : "";
  return words.length > 1 && usableAgents().includes(cli) ? { cli, words: words.slice(0, -1) } : null;
}
/** The words `it` is looked for with: a folder without the AI's name, unless it is in its own. */
function palScored(words, asked, it) {
  const named = asked && it.ais && !palLiteral({ ...it, words });
  const own = named ? asked.words : words;
  const m = own.length ? paletteScore(own, it) : { score: 0, pos: null, subPos: null };
  return m && { ...it, ...m, words: own, ai: named ? asked.cli : "" };
}
/** The AI a folder's row starts: the one picked on it, else the one typed, else the usual one. */
function palAiOf(it) {
  if (!it.ais) return "";
  if (pal.ai?.id === it.id) return pal.ai.cli;
  return it.ai || pickQuickAgent(it.cwd, "");
}
/** Everything the palette can offer, in its order when nothing scores above the rest. */
function paletteCandidates(commandsOnly) {
  const out = [];
  if (!commandsOnly) {
    const used = new Map((pal.all || state.sessions).map((s) => [s.id, s.mtime]));
    for (const key of state.terms.keys()) {
      const t = state.terms.get(key);
      const mark = !t.alive ? "done" : t.waiting ? "bell" : "";
      const cwd = tabCwd(key);
      const ic = termIcon(key);
      out.push({
        id: `s:${key}`,
        kind: "tab",
        icon: ic.name,
        agent: ic.cls.match(/\ba-\S+/)?.[0] || "",
        live: t.alive,
        look: liveLook(key),
        label: tabTitle(key),
        mark,
        sub: shortPath(cwd),
        cwd,
        mtime: used.get(key),
        run: () => openTabKey(key),
      });
    }
    for (const s of pal.all || state.sessions)
      if (!state.terms.has(s.id))
        out.push({
          id: `s:${s.id}`,
          kind: "conv",
          icon: (s.agent || "claude") in ICONS ? s.agent || "claude" : "claude",
          agent: `a-${s.agent || "claude"}`,
          label: s.title,
          sub: shortPath(s.cwd),
          cwd: s.cwd,
          mtime: s.mtime,
          run: () => openSession(s),
        });
    out.push(...paletteFolders());
  }
  for (const c of paletteCommands())
    out.push({ id: `c:${c.id}`, kind: "cmd", label: c.label, sub: c.hint || "", run: c.run });
  return out;
}
/** Whether each word is written as such in the item, not only its letters here and there. */
function palLiteral(item) {
  const text = foldChars(`${item.label}\n${item.sub || ""}`).join("");
  return item.words.every((w) => text.includes(w));
}
/** Whether each word starts a word of the item: "hbo" in "HBO Max", not in "dashboard". */
function palStartsWords(item) {
  const text = foldChars(`${item.label}\n${item.sub || ""}`).join("");
  const starts = (w) =>
    text
      .split(w)
      .slice(0, -1)
      .some((before) => !/[\p{L}\p{N}]$/u.test(before));
  return item.words.every(starts);
}
/** The characters of `text` where one of the words is. */
function wordPositions(words, text) {
  const chars = foldChars(text);
  const pos = new Set();
  for (const w of words.map((x) => [...x]))
    chars.forEach((_, i) => {
      if (w.every((c, k) => chars[i + k] === c)) w.forEach((_c, k) => pos.add(i + k));
    });
  return pos;
}
/** The conversations where the words were said, with the passage, except those in `named`. */
function paletteSaid(words, candidates, named) {
  const byId = new Map(candidates.map((it) => [it.id, it]));
  return pal.said
    .filter((h) => byId.has(`s:${h.id}`) && !named.has(`s:${h.id}`))
    .slice(0, PAL_SAID_MAX)
    .map((h) => ({
      ...byId.get(`s:${h.id}`),
      said: true,
      starts: h.starts > 0,
      sub: h.snippet,
      pos: null,
      subPos: wordPositions(words, h.snippet),
    }));
}
/** What is named as typed, then the conversations where it was said, then the looser matches. In the
 * first two, the words typed come before their letters inside another one ("hbo" in "dashboard"). */
function paletteFound(words, candidates, scored) {
  // The folders go first: what follows only keeps the top of the list.
  const folders = palNamedFolders(scored);
  const kept = scored.filter((it) => !folders.includes(it) && !(it.onDisk && folders.length));
  const literal = [...folders, ...kept.filter(palLiteral)];
  const said = paletteSaid(words, candidates, new Set(literal.map((it) => it.id)));
  const shown = new Set([...literal, ...said].map((it) => it.id));
  const loose = kept.filter((it) => !shown.has(it.id));
  const named = literal.slice(0, PAL_MAX - said.length);
  const first = new Set(named.filter((it) => folders.includes(it) || palStartsWords(it)));
  return [
    ...first,
    ...said.filter((it) => it.starts),
    ...named.filter((it) => !first.has(it)),
    ...said.filter((it) => !it.starts),
    ...loose,
  ].slice(0, PAL_MAX);
}
/** Whether `word` shortens `name`, from its start and by the starts of its words: "odesk" for "odev-desk". */
function palShortens(word, name) {
  const raw = [...name];
  const chars = foldChars(name);
  const letters = [...word];
  const from = (at, i) => {
    if (i === letters.length) return true;
    for (let start = at; start < chars.length; start++) {
      if (boundaryBonus(raw, start) < 7) continue;
      for (let n = 1; i + n <= letters.length && chars[start + n - 1] === letters[i + n - 1]; n++)
        if (from(start + n, i + n)) return true;
      if (i === 0) return false;
    }
    return false;
  };
  return letters.length >= 3 && from(0, 0);
}
/** The folders the words name, for the top of the list: typing a folder's name is asking for it. The
 * one named exactly so first, then the most worked in. One never worked in only comes when named
 * exactly, or when no other answers: copies of a project would drown the real one. */
function palNamedFolders(rows) {
  const name = (it) => foldChars(baseName(it.cwd)).join("");
  const exact = (it) => name(it) === it.words.join(" ");
  const named = rows.filter(
    (it) =>
      it.kind === "new" &&
      it.words.every((w) => name(it).includes(w) || (!it.onDisk && palShortens(w, baseName(it.cwd)))),
  );
  const mine = named.filter((it) => !it.onDisk || exact(it));
  return (mine.length ? mine : named)
    .sort((x, y) => exact(y) - exact(x) || x.onDisk - y.onDisk || y.use - x.use)
    .slice(0, PAL_NAMED_FOLDERS);
}
const palWords = (text) => foldChars(text).join("").split(/\s+/).filter(Boolean);
function paletteItems(text) {
  const commandsOnly = text.startsWith(">");
  const words = palWords(commandsOnly ? text.slice(1) : text);
  const candidates = paletteCandidates(commandsOnly);
  const asked = palAskedAi(words);
  const scored = [];
  candidates.forEach((it, order) => {
    const m = palScored(words, asked, it);
    if (m) scored.push({ ...m, order, score: m.score + palFrecency(it.id) });
  });
  // Nothing typed: one kind after the other (tabs, conversations, folders, commands), the most
  // picked first within each, rather than one list where frecency mixes them all up.
  const rank = (it) => (words.length ? 0 : PAL_KIND_RANK[it.kind]);
  scored.sort((a, b) => rank(a) - rank(b) || b.score - a.score || a.order - b.order);
  if (words.length) return paletteFound(words, candidates, scored);
  // ...and only the latest conversations, so that the folders and commands still show below.
  let convs = 0;
  const idle = scored.filter((it) => it.kind !== "conv" || ++convs <= PAL_IDLE_CONVS);
  return [...(commandsOnly ? [] : paletteSame()), ...idle].slice(0, PAL_MAX);
}
/** Draw the palette again with what a search brought, `add`, unless `query` is no longer the one typed. */
function palAdd(query, add) {
  if ($("#palette").hidden || $("#palQ").value !== query) return;
  const picked = pal.sel && pal.items[pal.sel]?.id;
  add();
  renderPalette();
  // Rows came in above the one the user had moved to: stay on it.
  const at = picked ? pal.items.findIndex((it) => it.id === picked) : -1;
  if (at < 0 || at === pal.sel) return;
  pal.sel = at;
  renderPalette();
}
/** The folders of this computer named by `query`, without the AI's name; a project's window keeps to its own. */
async function palFindFolders(query) {
  const words = palWords(query);
  const named = palAskedAi(words)?.words.join(" ") || query;
  const near = [effectiveProjectsDir()].filter(Boolean);
  const found = (await invoke("find_folders", { query: named, near }).catch(() => null)) || [];
  palAdd(query, () => (pal.found = found.filter((f) => !PROJECT || f === PROJECT || f.startsWith(`${PROJECT}/`))));
}
/** Search what was said in the conversations, and the folders of this computer, once the typing pauses. */
function searchPalette() {
  clearTimeout(pal.timer);
  const query = $("#palQ").value;
  pal.said = [];
  pal.searching = !query.startsWith(">") && query.trim().length >= PAL_SAID_MIN;
  if (!pal.searching) return void (pal.found = []);
  pal.timer = setTimeout(async () => {
    palFindFolders(query);
    const hits = await invoke("search_sessions", { query, limit: 1000 }).catch(() => []);
    palAdd(query, () => {
      pal.said = hits;
      pal.searching = false;
    });
  }, 200);
}
/** `text` in a span of class `cls`, the characters at `pos` highlighted. */
function marked(cls, text, pos) {
  const span = el("span", cls);
  if (!pos?.size) span.textContent = text;
  else [...text].forEach((c, i) => span.append(pos.has(i) ? el("mark", "", c) : c));
  return span;
}
function runPaletteNew(cwd, ai = "") {
  notePalUse(`n:${cwd}`);
  closePalette();
  quickCreateIn(cwd, ai);
}
function palIcon(it) {
  const name = it.icon || (it.kind === "new" ? "folder-plus" : "terminal");
  const cls = `pal-ic ${it.kind}${it.agent ? ` ${it.agent}` : ""}`;
  const ic = icon(name, cls);
  ic.title = T(`pal.${it.kind}`);
  if (it.kind === "new") {
    const accent = profileForCwd(it.cwd)?.accent;
    if (accent) ic.style.color = accent;
  }
  if (it.kind === "tab" && it.live) ic.append(el("span", `live-dot ${it.look}`));
  return ic;
}
function palNewBtn(cwd) {
  const b = el("button", "pal-new");
  b.type = "button";
  b.append(svgIcon("plus"));
  const tip = T("pal.new_here_tip", { name: baseName(cwd) });
  b.title = tip;
  b.setAttribute("aria-label", tip);
  b.onclick = (e) => {
    e.stopPropagation();
    runPaletteNew(cwd);
  };
  return b;
}
/** Takes a folder out of those offered. */
function palHideBtn(cwd) {
  const b = el("button", "pal-new");
  b.type = "button";
  b.append(svgIcon("close"));
  b.title = `${T("folder.hide")}. ${T("folder.hide_tip")}`;
  b.setAttribute("aria-label", T("folder.hide"));
  b.onclick = (e) => {
    e.stopPropagation();
    hideFolder(cwd, () => !$("#palette").hidden && renderPalette());
    $("#palQ").focus();
  };
  return b;
}
/** The AIs a folder's row can start, the one it will start ringed: a click starts with that one. */
function palAiBtns(it) {
  const box = el("span", "pal-ais");
  const now = palAiOf(it);
  for (const a of it.ais) {
    const b = el("button", `pal-ai a-${a}`);
    b.type = "button";
    b.append(svgIcon(a));
    b.title = T(it.same ? "pal.same_with" : "pal.new_with", { name: baseName(it.cwd), agent: AGENT_LABEL[a] });
    b.setAttribute("aria-label", b.title);
    b.setAttribute("aria-pressed", String(a === now));
    b.onclick = (e) => {
      e.stopPropagation();
      if (!it.same) return runPaletteNew(it.cwd, a);
      closePalette();
      it.run(a);
    };
    box.append(b);
  }
  box.title = T("pal.ai_tip");
  return box;
}
/** Tab on a folder's row: the next AI (Shift: the one before) will start it. */
function palNextAi(it, step) {
  const at = it.ais.indexOf(palAiOf(it)) + step;
  pal.ai = { id: it.id, cli: it.ais[(at + it.ais.length) % it.ais.length] };
}
/** How long ago a conversation was last used, its date on hover. */
function palWhen(mtime) {
  const when = el("span", "pal-when", rel(mtime));
  when.title = T("sb.activity_tip", { date: new Date(mtime * 1000).toLocaleString(getLang()) });
  return when;
}

function renderPalette() {
  pal.items = paletteItems($("#palQ").value);
  pal.sel = Math.min(pal.sel, Math.max(0, pal.items.length - 1));
  const list = $("#palList");
  if (!pal.items.length)
    return list.replaceChildren(el("li", "pal-empty", T(pal.searching ? "pal.searching" : "pal.empty")));
  list.replaceChildren(
    ...pal.items.map((it, i) => {
      const li = el("li", it.said ? "pal-item said" : "pal-item");
      li.role = "option";
      li.setAttribute("aria-selected", i === pal.sel);
      li.append(palIcon(it), marked("pal-l", it.label, it.pos));
      if (it.mark === "bell") li.append(icon("bell", "tab-bell"));
      if (it.mark === "done") li.append(el("span", "tab-done", "✓"));
      if (it.sub) li.append(marked("pal-s", it.sub, it.subPos));
      if (it.mtime) li.append(palWhen(it.mtime));
      if (it.cwd && it.kind !== "new") li.append(palNewBtn(it.cwd));
      if (it.kind === "new" && !it.same) li.append(palHideBtn(it.cwd));
      if (it.ais) li.append(palAiBtns(it));
      li.onmousemove = () => {
        if (pal.sel === i) return;
        pal.sel = i;
        $$("#palList .pal-item").forEach((x, j) => x.setAttribute("aria-selected", j === i));
      };
      li.onclick = () => runPalette(i);
      return li;
    }),
  );
  $("#palList .pal-item[aria-selected='true']")?.scrollIntoView({ block: "nearest" });
}
function openPalette(text = "") {
  pal.from ||= bpInUse(); // closed, it gives the cursor back to the bottom panel's terminal
  closeMenus();
  $("#palette").hidden = false;
  $("#palQ").value = text;
  pal.sel = 0;
  pal.ai = null;
  pal.found = [];
  searchPalette();
  renderPalette();
  $("#palQ").focus();
  loadFolders(() => !$("#palette").hidden && renderPalette());
  invoke("list_sessions", { offset: 0, limit: 100000, query: null, under: PROJECT || null })
    .then((page) => {
      pal.all = page.items;
      if (!$("#palette").hidden) renderPalette();
    })
    .catch(() => {});
}
function closePalette() {
  $("#palette").hidden = true;
  if (pal.from) pal.from.term.focus();
  else refocusTerm();
  pal.from = null;
}
function runPalette(i) {
  const it = pal.items[i];
  if (!it) return;
  notePalUse(it.id);
  const ai = palAiOf(it);
  closePalette();
  it.run(ai);
}
$("#palQ").oninput = () => {
  pal.sel = 0;
  pal.ai = null;
  searchPalette();
  renderPalette();
};
$("#palQ").onkeydown = (e) => {
  e.stopPropagation();
  const n = pal.items.length;
  const it = pal.items[pal.sel];
  if (e.key === "Tab" && it?.ais) palNextAi(it, e.shiftKey ? -1 : 1);
  else if (e.key === "ArrowDown" && n) pal.sel = (pal.sel + 1) % n;
  else if (e.key === "ArrowUp" && n) pal.sel = (pal.sel - 1 + n) % n;
  else if (e.key === "Enter" && e.shiftKey && it?.cwd && !it.same) return runPaletteNew(it.cwd, palAiOf(it));
  else if (e.key === "Enter") return runPalette(pal.sel);
  else if (e.key === "Escape") return closePalette();
  else return;
  e.preventDefault();
  renderPalette();
};
$("#palette").onclick = (e) => e.target.id === "palette" && closePalette();

// ------------------------------------------------------------------ status bar items
// Right-click on the status bar: tick the items it shows.
const SB_ITEMS = [
  ["sbSession", "sb.item_session"],
  ["sbActivity", "sb.item_activity"],
  ["sbConvs", "run.convs"],
  ["sbOut", "sb.item_out"],
  ["sbTerms", "run.terms"],
  ["sbServices", "sb.item_services"],
  ["sbHooks", "sb.item_hooks"],
  ["sbCheck", "sb.item_check"],
  ["sbHist", "nav.hist"],
  ["sbKeys", "sb.item_keys"],
];
/** The two halves of the bar: "This conversation" only stands over something of it. */
const sbConv = $("#sbConv");
function sbSides() {
  const mine = [...sbConv.querySelectorAll(".sb")].some((b) => !b.hidden && !b.classList.contains("sb-off"));
  sbConv.classList.toggle("empty", !mine);
}
new MutationObserver(sbSides).observe(sbConv, { subtree: true, attributeFilter: ["hidden", "class"] });
sbSides();
const sbShown = (id) => !(state.prefs.sbHidden || []).includes(id);
function applySbItems() {
  for (const [id] of SB_ITEMS) $(`#${id}`).classList.toggle("sb-off", !sbShown(id));
}
$("#statusbar").oncontextmenu = (e) => {
  e.preventDefault();
  showMenu(
    SB_ITEMS.map(([id, key]) => [
      T(key),
      "",
      () => {
        const hidden = new Set(state.prefs.sbHidden || []);
        if (hidden.has(id)) hidden.delete(id);
        else hidden.add(id);
        setPref("sbHidden", [...hidden]);
      },
      sbShown(id) ? "tick" : "",
    ]),
    null,
    e.clientX,
    e.clientY,
  );
};

// ------------------------------------------------------------------ git hooks status bar
const hooksState = {
  cwd: "",
  repos: [],
  open: false,
  seq: 0,
  remoteChecked: new Set(),
  busy: new Set(),
};

const hooksDrawerEl = () => drawerEl("hooksDrawer", "aside", "hooks-drawer");

function repoHookHealth(r) {
  const hasConfig = r.pre_commit_config || !!r.lefthook_config;
  const missingHook =
    (r.pre_commit_config && !r.pre_commit_installed) || (!!r.lefthook_config && !r.lefthook_installed);
  return {
    hasConfig,
    missingHook,
    outdated: !!r.copier_outdated,
    ok: hasConfig && !missingHook && !r.copier_outdated,
  };
}

/** Odoo series read from the manifests of the repositories, next to the hooks pill. */
function renderOdooPill() {
  const pill = $("#sbOdoo");
  const found = hooksState.repos.filter((r) => r.odoo_version);
  const series = [...new Set(found.map((r) => r.odoo_version))];
  pill.hidden = !series.length;
  if (!series.length) return;
  pill.textContent = T("odoo.pill", { version: series.join(" · ") });
  pill.title = found.map((r) => `${r.name}: ${r.odoo_version}`).join("\n");
}

function renderHooksPill() {
  renderOdooPill();
  const pill = $("#sbHooks");
  if (!pill) return;
  const repos = hooksState.repos;
  pill.hidden = !repos.length;
  if (!repos.length) {
    hooksState.open = false;
    return;
  }
  if (repos.length === 1) {
    const r = repos[0];
    const h = repoHookHealth(r);
    if (h.missingHook) {
      pill.textContent = T("hooks.pill_missing");
      pill.classList.toggle("warn", true);
      pill.classList.toggle("ok", false);
    } else if (h.outdated) {
      pill.textContent = T("hooks.pill_outdated");
      pill.classList.toggle("warn", true);
      pill.classList.toggle("ok", false);
    } else if (h.hasConfig) {
      const tool = r.pre_commit_config && r.lefthook_config ? "hooks" : r.lefthook_config ? "lefthook" : "pre-commit";
      pill.textContent = T("hooks.pill_ok_tool", { tool });
      pill.classList.toggle("warn", false);
      pill.classList.toggle("ok", true);
    } else {
      pill.textContent = T("hooks.pill_none");
      pill.classList.toggle("warn", false);
      pill.classList.toggle("ok", false);
    }
  } else {
    let okCount = 0;
    let issueCount = 0;
    for (const r of repos) {
      const h = repoHookHealth(r);
      if (h.ok) okCount += 1;
      if (h.missingHook || h.outdated) issueCount += 1;
    }
    if (issueCount > 0) {
      pill.textContent = T("hooks.pill_multi_warn", { ok: okCount, total: repos.length });
      pill.classList.toggle("warn", true);
      pill.classList.toggle("ok", false);
    } else if (okCount > 0) {
      pill.textContent = T("hooks.pill_multi_ok", { ok: okCount, total: repos.length });
      pill.classList.toggle("warn", false);
      pill.classList.toggle("ok", true);
    } else {
      pill.textContent = T("hooks.pill_none");
      pill.classList.toggle("warn", false);
      pill.classList.toggle("ok", false);
    }
  }
  pill.setAttribute("aria-expanded", String(hooksState.open));
}

async function installRepoHook(repo, tool) {
  const key = `${repo.root}:${tool}`;
  if (hooksState.busy.has(key)) return;
  hooksState.busy.add(key);
  renderHooksDrawer();
  try {
    const res = await invoke("git_hooks_install", { repo: repo.root, tool });
    if (res.ok) {
      toast(T("hooks.installed_ok", { tool, repo: repo.name || baseName(repo.root) }));
    } else {
      toast(T("hooks.installed_err", { tool, err: res.output || "failed" }));
    }
  } catch (err) {
    toast(T("hooks.installed_err", { tool, err: String(err) }));
  } finally {
    hooksState.busy.delete(key);
    refreshHooks({ force: true });
  }
}

function runOdevPreCommit(repo) {
  hooksState.open = false;
  renderHooksDrawer();
  renderHooksPill();
  const name = repo.name || baseName(repo.root);
  runOdevTask(
    T("hooks.task_title", { repo: name }),
    // The repository named: odev checks its arguments before it could guess it from the folder.
    ["pre-commit", repo.root],
    () => refreshHooks({ force: true, checkRemote: true }),
    repo.root,
  );
}

function hookToolBadge(tool, installed) {
  const cls = installed ? "ok" : "warn";
  return el("span", `hooks-badge ${cls}`, `${tool}: ${T(installed ? "hooks.installed" : "hooks.not_installed")}`);
}

function hookRepoTop(r) {
  const top = el("div", "hooks-row-top");
  top.append(el("span", "hooks-name", r.name || baseName(r.root)));
  if (r.pre_commit_config) top.append(hookToolBadge("pre-commit", r.pre_commit_installed));
  if (r.lefthook_config) top.append(hookToolBadge("lefthook", r.lefthook_installed));
  if (!r.pre_commit_config && !r.lefthook_config) top.append(el("span", "hooks-badge", T("hooks.no_config")));
  if (r.copier_outdated && r.copier_commit && r.copier_latest) {
    top.append(el("span", "hooks-badge warn", T("hooks.outdated", { cur: r.copier_commit, latest: r.copier_latest })));
  } else if (r.copier_commit) {
    top.append(el("span", "hooks-badge", T("hooks.copier_ver", { ver: r.copier_commit })));
  }
  return top;
}

function hookInstallBtn(r, tool, hasBin) {
  const btn = el("button", "btn sm primary", T("hooks.install_btn", { tool }));
  btn.disabled = hooksState.busy.has(`${r.root}:${tool}`) || !hasBin;
  btn.onclick = () => installRepoHook(r, tool);
  return btn;
}

function hookRepoActions(r) {
  const actions = el("div", "hooks-actions");
  if (r.pre_commit_config && !r.pre_commit_installed) actions.append(hookInstallBtn(r, "pre-commit", r.pre_commit_bin));
  if (r.lefthook_config && !r.lefthook_installed) actions.append(hookInstallBtn(r, "lefthook", r.lefthook_bin));
  if (!r.lefthook_config) {
    const labelKey = r.pre_commit_config ? "hooks.odev_update_btn" : "hooks.odev_setup_btn";
    const btn = el("button", r.copier_outdated ? "btn sm primary" : "btn sm", T(labelKey));
    btn.onclick = () => runOdevPreCommit(r);
    actions.append(btn);
  }
  return actions;
}

function hookRepoRow(r) {
  const row = el("div", "hooks-row");
  row.append(hookRepoTop(r));
  const warnings = [];
  if (r.pre_commit_config && !r.pre_commit_bin) warnings.push(T("hooks.bin_missing", { tool: "pre-commit" }));
  if (r.lefthook_config && !r.lefthook_bin) warnings.push(T("hooks.bin_missing", { tool: "lefthook" }));
  if (warnings.length) row.append(el("div", "hooks-meta", warnings.join(" · ")));
  const actions = hookRepoActions(r);
  if (actions.childElementCount) row.append(actions);
  return row;
}

function renderHooksDrawer() {
  const drawer = hooksDrawerEl();
  drawer.hidden = !hooksState.open || !hooksState.repos.length;
  if (drawer.hidden) return;
  const head = el("div", "hooks-drawer-head");
  head.append(el("strong", "", T("hooks.drawer_title")));
  const refresh = el("button", "btn sm", `↻ ${T("hooks.refresh")}`);
  refresh.onclick = () => refreshHooks({ force: true, checkRemote: true });
  const close = el("button", "net-close", "×");
  close.onclick = () => {
    hooksState.open = false;
    renderHooksDrawer();
    renderHooksPill();
  };
  head.append(refresh, close);
  const prevScroll = $(".hooks-drawer-list", drawer)?.scrollTop || 0;
  const list = el("div", "hooks-drawer-list");
  for (const r of hooksState.repos) list.append(hookRepoRow(r));
  drawer.replaceChildren(head, list);
  if (prevScroll) list.scrollTop = prevScroll;
  positionDrawerAbove(drawer, $("#sbHooks"));
}

async function refreshHooks({ force = false, checkRemote = false } = {}) {
  const cwd = currentCwd() || PROJECT || "";
  if (!cwd) {
    hooksState.cwd = "";
    hooksState.repos = [];
    renderHooksPill();
    renderHooksDrawer();
    return;
  }
  if (!force && cwd === hooksState.cwd) return;
  hooksState.cwd = cwd;
  const seq = ++hooksState.seq;
  try {
    const repos = await invoke("git_hooks_status", { path: cwd, checkRemote });
    if (seq !== hooksState.seq) return;
    hooksState.repos = Array.isArray(repos) ? repos : [];
    renderHooksPill();
    renderHooksDrawer();
    if (!checkRemote && hooksState.repos.some((r) => r.copier_commit) && !hooksState.remoteChecked.has(cwd)) {
      hooksState.remoteChecked.add(cwd);
      invoke("git_hooks_status", { path: cwd, checkRemote: true })
        .then((updated) => {
          if (seq !== hooksState.seq || !Array.isArray(updated)) return;
          hooksState.repos = updated;
          renderHooksPill();
          renderHooksDrawer();
        })
        .catch(() => {});
    }
  } catch {
    if (seq !== hooksState.seq) return;
    hooksState.repos = [];
    renderHooksPill();
    renderHooksDrawer();
  }
}

$("#sbHooks").onclick = () => {
  hooksState.open = !hooksState.open;
  if (hooksState.open) closeStatusDrawers("hooks");
  renderHooksPill();
  renderHooksDrawer();
};

// ------------------------------------------------------------------ browser & session services
function browserForCwd(cwd = currentCwd()) {
  const prof = cwd ? profileForCwd(cwd) : null;
  return (prof?.browser || state.prefs.browser || "").trim() || null;
}
/** A link to a service running on this computer, such as one the AI started (localhost:8069). */
function isDevUrl(url) {
  try {
    const host = new URL(url).hostname.toLowerCase();
    return (
      host === "localhost" ||
      host.endsWith(".localhost") ||
      host === "[::1]" ||
      host === "0.0.0.0" ||
      /^127\.\d+\.\d+\.\d+$/.test(host)
    );
  } catch {
    return false;
  }
}
/** The browser for `url`: the dev one for local services when set, else the profile's or the global one. */
function browserForUrl(url, cwd = currentCwd()) {
  const dev = isDevUrl(url) ? (state.prefs.browserDev || "").trim() : "";
  return dev || browserForCwd(cwd);
}
function openUrl(url, cwd = currentCwd(), browser = browserForUrl(url, cwd)) {
  return call("open_url", { url, browser, lang: getLang() });
}
/**
 * Right-click on a link in a terminal: open it, copy it. With a browser for test links set, both
 * browsers are offered by their role, the one a Ctrl+click uses (test for localhost) first.
 */
function linkEntries(uri) {
  if (!uri || !/^https?:\/\//i.test(uri)) return [];
  return [...linkOpens(uri), [T("link.copy"), "", () => copyText(uri), "copy"], "-"];
}
/** The browsers a web link can open in. */
function linkOpens(uri) {
  const cwd = currentCwd();
  const usual = browserForCwd(cwd);
  // A test browser left empty, or set to the usual one, is no second choice.
  const dev = (state.prefs.browserDev || "").trim();
  const two = !!dev && dev !== usual;
  const open = (browser) => () => openUrl(uri, cwd, browser).catch((err) => toastError(err));
  const everyday = [T("link.open_everyday"), "", open(usual), "window"];
  const test = [T("link.open_test"), "", open(dev), "window"];
  return !two
    ? [[T("link.open"), "", open(browserForUrl(uri, cwd)), "window"]]
    : isDevUrl(uri)
      ? [test, everyday]
      : [everyday, test];
}

const servicesState = {
  list: [],
  open: false,
  seq: 0,
  // Each service's icon, by port and name: a data: URL, null when it has none, a promise while read.
  icons: new Map(),
};

/** The icon of a service, read once (see favicon.rs); the drawer redraws when it arrives. */
function serviceIcon(svc) {
  const id = `${svc.port}:${svc.name}`;
  const known = servicesState.icons.get(id);
  if (known !== undefined) return typeof known === "string" ? known : null;
  servicesState.icons.set(
    id,
    invoke("service_icon", { port: svc.port })
      .catch(() => null)
      .then((url) => {
        servicesState.icons.set(id, url || null);
        if (url) renderServicesDrawer();
      }),
  );
  return null;
}

const servicesDrawerEl = () => drawerEl("servicesDrawer", "aside", "svc-drawer");

/** A service's name, with its database for an Odoo. */
const serviceLabel = (svc) => (svc.database ? `${svc.name} · ${svc.database}` : svc.name);

function renderServicesPill() {
  const pill = $("#sbServices");
  if (!pill) return;
  const list = servicesState.list;
  pill.hidden = !list.length;
  if (!list.length) {
    servicesState.open = false;
    return;
  }
  pill.textContent =
    list.length === 1
      ? T("svc.pill_one", { name: serviceLabel(list[0]), port: list[0].port })
      : T("svc.pill_many", { n: list.length });
  pill.classList.add("ok");
  pill.setAttribute("aria-expanded", String(servicesState.open));
}

/** Which conversation a service runs in: a link to it when it is not the one shown. */
function serviceOrigin(svc) {
  if (svc.key && svc.key === state.current?.key) return el("span", "svc-origin", T("svc.this_conv"));
  if (svc.shell) {
    const link = el("button", "svc-origin link", T("svc.in_terminal", { folder: baseName(svc.cwd) }));
    link.title = T("svc.go_terminal");
    link.onclick = () => {
      servicesState.open = false;
      renderServicesDrawer();
      renderServicesPill();
      showBp(svc.shell);
    };
    return link;
  }
  if (!svc.key) return el("span", "svc-origin", svc.cwd ? T("svc.in_folder", { folder: baseName(svc.cwd) }) : "");
  const link = el("button", "svc-origin link", T("svc.in_conv", { title: titleOf(svc.key) }));
  link.title = T("svc.go_conv");
  link.onclick = () => {
    servicesState.open = false;
    renderServicesDrawer();
    renderServicesPill();
    openTabKey(svc.key);
  };
  return link;
}

function serviceRow(svc) {
  const url = `http://localhost:${svc.port}`;
  const row = el("div", "svc-row");
  const info = el("div", "svc-info");
  const icon = serviceIcon(svc);
  const mark = icon ? Object.assign(el("img", "svc-icon"), { src: icon, alt: "" }) : el("span", "svc-dot");
  info.append(mark, el("span", "svc-name", serviceLabel(svc)), el("span", "svc-url mono", url));
  const text = el("div", "svc-text");
  text.append(info, serviceOrigin(svc));

  const actions = el("div", "svc-actions");
  const openBtn = el("button", "btn sm primary", T("svc.open"));
  openBtn.onclick = () => openUrl(url).catch((err) => toastError(err));
  const copyBtn = el("button", "btn sm", T("svc.copy"));
  copyBtn.onclick = async () => {
    try {
      await navigator.clipboard.writeText(url);
      toast(T("svc.copied"));
    } catch {
      /* ignore */
    }
  };
  actions.append(openBtn, copyBtn);
  row.append(text, actions);
  return row;
}

function renderServicesDrawer() {
  const drawer = servicesDrawerEl();
  drawer.hidden = !servicesState.open || !servicesState.list.length;
  if (drawer.hidden) return;
  const head = el("div", "svc-drawer-head");
  head.append(el("strong", "", T("svc.drawer_title")));
  const refresh = el("button", "btn sm", `↻ ${T("hooks.refresh")}`);
  refresh.onclick = () => refreshServices();
  const close = el("button", "net-close", "×");
  close.onclick = () => {
    servicesState.open = false;
    renderServicesDrawer();
    renderServicesPill();
  };
  head.append(refresh, close);

  const list = el("div", "svc-drawer-list");
  for (const svc of servicesState.list) list.append(serviceRow(svc));

  const foot = el("div", "svc-foot");
  const curBrowser = browserForUrl("http://localhost");
  foot.append(el("span", "mono", T("svc.browser_label", { browser: curBrowser || T("svc.browser_default") })));
  const cfgBtn = el("button", "btn sm", T("svc.browser_cfg"));
  cfgBtn.onclick = () => {
    servicesState.open = false;
    renderServicesDrawer();
    renderServicesPill();
    openTab("convs");
  };
  foot.append(cfgBtn);

  drawer.replaceChildren(head, list, foot);
  positionDrawerAbove(drawer, $("#sbServices"));
}

/** The open terminal working in `cwd`, to tie a port published by odev's sandbox to its conversation. */
function liveKeyIn(cwd) {
  for (const [key, t] of state.terms) if (t.alive && tabCwd(key) === cwd) return key;
  return "";
}

/** The conversation whose terminal or chat was started under `id`: its key may have changed since. */
function liveKeyOf(id) {
  for (const [key, c] of chats) if (c.id === id) return key;
  for (const [key, t] of state.terms) if (safeKey(t.respawnKey || key) === id) return key;
  return id;
}

/** A port listening in one of Odesk's terminals or chats: a conversation's, or a terminal of the
 * bottom panel (a shell, Output), which is no conversation and is named by its folder. */
function terminalService(s) {
  const base = { port: s.port, name: s.name || "service", database: s.database || "", pid: s.pid, key: "", cwd: "" };
  const shell = bp.terms.find((t) => t.key === s.id);
  if (shell) return { ...base, shell: shell.key, cwd: shell.cwd || "" };
  const key = liveKeyOf(s.id);
  const known = sessionOf(key) || state.tasks.some((x) => x.key === key) || state.pendingNew.some((x) => x.key === key);
  return known ? { ...base, key, cwd: tabCwd(key) } : base;
}

/** The ports odev published for one sandbox. On this computer it is odev that listens on them: what
 * runs behind is the process listening inside the sandbox, in the same terminal or chat. */
function publishedServices({ session, ports }, found) {
  const cwd = session?.cwd || "";
  const owner = session?.chat ? liveKeyOf(session.chat) : liveKeyIn(cwd);
  return Object.entries(ports || {})
    .map(([inner, outer]) => [Number(inner), Number(outer)])
    .filter(([inner, port]) => port > 0 && port < 32768 && inner < 32768) // above: Linux's ephemeral IPC ports
    .map(([inner, port]) => {
      const relay = found.find((s) => !s.sandboxed && s.port === port);
      const from = relay ? terminalService(relay) : { port, key: owner, cwd };
      const id = relay?.id ?? session?.chat;
      const program = found.find((s) => s.sandboxed && s.port === inner && s.id === id);
      return { ...from, name: program?.name || "service", database: program?.database || "" };
    });
}

/** A chat whose sandbox publishes no port (macOS, or the network filter off) hears of its services here. */
function announceServices(found) {
  const published = new Set([...net.sessions.values()].map(({ session }) => session.chat));
  for (const c of chats.values()) {
    if (!c.t.alive || (published.has(c.id) && !IS_MAC)) continue;
    const mine = found.filter((s) => s.id === c.id && !s.sandboxed);
    chatPorts(c, { cwd: c.cwd }, Object.fromEntries(mine.map((s) => [s.port, s.port])));
  }
}

/** Services of every open conversation, not only the one shown: a server started in one stays reachable. */
async function refreshServices() {
  const seq = ++servicesState.seq;
  let found = [];
  if ([...state.terms.values()].some((t) => t.alive)) {
    const answer = await invoke("pty_listening_ports").catch(() => null);
    if (seq !== servicesState.seq) return;
    if (Array.isArray(answer)) announceServices((found = answer));
  }
  const byPort = new Map(found.filter((s) => !s.sandboxed).map((s) => [s.port, terminalService(s)]));
  for (const entry of net.ports.values()) for (const svc of publishedServices(entry, found)) byPort.set(svc.port, svc);
  // The conversation shown first, then by port.
  const cur = state.current?.key || "";
  const rank = (svc) => (svc.key && svc.key === cur ? 0 : 1);
  servicesState.list = [...byPort.values()].sort((a, b) => rank(a) - rank(b) || a.port - b.port);
  renderServicesPill();
  renderServicesDrawer();
}

$("#sbServices").onclick = () => {
  servicesState.open = !servicesState.open;
  if (servicesState.open) closeStatusDrawers("services");
  renderServicesPill();
  renderServicesDrawer();
};

/** Position a status-bar popup directly above its trigger button, clamped to the viewport. */
function positionDrawerAbove(drawer, anchor) {
  if (!drawer || drawer.hidden || !anchor || anchor.hidden) return;
  const rect = anchor.getBoundingClientRect();
  const width = drawer.offsetWidth || 440;
  const pad = 12;
  const idealLeft = rect.left + rect.width / 2 - width / 2;
  const left = Math.max(pad, Math.min(idealLeft, window.innerWidth - width - pad));
  const bottom = Math.max(34, window.innerHeight - rect.top + 6);
  drawer.style.left = `${Math.round(left)}px`;
  drawer.style.right = "auto";
  drawer.style.bottom = `${Math.round(bottom)}px`;
}

// ------------------------------------------------------------------ what is running
// A small window over each of three status bar buttons: the open conversations, the commands Odesk runs
// (commit, push…), or the terminals. Each entry says where it runs and how it goes, and a click shows it.
// `anchor`: the button the window was opened from.
const runningp = { anchor: null, drawn: "", timer: 0 };
const RUNNING_EVERY_MS = 1000;
const runningPills = () => ["sbConvs", "sbOut", "sbTerms"].map((id) => $(`#${id}`));
const JOB_STATES = {
  wait: ["wait", "run.queued"],
  run: ["on", "run.since"],
  ok: ["ok", "run.done"],
  ko: ["ko", "run.failed"],
};
function runningJob(job) {
  const [look, word] = job.asks ? ["ask", "conv.waiting"] : JOB_STATES[job.state];
  const go = () => showBp("out").term.focus();
  return { name: job.label, where: job.cwd, look, state: T(word, { when: whenLabel(job.at) }), go };
}
function runningTerm(t) {
  const go = () => showBp(t.key).term.focus();
  return { name: t.name, where: t.cwd, look: t.busy ? "on" : "", state: T(t.busy ? "run.busy" : "run.idle"), go };
}
/** What the open conversations are at, in the order they are listed. */
const CONV_GROUPS = [
  { id: "ask", title: "run.convs_ask", pill: "sb.convs_ask", look: "ask" },
  { id: "done", title: "run.convs_done", pill: "sb.convs_done", look: "ok" },
  { id: "work", title: "run.convs_work", pill: "sb.convs_work", look: "on" },
];
/** The group of an open conversation, "" when it is idle or already read. A terminal only rings: whether
 * it asks something or is done is not known, so it is said to wait. An answer whose agents still work
 * is not done: the conversation goes on once they are. */
function convGroup(key, t) {
  if (!t.alive) return "";
  const c = chats.get(key);
  if (c?.waiting) return "ask";
  if (c?.busy || (c && t.helpers)) return "work";
  if (t.waiting) return c ? "done" : "ask";
  return t.working || t.helpers ? "work" : "";
}
function convState(group, c, t) {
  if (group === "done") return c.doneAt ? T("run.done", { when: whenLabel(new Date(c.doneAt)) }) : T("run.convs_done");
  if (group === "ask") return T("conv.waiting");
  // The agents first: what the conversation itself is doing may be long, and is cut at its end.
  const agents = helpersText(t);
  if (agents && !(c ? c.busy : t.working)) return agents;
  if (!c) return [agents, T("conv.working")].filter(Boolean).join(" · ");
  return [agents, chatDoing(c), c.progress].filter(Boolean).join(" · ");
}
function runningConvs() {
  const open = [...state.terms].map(([key, t]) => ({ key, group: convGroup(key, t) }));
  return CONV_GROUPS.flatMap(({ id, title, look }) =>
    open
      .filter((o) => o.group === id)
      .map(({ key }) => ({
        id: key,
        group: title,
        name: tabTitle(key),
        where: tabCwd(key),
        look,
        state: convState(id, chats.get(key), state.terms.get(key)),
        go: () => openTabKey(key),
      })),
  );
}
/** The status bar's button for the conversations: how many wait for you, are done, are at work. */
function renderSbConvs() {
  // The list's dots say the same thing, without drawing the list again.
  for (const dot of $$("#convs [data-live]")) fillLiveDot(dot);
  const b = $("#sbConvs");
  const groups = [...state.terms].map(([key, t]) => convGroup(key, t));
  const count = (id) => groups.filter((g) => g === id).length;
  const said = CONV_GROUPS.filter((g) => count(g.id)).map((g) => tn(g.pill, count(g.id)));
  const text = said.join(" · ");
  if (b.dataset.said === text) return;
  b.dataset.said = text;
  // Its window open, the button stays under it.
  b.hidden = !text && runningp.anchor !== b;
  b.replaceChildren(icon("chat"), text || T("run.none"));
  b.classList.toggle("warn", !!count("ask"));
}
const SB_CONVS_EVERY_MS = 1000;
setInterval(() => document.hidden || renderSbConvs(), SB_CONVS_EVERY_MS);
const RUNNING_LISTS = {
  sbConvs: () => ({ title: "run.convs", rows: runningConvs() }),
  sbOut: () => ({ title: "run.jobs", rows: bp.jobs.map(runningJob) }),
  sbTerms: () => ({ title: "run.terms", rows: bp.terms.filter((t) => t.alive).map(runningTerm) }),
};
const runningList = () => RUNNING_LISTS[runningp.anchor.id]();
function runningRow() {
  const b = el("button", "run-row");
  b.type = "button";
  const text = el("span", "run-text");
  text.append(el("span", "run-name"), el("span", "run-where"));
  b.append(el("span"), text, el("span"));
  return b;
}
function fillRunningRow(b, row) {
  const [dot, text, status] = b.children;
  b.title = row.where || "";
  text.children[0].textContent = row.name;
  text.children[1].textContent = shortPath(row.where || "");
  dot.className = `run-dot ${row.look}`;
  status.className = `run-state ${row.look}`;
  status.textContent = status.title = row.state;
  b.onclick = () => {
    closeRunning();
    row.go();
  };
}
/** The rows, each group under its name. */
function runningNodes(rows) {
  return rows.flatMap((row, i) => {
    const head = row.group && row.group !== rows[i - 1]?.group ? [el("div", "run-group", T(row.group))] : [];
    return [...head, runningRow()];
  });
}
/** Drawn again only when an entry comes, goes or moves; else its words change in place: the entry under
 * the pointer or the focus stays. */
function renderRunning() {
  const drawer = drawerEl("runningDrawer", "aside", "svc-drawer");
  drawer.hidden = !runningp.anchor;
  if (drawer.hidden) return;
  const { title, rows } = runningList();
  const fill = () => drawer.querySelectorAll(".run-row").forEach((b, i) => fillRunningRow(b, rows[i]));
  const drawn = JSON.stringify([title, rows.map((row) => [row.group, row.id || row.name, row.where])]);
  if (drawn === runningp.drawn) return fill();
  runningp.drawn = drawn;
  const head = el("div", "svc-drawer-head");
  const close = el("button", "net-close", "×");
  close.setAttribute("aria-label", T("run.close"));
  close.onclick = closeRunning;
  head.append(el("strong", "", T(title)), close);
  const list = el("div", "svc-drawer-list");
  list.append(...runningNodes(rows));
  if (!rows.length) list.append(el("div", "run-where", T("run.none")));
  drawer.setAttribute("aria-label", T(title));
  drawer.replaceChildren(head, list);
  fill();
  positionDrawerAbove(drawer, runningp.anchor);
}
function closeRunning() {
  if (!runningp.anchor) return;
  clearInterval(runningp.timer);
  runningp.anchor.setAttribute("aria-expanded", "false");
  runningp.anchor = null;
  $("#sbConvs").hidden = !$("#sbConvs").dataset.said;
  renderRunning();
}
function toggleRunning(anchor) {
  const same = runningp.anchor === anchor;
  closeRunning();
  if (same) return;
  closeStatusDrawers("running");
  Object.assign(runningp, { anchor, drawn: "", timer: setInterval(renderRunning, RUNNING_EVERY_MS) });
  anchor.setAttribute("aria-expanded", "true");
  renderRunning();
}
for (const pill of runningPills()) pill.onclick = () => toggleRunning(pill);

// ------------------------------------------------------------------ secret scan (odev ai-scan)
const SECRETS_CACHE_MS = 120000;
const secrets = {
  reports: new Map(),
  running: new Set(),
  inflight: new Map(),
  pending: new Map(),
  cache: new Map(),
  open: false,
  asideOpen: false,
};
const findingId = (f) => `${f.rule}|${f.file}|${f.line}`;
/** `report` with what the user said is not a secret set `aside`: neither counted nor asked about
 * again. A finding that moved to another line is a new one, and asked about. */
function sortFindings(report) {
  const all = [...(report?.findings || []), ...(report?.aside || [])];
  if (!all.length) return report;
  const known = new Set(state.prefs.notSecrets);
  const findings = all.filter((f) => !known.has(findingId(f)));
  const aside = all.filter((f) => known.has(findingId(f)));
  return { ...report, status: findings.length ? "findings" : "clean", findings, aside };
}
/** Set `found` aside as not secrets, or put them back, in every report on screen; journaled. */
function markNotSecret(found, aside) {
  const ids = found.map(findingId);
  const others = (state.prefs.notSecrets || []).filter((id) => !ids.includes(id));
  state.prefs.notSecrets = aside ? [...others, ...ids] : others;
  savePrefs();
  const detail = { aside, rule: found[0].rule, findings: found.length };
  invoke("audit_add", { kind: "secrets.not_secret", detail }).catch(() => {});
  for (const [key, report] of secrets.reports) secrets.reports.set(key, sortFindings(report));
  for (const p of [...secrets.pending.values()]) {
    p.report = sortFindings(p.report);
    if (!p.report.findings.length) p.done(true); // nothing left to ask about: it starts
  }
  if (wizScan.report) {
    wizScan.report = sortFindings(wizScan.report);
    wizScan.status = wizScan.report.status;
    renderWizSecrets();
    if (wiz.draft) updateWizRisk();
  }
  renderTabs();
  renderSecrets();
}
/** gitleaks' rule, in words. */
function secretKind(rule) {
  if (rule === "generic-api-key") return T("sec.kind_generic");
  if (rule === "private-key") return T("sec.kind_private");
  return T("sec.kind_other", { rule: rule.replace(/-/g, " ") });
}
/** One card per file and kind of secret: where it is, and what can be done about it. */
function secretRows(findings, aside = false) {
  const files = new Map();
  for (const f of findings) {
    const id = `${f.rule}|${f.file}`;
    files.set(id, [...(files.get(id) || []), f]);
  }
  return [...files.values()].map((found) => secretRow(found, aside));
}
function secretRow(found, aside) {
  const { rule, file } = found[0];
  const row = el("div", "hooks-row sec-row");
  const kind = el("strong", "", secretKind(rule));
  kind.title = rule;
  const lines = [...new Set(found.map((f) => f.line))].sort((a, b) => a - b);
  const place = el("span", "sec-file");
  place.append(el("b", "", baseName(file)), ` · ${tn("sec.line", lines.length, { lines: lines.join(", ") })}`);
  const folder = el("span", "sec-folder mono", shortPath(file.slice(0, file.lastIndexOf("/")) || "/"));
  const actions = el("div", "sec-actions");
  const button = (label, tip, run) => {
    const b = el("button", "btn sm", T(label));
    b.type = "button";
    b.title = T(tip);
    b.onclick = run;
    actions.append(b);
  };
  button("sec.show", "sec.show_tip", () => invoke("reveal_path", { path: file }).catch((e) => toast(String(e), true)));
  button("sec.copy", "sec.copy_tip", () => copyText(file, T("sec.copied")));
  if (aside) button("sec.back", "sec.back_tip", () => markNotSecret(found, false));
  else button("sec.not", "sec.not_tip", () => markNotSecret(found, true));
  row.append(kind, place, folder, actions);
  return row;
}
function cachedSecretReport(folders) {
  const entry = secrets.cache.get(wizScanSig(folders));
  if (!entry || Date.now() - entry.at > SECRETS_CACHE_MS) return null;
  return entry.report;
}
/**
 * Scans `folders` for the conversation `key`; caches recent reports by folder set. A scan already
 * running for `key` is awaited, never skipped: a click on a tab while the startup pre-scan runs
 * used to start the agent with no report at all.
 */
async function scanSecrets(key, folders, opts = {}) {
  const paths = [...new Set(folders.filter(Boolean))];
  if (!paths.length) return;
  const sig = wizScanSig(paths);
  const running = secrets.inflight.get(key);
  if (running) {
    const report = await running.promise;
    if (running.sig === sig) return report;
    return scanSecrets(key, folders, opts);
  }
  const promise = runSecretScan(key, paths, opts);
  secrets.inflight.set(key, { sig, promise });
  try {
    return await promise;
  } finally {
    secrets.inflight.delete(key);
  }
}
async function runSecretScan(key, paths, { useCache = false } = {}) {
  if (useCache) {
    const cached = cachedSecretReport(paths);
    if (cached) {
      const report = sortFindings(cached);
      secrets.reports.set(key, report);
      renderTabs();
      renderSecrets();
      return report;
    }
  }
  secrets.running.add(key);
  renderSecrets();
  let report;
  try {
    report = await invoke("secrets_scan", {
      paths,
      command: (state.prefs.scanCmd || "").trim() || null,
      lang: getLang(),
    });
  } catch {
    report = { status: "error", scanned: [], findings: [], failed: [] };
  }
  report = sortFindings(report);
  secrets.reports.set(key, report);
  if (report?.status === "clean" || report?.status === "findings") {
    secrets.cache.set(wizScanSig(paths), { report, at: Date.now() });
  }
  secrets.running.delete(key);
  renderTabs();
  renderSecrets();
  return report;
}
/** Background pre-scan of deferred tabs restored at startup so clicking one starts immediately. */
async function preScanDeferred(curs) {
  if (state.prefs.scanMode === "off") return;
  for (const c of curs) {
    const t = state.terms.get(c.key);
    if (!t?.deferred) continue;
    const cwd = c.draft.cwd || c.session?.cwd;
    const dirs = [...(c.draft.dirs || []), ...projectDirsFor(cwd)];
    await scanSecrets(c.key, [cwd, ...dirs], { useCache: true });
  }
}
function renderTermSecGate() {
  const box = $("#termSecGate");
  if (!box) return;
  const p = state.current && !wizVisible() ? secrets.pending.get(state.current.key) : null;
  box.hidden = !p;
  if (!p) return box.replaceChildren();
  const list = el("div", "sec-rows");
  list.replaceChildren(...secretRows(p.report.findings));
  const cancel = el("button", "btn sm", T("wiz.cancel"));
  cancel.onclick = () => p.done(false);
  const go = el("button", "btn sm danger", T("sec.modal_go"));
  go.onclick = () => p.done(true);
  const actions = el("div", "row");
  actions.append(cancel, go);
  box.replaceChildren(el("b", "", T("sec.wiz_found", { n: p.report.findings.length })), list, actions);
}
/** Inline per-tab secret confirmation (no modal popup); resolves true when the user starts anyway. */
function confirmSecretsInline(key, report) {
  return new Promise((resolve) => {
    const done = (ok) => {
      secrets.pending.delete(key);
      renderTermSecGate();
      resolve(ok);
    };
    secrets.pending.set(key, { report, done });
    renderTermSecGate();
  });
}
/**
 * Scans before the terminal starts: findings need the user's explicit go, journaled by rule and
 * count only. Any other outcome (clean, gitleaks missing, old odev, error) lets it start, the
 * pill telling what happened. When Odesk already scanned, those dirs are passed via
 * ODEV_SCANNED_DIRS so odev ai only scans any extra dirs or --scan-files.
 */
function auditSecretsOverride(report, folders) {
  invoke("audit_add", {
    kind: "secrets.override",
    detail: {
      findings: report.findings.length,
      rules: [...new Set(report.findings.map((f) => f.rule))].sort(),
      folders: folders.filter(Boolean).length,
    },
  }).catch(() => {});
}
async function secretsGate(key, folders) {
  const cached = cachedSecretReport(folders);
  const report = cached ? await scanSecrets(key, folders, { useCache: true }) : await scanSecrets(key, folders);
  if (report?.status !== "findings") return true;
  const ok = await confirmSecretsInline(key, report);
  if (!ok) return false;
  // Each of them set aside as not a secret meanwhile: nothing was overridden.
  if (secrets.reports.get(key)?.status === "clean") return true;
  auditSecretsOverride(report, folders);
  return "override";
}
/** Warn in the terminal only when a secret scan was bypassed or could not run; clean scans show in the status bar. */
function writeScanOutcome(t, report, overridden) {
  const n = report?.findings?.length || 0;
  if (report?.status === "clean") return;
  if (report?.status === "findings" && overridden) t.term.write(`\x1b[33m${T("sec.term_override", { n })}\x1b[0m\r\n`);
  else if (report?.status === "unavailable") t.term.write(`\x1b[33m${T("sec.unavailable")}\x1b[0m\r\n`);
  else t.term.write(`\x1b[33m${T("sec.term_handoff")}\x1b[0m\r\n`);
}
const secretsDrawerEl = () => drawerEl("secretsDrawer", "aside", "hooks-drawer");
function renderSecretsPill() {
  const pill = $("#sbSecrets");
  const key = state.current?.key;
  pill.hidden = !key || !convFolders().length;
  if (pill.hidden) return;
  const r = secrets.reports.get(key);
  const n = r?.findings.length || 0;
  const label = secrets.running.has(key)
    ? T("sec.pill_running")
    : n
      ? T("sec.pill_found", { n })
      : r?.status === "clean"
        ? T("sec.pill_clean")
        : r
          ? T("sec.pill_na")
          : T("sec.pill");
  pill.textContent = label;
  pill.classList.toggle("warn", n > 0);
  pill.classList.toggle("ok", r?.status === "clean");
}
function secretsBody(r) {
  const body = el("div", "hooks-drawer-list");
  const note = (key, vars) => body.append(el("p", "hint", T(key, vars)));
  if (!r) return (note("sec.none"), body);
  if (r.status === "absent") note("sec.absent");
  else if (r.status === "error") note("sec.error");
  else if (r.status === "unavailable") {
    note("sec.unavailable");
    const fix = el("button", "btn sm", T("sec.open_setup"));
    fix.onclick = () => openSetup();
    body.append(fix);
  } else if (r.status === "clean") note("sec.clean", { n: r.scanned.length });
  if (r.findings.length) note("sec.found_hint");
  body.append(...secretRows(r.findings));
  if (r.failed.length) note("sec.failed", { list: r.failed.map(shortPath).join(", ") });
  if (r.aside?.length) {
    const aside = el("details", "sec-aside");
    aside.open = secrets.asideOpen;
    aside.ontoggle = () => (secrets.asideOpen = aside.open);
    aside.append(el("summary", "", tn("sec.aside", r.aside.length)), ...secretRows(r.aside, true));
    body.append(aside);
  }
  return body;
}
function renderSecretsDrawer() {
  const drawer = secretsDrawerEl();
  drawer.hidden = !secrets.open || !state.current;
  if (drawer.hidden) return;
  const key = state.current.key;
  const head = el("div", "hooks-drawer-head");
  head.append(el("strong", "", T("sec.title")));
  const scan = el("button", "btn sm", `↻ ${T("sec.scan")}`);
  scan.disabled = secrets.running.has(key);
  scan.onclick = () => scanSecrets(key, convFolders());
  const close = el("button", "net-close", "×");
  close.onclick = () => {
    secrets.open = false;
    renderSecretsDrawer();
  };
  head.append(scan, close);
  drawer.replaceChildren(head, secretsBody(secrets.reports.get(key)));
  positionDrawerAbove(drawer, $("#sbSecrets"));
}
function renderSecrets() {
  renderSecretsPill();
  renderSecretsDrawer();
  renderTermSecGate();
}
$("#sbSecrets").onclick = () => {
  secrets.open = !secrets.open;
  if (secrets.open) closeStatusDrawers("secrets");
  renderSecrets();
};

function closeStatusDrawers(except = "") {
  if (except !== "hooks" && hooksState.open) {
    hooksState.open = false;
    renderHooksPill();
    renderHooksDrawer();
  }
  if (except !== "services" && servicesState.open) {
    servicesState.open = false;
    renderServicesPill();
    renderServicesDrawer();
  }
  if (except !== "running") closeRunning();
  if (except !== "secrets" && secrets.open) {
    secrets.open = false;
    renderSecretsDrawer();
  }
  if (except !== "net" && net.drawerOpen) {
    net.drawerOpen = false;
    renderNet();
  }
}

window.addEventListener("resize", () => {
  if (hooksState.open) positionDrawerAbove($("#hooksDrawer"), $("#sbHooks"));
  if (servicesState.open) positionDrawerAbove($("#servicesDrawer"), $("#sbServices"));
  if (net.drawerOpen) positionDrawerAbove($("#netDrawer"), $("#sbNet"));
  if (runningp.anchor) positionDrawerAbove($("#runningDrawer"), runningp.anchor);
  if (secrets.open) positionDrawerAbove($("#secretsDrawer"), $("#sbSecrets"));
});

setInterval(() => {
  if (document.hidden) return;
  if ([...state.terms.values()].some((t) => t.alive) || net.ports.size > 0 || servicesState.list.length) {
    refreshServices();
  }
}, 3000);

let statusKey = null;
function updateStatusbar() {
  renderSbConvs();
  const s = state.current?.session;
  $("#sbSession").hidden = !s;
  if (s) $("#sbSession").textContent = s.id;
  renderLastActivity();
  refreshHooks();
  // The list redraws often: the backend is asked again only when another tab is shown; the
  // timers below keep the figures fresh.
  const key = state.current?.key || "";
  if (key !== statusKey) {
    statusKey = key;
    refreshLiveCwd();
    renderNetPill();
    renderNetDrawer();
    refreshServices();
    refreshTokens();
  }
  renderSecrets();
}
/** When the conversation shown last changed, from the list's copy when it is there: it is the fresh one. */
function renderLastActivity() {
  const s = state.current?.session;
  const mtime = s && (state.sessions.find((x) => x.id === s.id)?.mtime ?? s.mtime);
  const box = $("#sbActivity");
  box.hidden = !mtime;
  if (!mtime) return;
  const recent = Date.now() / 1000 - mtime < 60;
  box.textContent = recent ? T("sb.activity_now") : T("sb.activity", { when: rel(mtime) });
  box.title = T("sb.activity_tip", { date: new Date(mtime * 1000).toLocaleString(getLang()) });
}
setInterval(() => document.hidden || renderLastActivity(), 30000);
$("#sbSession").onclick = async () => {
  const id = state.current?.session?.id;
  if (!id) return;
  try {
    await navigator.clipboard.writeText(id);
    toast(T("copy.session"));
  } catch {
    /* ignore */
  }
};

// ------------------------------------------------------------------ token totals (estimate)
const compactNum = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : String(n));
const tokensAll = (t) => t.input + t.output + t.cache_read + t.cache_write;
/** The conversation is read again at every step of the AI: counted with the rest, these tokens hide
 * the work done, so the status bar leaves them to the window. */
const tokensNew = (t) => tokensAll(t) - t.cache_read;
const tokensMoney = (usage, cost) => {
  if (cost === null) return "–";
  return cost > 0 && cost < 0.01 ? `< ${usage.currency}0.01` : `${usage.currency}${cost.toFixed(2)}`;
};
let tokensUsage = null;
async function refreshTokens() {
  const s = state.current?.session;
  const btn = $("#sbTokens");
  const usage = s && isClaude(s) ? await invoke("session_usage", { id: s.id }).catch(() => null) : null;
  if (state.current?.session !== s) return;
  tokensUsage = usage?.messages ? usage : null;
  btn.hidden = !tokensUsage;
  if (!tokensUsage) return tokensClose();
  const tokens = compactNum(tokensNew(usage.tokens));
  btn.textContent =
    usage.cost === null
      ? T("tok.label", { tokens })
      : T("tok.label_cost", { tokens, cost: tokensMoney(usage, usage.cost) });
  if (!tokensDrawer().hidden) tokensDraw();
}

// The window of the token count: what was read and written, and what each part costs.
const tokensDrawer = () => drawerEl("tokDrawer", "section", "net-drawer tok-drawer");
function tokensClose(refocus) {
  const drawer = tokensDrawer();
  if (drawer.hidden) return;
  drawer.hidden = true;
  $("#sbTokens").setAttribute("aria-expanded", "false");
  if (refocus) $("#sbTokens").focus();
}
function tokensRow(usage, { name, hint, tokens, cost }) {
  const row = el("div", "tok-row");
  const label = el("div", "tok-name");
  label.append(el("strong", "", name));
  if (hint) label.append(el("span", "hint", hint));
  const count = el("span", "tok-n mono", compactNum(tokens));
  count.title = tokens.toLocaleString(getLang());
  row.append(label, count, el("span", "tok-n mono", tokensMoney(usage, cost)));
  return row;
}
const TOKEN_KINDS = ["output", "cache_write", "cache_read", "input"];
function tokensKinds(usage) {
  return TOKEN_KINDS.map((kind) =>
    tokensRow(usage, {
      name: T(`tok.kind_${kind}`),
      hint: T(`tok.kind_${kind}_hint`),
      tokens: usage.tokens[kind],
      cost: usage.cost === null ? null : usage.costs[kind],
    }),
  );
}
/** By model when there are several, and what the helper agents took of the total. */
function tokensShares(usage) {
  const rows = usage.models.length > 1 ? usage.models.map((m) => tokensRow(usage, m)) : [];
  if (rows.length) rows.unshift(el("div", "tok-sec", T("tok.by_model")));
  if (usage.agents) {
    const agents = { ...usage.agents, name: T("tok.agents"), hint: T("tok.agents_hint") };
    rows.push(el("div", "tok-sec", T("tok.of_which")), tokensRow(usage, agents));
  }
  return rows;
}
function tokensAsText(usage) {
  const line = (name, tokens, cost) => `${name}: ${tokens.toLocaleString(getLang())} (${tokensMoney(usage, cost)})`;
  const total = line(T("tok.total"), tokensAll(usage.tokens), usage.cost);
  const kinds = TOKEN_KINDS.map((kind) =>
    line(T(`tok.kind_${kind}`), usage.tokens[kind], usage.cost === null ? null : usage.costs[kind]),
  );
  return [...kinds, total].join("\n");
}
function tokensHead() {
  const head = el("div", "net-drawer-head");
  const close = el("button", "net-close", "×");
  close.title = T("tok.close");
  close.setAttribute("aria-label", T("tok.close"));
  close.onclick = () => tokensClose(true);
  head.append(el("strong", "", T("tok.title")), close);
  return head;
}
function tokensFoot(usage) {
  const foot = el("div", "tok-foot");
  const copy = el("button", "btn sm", T("tok.copy"));
  copy.onclick = () => copyText(tokensAsText(usage), T("tok.copied"));
  const prices = el("button", "btn sm", T("tok.see_prices"));
  prices.onclick = async () => {
    tokensClose();
    await openTab("adv");
    $("#priceRows").scrollIntoView({ block: "center" });
  };
  foot.append(copy, prices);
  return foot;
}
function tokensDraw() {
  const usage = tokensUsage;
  const drawer = tokensDrawer();
  const top = $(".net-drawer-list", drawer)?.scrollTop || 0;
  const list = el("div", "net-drawer-list");
  const cols = el("div", "tok-row tok-cols");
  cols.append(el("span", "", ""), el("span", "tok-n", T("tok.col_tokens")), el("span", "tok-n", T("tok.col_cost")));
  const total = tokensRow(usage, { name: T("tok.total"), tokens: tokensAll(usage.tokens), cost: usage.cost });
  total.classList.add("tok-total");
  list.append(el("p", "hint", T("tok.intro")), cols, ...tokensKinds(usage), total, ...tokensShares(usage));
  if (usage.unpriced.length) list.append(el("p", "hint", T("tok.unpriced", { models: usage.unpriced.join(", ") })));
  list.append(el("p", "hint", T("tok.estimate")));
  drawer.setAttribute("role", "dialog");
  drawer.setAttribute("aria-label", T("tok.title"));
  drawer.replaceChildren(tokensHead(), list, tokensFoot(usage));
  list.scrollTop = top;
  positionDrawerAbove(drawer, $("#sbTokens"));
}
$("#sbTokens").onclick = () => {
  const drawer = tokensDrawer();
  if (!drawer.hidden) return tokensClose();
  drawer.hidden = false;
  $("#sbTokens").setAttribute("aria-expanded", "true");
  tokensDraw();
  $(".net-close", drawer).focus();
};
document.addEventListener("pointerdown", (e) => e.target.closest?.("#tokDrawer, #sbTokens") || tokensClose());
document.addEventListener("keydown", (e) => e.key === "Escape" && tokensClose(true));
setInterval(() => document.hidden || refreshTokens(), 20000);

const PRICE_COLS = ["match", "input", "output", "cache_read", "cache_write"];
function priceRow(p) {
  const row = el("div", "price-row");
  for (const col of PRICE_COLS) {
    const input = el("input", "input mono");
    input.dataset.col = col;
    input.value = p[col];
    input.placeholder = T(`tok.col_${col}`);
    input.title = T(`tok.col_${col}`);
    input.setAttribute("aria-label", T(`tok.col_${col}`));
    if (col !== "match") input.inputMode = "decimal";
    row.append(input);
  }
  const rm = el("button", "btn sm", "✕");
  rm.title = T("tok.remove");
  rm.setAttribute("aria-label", T("tok.remove"));
  rm.onclick = () => row.remove();
  row.append(rm);
  return row;
}
async function loadPrices() {
  const prices = await invoke("get_prices").catch(() => null);
  if (!prices) return;
  $("#priceCurrency").value = prices.currency;
  $("#priceRows").replaceChildren(...prices.models.map((m) => priceRow({ ...m, match: m.matches })));
}
$("#priceAdd").onclick = () =>
  $("#priceRows").append(priceRow({ match: "", input: 0, output: 0, cache_read: 0, cache_write: 0 }));
$("#priceSave").onclick = async () => {
  const models = $$("#priceRows .price-row").map((row) => {
    const v = (col) => row.querySelector(`[data-col=${col}]`).value.trim().replace(",", ".");
    return {
      matches: v("match"),
      input: Number(v("input")),
      output: Number(v("output")),
      cache_read: Number(v("cache_read")),
      cache_write: Number(v("cache_write")),
    };
  });
  await call("set_prices", { prices: { currency: $("#priceCurrency").value.trim(), models } });
  toast(T("tok.saved"));
  refreshTokens();
};

$("#sbCheck").onclick = () => openTab("system");
$("#sbKeys").onclick = () => openTab("keys");

// ------------------------------------------------------------------ markdown editor
// Toast UI Editor, in WYSIWYG or source mode (the switch is at its bottom right; the last mode used
// is kept). The text is saved untouched unless the user edits it: switching to WYSIWYG
// normalises the Markdown (list markers, escapes), which must not show up as a change on its own.
const editors = {};
const isDark = () =>
  document.documentElement.dataset.theme === "dark" || (state.prefs.theme === "system" && darkQuery.matches);
function mdEditor(id) {
  if (editors[id]) return editors[id];
  const ed = new toastui.Editor({
    el: $(`#${id}`),
    height: "100%",
    initialEditType: state.prefs.mdMode || "wysiwyg",
    previewStyle: "tab",
    usageStatistics: false,
    frontMatter: true,
    theme: isDark() ? "dark" : "light",
    toolbarItems: [
      ["heading", "bold", "italic", "strike"],
      ["ul", "ol", "task", "quote"],
      ["code", "codeblock", "link", "table", "hr"],
    ],
  });
  const box = { ed, original: "", dirty: false, loading: false };
  ed.on("change", () => !box.loading && (box.dirty = true));
  ed.on("changeMode", (mode) => {
    state.prefs.mdMode = mode;
    savePrefs();
  });
  editors[id] = box;
  return box;
}
function mdSet(id, text) {
  const box = mdEditor(id);
  box.loading = true;
  box.original = text;
  box.ed.setMarkdown(text, false);
  box.dirty = false;
  box.loading = false;
}
const mdGet = (id) => {
  const box = mdEditor(id);
  return box.dirty ? box.ed.getMarkdown() : box.original;
};
/** The editor's text is now what is stored: closing it no longer asks. */
function mdSaved(id, text) {
  const box = editors[id];
  if (!box) return;
  box.original = text;
  box.dirty = false;
}
// The app's own confirmation box, in its theme (the system one is a grey window of its own).
// Cancel gets the focus, so Enter alone never confirms, unless `enterOk` (an action the user just
// asked for, shown in full: Enter goes on); Escape, a click beside it or a newer question answer no.
// Its elements are kept from the start: looked up by name each time, one of the same name in a text
// written by the AI would be found first, and the box would open without the command it asks about.
const askBox = Object.fromEntries(
  ["Modal", "Title", "Text", "Cmd", "Note", "Ok", "Cancel"].map((n) => [n.toLowerCase(), $(`#ask${n}`)]),
);
let askDone = null;
function askUser(text, { title, ok, cancel, enterOk = false, cmd = "", note = "", editCmd = false }) {
  askDone?.(false);
  askBox.ok.autofocus = enterOk;
  askBox.title.textContent = title;
  askBox.text.textContent = text;
  // A command is shown apart, as in a terminal, so it cannot be mistaken for the question.
  askBox.cmd.hidden = !cmd;
  askBox.cmd.textContent = cmd;
  askBox.cmd.contentEditable = editCmd ? "plaintext-only" : "false";
  askBox.cmd.classList.toggle("editable", editCmd);
  askBox.note.hidden = !note;
  askBox.note.replaceChildren(note);
  askBox.ok.textContent = ok;
  askBox.cancel.textContent = cancel;
  askBox.modal.hidden = false;
  return new Promise((resolve) => {
    askDone = (yes) => {
      askDone = null;
      askBox.modal.hidden = true;
      resolve(yes);
    };
  });
}
askBox.ok.onclick = () => askDone?.(true);
// In an editable command Enter starts a new line; Ctrl+Enter runs it, as Start does in the wizard.
askBox.cmd.onkeydown = (e) => {
  if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
    e.preventDefault();
    askDone?.(true);
  }
};
askBox.cancel.onclick = () => askDone?.(false);
new MutationObserver(() => askBox.modal.hidden && askDone?.(false)).observe(askBox.modal, {
  attributes: true,
  attributeFilter: ["hidden"],
});
/** Ask before an action that cannot simply be undone; true when confirmed. */
const confirmAction = (text, ok, { enterOk = false, cmd = "", note = "" } = {}) =>
  askUser(text, { title: T("confirm.title"), ok, cancel: T("confirm.cancel"), enterOk, cmd, note });
/** Ask before running `cmd`, which the user may change in the box first: the command to run as
 * it stands when confirmed, or null when declined or emptied. */
async function confirmCommand(text, ok, { cmd, note = "" }) {
  const yes = await askUser(text, {
    title: T("confirm.title"),
    ok,
    cancel: T("confirm.cancel"),
    enterOk: true,
    cmd,
    note,
    editCmd: true,
  });
  if (!yes) return null;
  const edited = commandOf((askBox.cmd.textContent || "").replace(/\u00a0/g, " "));
  return edited || null;
}
/** Whether unsaved edits of the Markdown editors inside `root` may be dropped: asks when there are some. */
async function mayDiscard(root) {
  const dirty = Object.entries(editors).some(([id, box]) => box.dirty && root.contains($(`#${id}`)));
  if (!dirty) return true;
  return askUser(T("md.discard_text"), {
    title: T("md.discard_title"),
    ok: T("md.discard_ok"),
    cancel: T("md.discard_cancel"),
  });
}
function mdTheme() {
  const dark = isDark();
  $$(".toastui-editor-defaultUI").forEach((e) => e.classList.toggle("toastui-editor-dark", dark));
}

// Editor width: the history column can be hidden, and the editor can take the whole window.
$("#toggleHist").onclick = (e) => {
  const shown = $("#mdLayout").classList.toggle("no-hist") === false;
  e.currentTarget.setAttribute("aria-pressed", shown);
  state.prefs.mdHist = shown;
  savePrefs();
};
function setMdFull(full) {
  $(".modal.settings").classList.toggle("full", full);
  $$("[data-fullscreen]").forEach((x) => (x.textContent = full ? T("md.exit_full") : T("md.full_btn")));
}
$$("[data-fullscreen]").forEach(
  (b) =>
    (b.onclick = () => {
      state.prefs.mdFull = !$(".modal.settings").classList.contains("full");
      savePrefs();
      setMdFull(state.prefs.mdFull);
    }),
);

// ------------------------------------------------------------------ "Did you know?"
// Tips on the home screen: Odesk features, then odev and Claude Code commands with a copy
// button. They rotate every 15 s; "Next tip" moves on, and the position is kept between launches.
const TIPS = [
  ["tips.new"],
  ["tips.start"],
  ["tips.rename"],
  ["tips.search"],
  ["tips.dirs"],
  ["tips.update"],
  ["tips.check"],
  ["tips.notify"],
  ["tips.export"],
  ["tips.esc"],
  ["tips.news"],
  ["hints.odev_ai_db", 'odev ai <database> "<prompt>"'],
  ["hints.odev_ai_v", "odev ai -V 19.0"],
  ["hints.odev_resume", "odev ai --resume"],
  ["hints.odev_create", "odev create <database> -V 19.0"],
  ["hints.odev_run", "odev run <database>"],
  ["hints.odev_list", "odev list"],
  ["hints.cc_rename", "/rename <title>"],
  ["hints.cc_compact", "/compact"],
  ["hints.cc_model", "/model"],
  ["hints.cc_shell", "!<command>"],
  ["hints.cc_mention", "@path/to/file"],
];
let dykTimer;
function renderTip() {
  const n = (((state.prefs.tip || 0) % TIPS.length) + TIPS.length) % TIPS.length;
  const [key, cmd] = TIPS[n];
  $("#dykText").textContent = T(key);
  $("#dykCode").hidden = !cmd;
  if (cmd) $("#dykCmd").textContent = cmd;
  $("#dykDots").textContent = `${n + 1} / ${TIPS.length}`;
  clearTimeout(dykTimer);
  dykTimer = setTimeout(() => nextTip(), 15000);
}
function nextTip() {
  state.prefs.tip = (state.prefs.tip || 0) + 1;
  savePrefs();
  if (!$("#empty").hidden) renderTip();
}
$("#dykNext").onclick = nextTip;
$("#dykCopy").onclick = () => copyText($("#dykCmd").textContent, T("dyk.copied"));

// ------------------------------------------------------------------ skills
let skillData = { repos: [], skills: [], local: [] };
async function loadSkills() {
  skillData = await call("list_skills");
  const missing = skillData.repos.filter((r) => !r.cloned).map((r) => r.repo);
  $("#repoInfo").textContent = missing.length ? T("skills.missing", { repos: missing.join(", ") }) : "";
  $("#repoInfo").hidden = !missing.length;
  renderSkills();
}
/** Groups the user unfolded: folded by default, so the repositories and their branches show at a glance. */
const skillOpen = new Set();
/** One folding block per repository, its branch beside its name, then the user's own skills. */
function renderSkills() {
  const box = $("#skills");
  box.replaceChildren();
  for (const r of skillData.repos) {
    const list = skillData.skills.filter((s) => s.repo === r.repo);
    const branch = r.cloned && r.branch_choice ? skillBranchSelect(r) : null;
    box.append(skillGroup(r.repo, r.repo, list.map(skillRow), branch));
  }
  const local = skillData.local || [];
  if (local.length) box.append(skillGroup("", T("skills.local"), local.map(localSkillRow), null));
}
function skillGroup(key, name, rows, extra) {
  const open = skillOpen.has(key);
  const g = el("div", "skill-block");
  const h = el("div", "skill-group");
  const toggle = el("button", "skill-toggle");
  toggle.type = "button";
  toggle.setAttribute("aria-expanded", String(open));
  toggle.title = T(open ? "skills.fold" : "skills.unfold");
  toggle.append(
    el("span", "chev", "▸"),
    el("b", "", name),
    el("span", "hint", T("skills.group_count", { n: rows.length })),
  );
  const list = el("div", "skill-list");
  list.hidden = !open;
  list.append(...rows);
  toggle.onclick = () => {
    if (skillOpen.has(key)) skillOpen.delete(key);
    else skillOpen.add(key);
    renderSkills();
  };
  h.append(toggle);
  if (extra) h.append(extra);
  g.append(h, list);
  return g;
}
/** Every branch of the repository's remote, the one odev installs its skills from selected. */
function skillBranchSelect(r) {
  const sel = el("select", "input auto");
  sel.setAttribute("aria-label", T("skills.branch_of", { repo: r.repo }));
  sel.title = T("skills.branch_of", { repo: r.repo });
  sel.add(new Option(T("skills.branch_default"), ""));
  const names = r.branch && !r.branches.includes(r.branch) ? [...r.branches, r.branch] : r.branches;
  for (const b of names) sel.add(new Option(b, b));
  sel.value = r.branch;
  sel.onchange = async () => {
    sel.disabled = true;
    try {
      const branch = await invoke("set_skills_branch", { repo: r.repo, branch: sel.value });
      toast(T("skills.branch_switched", { repo: r.repo, branch: branch || T("skills.branch_default") }));
      await loadSkills();
    } catch (e) {
      if (String(e) === "skills-unsent-commits") toast(T("skills.branch_unsent", { repo: r.repo }), true);
      else toastError(e);
      sel.value = r.branch;
    } finally {
      sel.disabled = false;
    }
  };
  return sel;
}
function skillRow(s) {
  const d = el("div", "skill");
  d.innerHTML = `<input type="checkbox" class="switch"><span class="n"></span><button class="btn sm"></button><span class="s"></span>`;
  const sw = $("input", d);
  sw.checked = s.enabled;
  sw.setAttribute("aria-label", T("skills.enable", { name: s.name }));
  $("button", d).textContent = T("skills.propose");
  $(".n", d).textContent = s.name;
  $(".s", d).textContent = s.description;
  sw.onchange = async () => {
    try {
      await call("set_skill_enabled", { name: s.name, enabled: sw.checked });
      s.enabled = sw.checked;
      toast(T(s.enabled ? "skills.on" : "skills.off", { name: s.name }));
    } catch {
      sw.checked = s.enabled;
    }
  };
  $("button", d).onclick = () => editSkill(s);
  return d;
}
/** A skill the user added to an agent's own folder: odev neither installs nor turns it off. */
function localSkillRow(s) {
  const d = el("div", "skill");
  d.innerHTML = `<span></span><span><span class="n"></span><span class="repo"></span></span><button class="btn sm"></button><span class="s"></span>`;
  $(".n", d).textContent = s.name;
  $(".repo", d).textContent = s.agents.join(", ");
  $(".s", d).textContent = s.description;
  d.title = s.dir;
  $("button", d).textContent = T("skills.open");
  $("button", d).onclick = () => openFolder(s.dir);
  return d;
}
let editing = null;
async function editSkill(s) {
  editing = s;
  $("#skillEdit").hidden = false;
  $("#skills").hidden = true;
  $("#skillEditTitle").textContent = `${s.repo} · skills/${s.dir}/SKILL.md`;
  mdSet("skillEd", await call("read_skill", { path: s.path }));
  mdTheme();
  $("#skillPrTitle").value = "";
  $("#skillPrBody").value = "";
  $("#skillPrTitle").focus();
}
$("#cancelPr").onclick = () => {
  $("#skillEdit").hidden = true;
  $("#skills").hidden = false;
};
$("#sendPr").onclick = async () => {
  const title = $("#skillPrTitle").value.trim();
  if (!title) return toast(T("skills.pr_need_title"), true);
  const btn = $("#sendPr");
  btn.disabled = true;
  btn.textContent = T("skills.pr_sending");
  try {
    const url = await call("propose_skill_pr", {
      repo: editing.repo,
      dir: editing.dir,
      content: mdGet("skillEd"),
      title,
      body: $("#skillPrBody").value.trim() || title,
    });
    toast(T("skills.pr_done", { url }));
    mdSaved("skillEd", mdGet("skillEd"));
    $("#cancelPr").click();
  } catch {
    /* toast already shown */
  } finally {
    btn.disabled = false;
    btn.textContent = T("skills.pr_send");
  }
};

// ------------------------------------------------------------------ odev.cfg
const CHOICES = {
  "update.mode": ["ask", "always", "never"],
  "update.release": ["main", "beta"],
  "telemetry.enabled": ["true", "false"],
  "ai.favorite_cli": ["claude", "copilot", "opencode-cli", "agy"],
  "ai.favorite_model_claude": ["", "opus", "sonnet", "haiku"],
  "ai.offer_github_access": ["ask", "always", "never"],
};
/** Keys shown by default, with a readable label; "Toutes les clés" shows the rest. */
const USEFUL = new Set([
  "paths.repositories",
  "paths.dumps",
  "paths.upgrade",
  "update.mode",
  "update.interval",
  "ai.favorite_cli",
  "ai.favorite_model_claude",
  "ai.offer_github_access",
  "skills.repositories",
  "skills.disabled",
  "telemetry.enabled",
]);
async function loadCfg() {
  const sections = await call("read_odev_cfg");
  const all = $("#cfgAll").checked;
  const form = $("#cfg");
  form.innerHTML = "";
  let hidden = 0;
  for (const sec of sections) {
    const entries = sec.entries.filter(([k]) => all || USEFUL.has(`${sec.name}.${k}`));
    hidden += sec.entries.length - entries.length;
    if (!entries.length) continue;
    form.append(el("div", "sec", `[${sec.name}]`));
    for (const [k, v] of entries) {
      const full = `${sec.name}.${k}`;
      const id = `cfg-${sec.name}-${k}`;
      const label = el("label");
      label.htmlFor = id;
      label.append(el("b", "", USEFUL.has(full) ? T(`cfg.${full}`) : k), el("small", "", full));
      label.title = full;
      let input;
      const choices = CHOICES[full];
      if (choices) {
        input = document.createElement("select");
        for (const c of new Set([...choices, v])) input.add(new Option(c || T("cfg.default"), c));
      } else {
        input = document.createElement("input");
      }
      input.className = "input";
      input.id = id;
      input.value = v;
      input.dataset.section = sec.name;
      input.dataset.key = k;
      input.dataset.orig = v;
      input.oninput = input.onchange = () => input.classList.toggle("changed", input.value !== input.dataset.orig);
      form.append(label, input);
    }
  }
  if (!all && hidden) form.append(el("p", "hint", tn("cfg.hidden", hidden)));
}
$("#cfgAll").onchange = loadCfg;
$("#cfg").addEventListener("submit", (e) => e.preventDefault());
$("#saveCfg").onclick = async () => {
  const changed = $$("#cfg .input.changed");
  if (!changed.length) return toast(T("cfg.nothing"));
  for (const i of changed) {
    await call("set_odev_cfg", { section: i.dataset.section, key: i.dataset.key, value: i.value });
  }
  toast(tn("cfg.saved", changed.length));
  loadCfg();
};

// ------------------------------------------------------------------ odev update channel & secret scan mode
/** The branches odev and its plugins are really on: the setting only says where updates come from. */
async function showInstalledBranches() {
  const box = $("#channelInstalled");
  const list = (await invoke("odev_release_notes").catch(() => [])).filter((c) => c.branch);
  const name = (c) => baseName(c.name);
  const other = list.filter((c) => c.branch !== $("#updateChannel").value);
  box.hidden = !list.length;
  box.classList.toggle("warn", !!other.length);
  box.textContent = other.length
    ? T("adv.channel_other", { list: other.map((c) => `${name(c)} (${c.branch})`).join(", ") })
    : T("adv.channel_same");
}
async function loadUpdateChannel() {
  const sections = await invoke("read_odev_cfg").catch(() => []);
  const entries = sections.find((x) => x.name === "update")?.entries ?? [];
  $("#updateChannel").value = entries.find(([k]) => k === "release")?.[1] || "main";
  void showInstalledBranches();
  const aiEntries = sections.find((x) => x.name === "ai")?.entries ?? [];
  const cfgMode = aiEntries.find(([k]) => k === "scan_mode")?.[1];
  const mode = ["default", "uncommitted", "off"].includes(cfgMode) ? cfgMode : state.prefs.scanMode || "default";
  state.prefs.scanMode = mode;
  $("#scanMode").value = mode;
}
$("#scanMode").onchange = async (e) => {
  const mode = e.target.value;
  state.prefs.scanMode = mode;
  secrets.cache.clear();
  savePrefs();
  await call("set_odev_cfg", { section: "ai", key: "scan_mode", value: mode }).catch(() => {});
  toast(T("adv.scan_mode_saved"));
};
$("#updateChannel").onchange = async (e) => {
  await call("set_odev_cfg", { section: "update", key: "release", value: e.target.value });
  toast(T("adv.channel_saved", { channel: e.target.value }));
  void showInstalledBranches();
};

// ------------------------------------------------------------------ allowed domains (ai.net_allow_<profile>)
function domainChip(host, onRemove, isDefault = false, verb = "remove") {
  const chip = el("span", isDefault ? "dom-chip mono def" : "dom-chip mono", host);
  if (isDefault) chip.title = T("dom.default_tip");
  const rm = el("button", "net-close", "×");
  rm.title = T(`dom.${verb}`, { host });
  rm.setAttribute("aria-label", T(`dom.${verb}`, { host }));
  rm.onclick = async () => {
    if (!(await confirmAction(T(`dom.${verb}_confirm`, { host }), T("confirm.remove")))) return;
    await onRemove();
    renderDomains();
  };
  chip.append(rm);
  return chip;
}
function domainSyncRow(missing) {
  const row = el("div", "row dom-sync");
  row.append(el("span", "hint", T("dom.missing", { n: missing.length })));
  const sync = el("button", "btn sm", T("dom.sync"));
  sync.title = missing.join("\n");
  sync.onclick = async () => {
    const n = await call("net_allow_sync");
    toast(T("dom.synced", { n }));
    renderDomains();
  };
  row.append(sync);
  return row;
}
/** The list shared by every profile: odev's defaults marked, each removable, the missing ones restored by Sync. */
function sharedDomainCard(list, defaults) {
  const card = el("div", "card dom-card");
  card.append(el("div", "f-lbl", T("dom.shared")));
  const isDefault = (h) => defaults.includes(h.toLowerCase());
  const chips = el("div", "chips");
  for (const host of list.hosts)
    chips.append(domainChip(host, () => call("net_allow_shared_remove", { host }), isDefault(host)));
  if (list.hosts.length) card.append(chips);
  const have = new Set(list.hosts.map((h) => h.toLowerCase()));
  const missing = defaults.filter((d) => !have.has(d));
  if (missing.length) card.append(domainSyncRow(missing));
  card.append(el("p", "hint", T("dom.shared_hint")));
  return card;
}
/** odev's ai.net_deny, filled by "Block" in Internet access: shown only once it has a site. */
function blockedDomainCard(hosts) {
  const card = el("div", "card dom-card");
  card.append(el("div", "f-lbl", T("dom.blocked")));
  const chips = el("div", "chips");
  for (const host of hosts)
    chips.append(
      domainChip(host, () => call("net_deny_shared_remove", { host }).then(loadNetBlocked), false, "unblock"),
    );
  card.append(chips, el("p", "hint", T("dom.blocked_hint")));
  return card;
}
function browserDomainRow(host) {
  const row = el("div", "row dom-browser");
  const add = el("button", "btn sm", T("dom.add"));
  add.setAttribute("aria-label", T("dom.browser_allow", { host }));
  add.onclick = async () => {
    if (!(await confirmAction(T("dom.browser_confirm", { host }), T("dom.add")))) return;
    await call("net_allow_shared_add", { host });
    renderDomains();
  };
  row.append(el("span", "mono", host), add);
  return row;
}
/** What browsers contact by themselves, refused without a question: listed so the user knows, and can allow one. */
function browserDomainCard(allowed) {
  const hosts = [...BROWSER_OWN_HOSTS].filter((h) => !allowed.some((p) => netPatternMatch(h, p.toLowerCase())));
  if (!hosts.length) return [];
  const card = el("div", "card dom-card");
  const list = el("details", "dom-browsers");
  list.append(el("summary", "", T("dom.browser_show", { n: hosts.length })), ...hosts.sort().map(browserDomainRow));
  card.append(el("div", "f-lbl", T("dom.browser")), el("p", "hint", T("net.browser_why")), list);
  return [card];
}
function domainCard(list) {
  const profile = list.profile;
  const card = el("div", "card dom-card");
  card.append(el("div", "f-lbl", state.profiles.find((p) => p.id === profile)?.name || profile));
  const chips = el("div", "chips");
  for (const host of list.hosts) chips.append(domainChip(host, () => call("net_allow_remove", { profile, host })));
  if (list.hosts.length) card.append(chips);
  else card.append(el("p", "hint", T("dom.none")));
  const input = el("input", "input mono");
  input.placeholder = "api.example.com";
  input.setAttribute("aria-label", T("dom.host"));
  const add = el("button", "btn sm primary", T("dom.add"));
  add.onclick = async () => {
    if (!input.value.trim()) return;
    await call("net_allow_add", { profile, host: input.value });
    renderDomains();
  };
  input.onkeydown = (e) => e.key === "Enter" && add.click();
  const row = el("div", "row");
  row.append(input, add);
  card.append(row);
  return card;
}
// ------------------------------------------------------------------ network filter (ai.net_filter)
/** The filter's control: its mode, and why it does nothing here (macOS, a plugin without it). */
async function renderNetFilter(supported) {
  const select = $("#netFilter");
  const mode = await invoke("net_filter_get").catch(() => "on");
  select.value = mode;
  select.dataset.mode = mode;
  select.disabled = IS_MAC || !supported;
  const hint = $("#netFilterHint");
  hint.textContent = IS_MAC ? T("dom.filter_mac") : !supported ? T("dom.filter_old") : T(`dom.filter_hint_${mode}`);
  hint.hidden = false;
}
$("#netFilter").onchange = async (e) => {
  const select = e.target;
  const mode = select.value;
  // Turning the filter off lets the AI reach any site: asked first.
  const off = select.dataset.mode === "on" && mode !== "on";
  if (off && !(await confirmAction(T("dom.filter_off_confirm"), T("dom.filter_off_ok")))) {
    select.value = select.dataset.mode;
    return;
  }
  try {
    await invoke("net_filter_set", { mode });
    toast(T("dom.filter_saved", { mode: T(`dom.filter_${mode}`) }));
  } catch (err) {
    toast(String(err), true);
  }
  renderNetFilter(true);
};
// ------------------------------------------------------------------ Claude's server (New conversation)
// Anthropic's, or another one such as Odoo's own, described by a Claude settings file
// (`~/.claude/settings-<name>.json`, ai_options.rs) that odev passes to Claude with --settings. The
// default one is odev's ai.claude_settings; each conversation keeps the one it started with.
const ANTHROPIC = "anthropic";
async function loadAiServers() {
  const { settings } = await loadAiOptions();
  state.aiServers = settings ? await invoke("ai_servers").catch(() => []) : [];
  if (wizVisible() && wiz.draft) renderWizard();
}
const defaultAiServer = () => (state.aiServers || []).find((s) => s.default)?.path || ANTHROPIC;
const aiServerAt = (path) => (state.aiServers || []).find((s) => s.path === path);
/** The name of a server whose file is gone: "odoo" for settings-odoo.json. */
const goneServerName = (path) => baseName(path).replace(/^settings-|\.json$/g, "");
/** "Odoo (llm.odoo.com)". */
const aiServerText = (s) => (s.server ? `${s.name} (${s.server})` : s.name);
/** Whether the server of `cur` can be chosen: Claude, started by a command that passes it. The
 * `task` commands (analysis, scaffold) are always odev's own. */
function takesAiServer(cur, task = !!cur.draft.odevArgs) {
  const claude = cur.session ? isClaude(cur.session) : cur.draft.cli === "claude";
  return claude && !!state.aiOptions?.settings && (task || launcherFor(cur.draft.cwd).includes("{settings}"));
}
/** The option for odev: a file, or none at all (`--settings=`) whatever its default is. */
function aiServerFlag(cur) {
  const { server } = cur.draft;
  const claude = cur.session ? isClaude(cur.session) : cur.draft.cli === "claude";
  if (!server || !claude || !state.aiOptions?.settings) return "";
  return `--settings=${server === ANTHROPIC ? "" : server}`;
}
/** The server of the conversation `key` when it is Claude's and not Anthropic's, else null. */
function otherAiServer(key = state.current?.key) {
  if (key && (agentOf(key) || "claude") !== "claude") return null;
  const draft =
    (state.current?.key === key && state.current?.draft) ||
    state.settings[key] ||
    state.pendingNew.find((p) => p.key === key)?.draft;
  const path = draft?.server || defaultAiServer();
  if (path === ANTHROPIC) return null;
  return aiServerAt(path) || { path, name: goneServerName(path), server: null, model: null };
}
/** Settle the server `cur` starts with, so that it keeps it once the default changes. When it is no
 * longer there, the user decides: another server is never used unasked. False: do not start. */
async function settleAiServer(cur, task) {
  if (!state.aiOptions?.settings || state.aiServers === undefined) await loadAiServers();
  else state.aiServers = await invoke("ai_servers").catch(() => state.aiServers);
  if (!takesAiServer(cur, task)) return true;
  // A conversation from before this choice follows odev's default, as it always did.
  const path = cur.draft.server || defaultAiServer();
  const known = aiServerAt(path);
  if (path === ANTHROPIC || (known && !known.missing)) {
    if (!cur.session) cur.draft.server = path;
    return true;
  }
  const name = known?.name || goneServerName(path);
  if (!(await confirmAction(T("aisrv.gone", { name }), T("aisrv.gone_ok")))) return false;
  cur.draft.server = ANTHROPIC;
  if (cur.session) {
    state.settings[cur.session.id] = keptSettings(cur.draft);
    await call("set_conv_settings", { id: cur.session.id, settings: state.settings[cur.session.id] });
  }
  return true;
}
/** The ▾ beside Claude in New conversation, with the name of its server when there is a choice. */
function aiServerButton(d, claude) {
  const path = d.server || defaultAiServer();
  const b = el("button", "wiz-server");
  b.type = "button";
  b.setAttribute("aria-haspopup", "menu");
  b.classList.toggle("on", d.cli === "claude");
  if (state.aiServers?.length) claude.append(` · ${aiServerAt(path)?.name || "Anthropic"}`);
  b.title = T("aisrv.pick_tip");
  b.setAttribute("aria-label", b.title);
  b.append(svgIcon("chevron"));
  b.onclick = (e) => {
    e.stopPropagation();
    showMenu(aiServerMenu(d, path), b);
  };
  return b;
}
function aiServerMenu(d, current) {
  const def = defaultAiServer();
  const entry = (path, name, host) => {
    const hint = [host, path === def && T("aisrv.default")].filter(Boolean).join(" · ");
    return [name, hint, () => pickAiServer(d, path), path === current ? "tick" : ""];
  };
  const now = aiServerAt(current);
  const name = now?.name || "Anthropic";
  return [
    entry(ANTHROPIC, "Anthropic", ""),
    ...(state.aiServers || []).map((s) => entry(s.path, s.name, s.missing ? T("aisrv.missing") : s.server)),
    "-",
    current !== def &&
      !now?.missing && [T("aisrv.make_default", { name }), "", () => setDefaultAiServer(current, name)],
    [T("aisrv.add"), "", addAiServer, "plus"],
    now && [T("aisrv.remove", { name }), "", () => removeAiServer(d, now), "trash", true],
  ];
}
async function pickAiServer(d, path) {
  d.server = path;
  d.cli = "claude";
  wiz.dirty = true;
  renderWizard();
  const server = aiServerAt(path);
  if (server?.server) await offerServerHost(server, d);
}
/** The error codes of ai_options.rs, in words. */
function aiServerError(err) {
  const code = String(err);
  const known = ["desk", "unreadable", "invalid", "no_server", "name"].includes(code);
  toast(known ? T(`aisrv.err_${code}`) : code, true);
}
async function setDefaultAiServer(path, name) {
  try {
    await invoke("ai_server_default", { path: path === ANTHROPIC ? "" : path });
    toast(T("aisrv.default_saved", { name }));
  } catch (err) {
    aiServerError(err);
  }
  await loadAiServers();
}
async function removeAiServer(d, server) {
  const text = T(server.own ? "aisrv.remove_confirm" : "aisrv.forget_confirm", { name: server.name });
  if (!(await confirmAction(text, T("confirm.remove")))) return;
  try {
    await invoke("ai_server_remove", { path: server.path });
    d.server = "";
  } catch (err) {
    aiServerError(err);
  }
  await loadAiServers();
}
/** Whether `host` is among `patterns` (`*.odoo.com` for a whole domain). */
const hostIn = (host, patterns) =>
  patterns.some((p) => p === host || (p.startsWith("*.") && host.endsWith(p.slice(1).toLowerCase())));
/** The network filter would stop Claude at its first word: offer to allow the server for good. */
async function offerServerHost({ name, server }, d) {
  const [defaults, lists, mode] = await Promise.all([
    invoke("net_allow_defaults").catch(() => []),
    invoke("net_allow_list").catch(() => []),
    invoke("net_filter_get").catch(() => "on"),
  ]);
  // No defaults: a plugin without the filter.
  if (!defaults.length || (d.net || mode) === "off") return;
  const host = server.toLowerCase();
  const shared = lists.find((l) => !l.profile)?.hosts || [];
  const own = lists.find((l) => l.profile && l.profile === profileForCwd(d.cwd)?.id)?.hosts || [];
  if (hostIn(host, [...(shared.length ? shared : defaults), ...own])) return;
  if (!(await confirmAction(T("aisrv.allow", { name, host }), T("aisrv.allow_ok"), { enterOk: true }))) return;
  try {
    await invoke("net_allow_shared_add", { host });
    toast(T("aisrv.allowed", { host }));
  } catch (err) {
    toast(String(err), true);
  }
}
let aiServerFile = "";
async function addAiServer() {
  const picked = await dialog
    .open({ multiple: false, directory: false, filters: [{ name: "JSON", extensions: ["json"] }] })
    .catch(() => null);
  if (typeof picked !== "string") return;
  try {
    const found = await invoke("ai_server_check", { path: picked });
    aiServerFile = picked;
    $("#aiServerFound").textContent = T("aisrv.found", { server: found.server });
    $("#aiServerName").value = found.name;
    $("#aiServerModal").hidden = false;
    $("#aiServerName").select();
  } catch (err) {
    aiServerError(err);
  }
}
async function saveAiServer(replace = false) {
  const name = $("#aiServerName").value.trim();
  try {
    const added = await invoke("ai_server_add", { path: aiServerFile, name, replace });
    $("#aiServerModal").hidden = true;
    await loadAiServers();
    if (wiz.draft) await pickAiServer(wiz.draft, added.path);
  } catch (err) {
    if (String(err) !== "exists") return aiServerError(err);
    if (await confirmAction(T("aisrv.replace", { name }), T("aisrv.replace_ok"))) await saveAiServer(true);
  }
}
$("#aiServerForm").onsubmit = (e) => {
  e.preventDefault();
  saveAiServer();
};
async function renderDomains() {
  const [lists, defaults] = await Promise.all([call("net_allow_list"), invoke("net_allow_defaults").catch(() => [])]);
  await loadNetBlocked();
  // The defaults file came with the network proxy: without it the plugin has no filter.
  renderNetFilter(defaults.length > 0);
  $("#domLists").replaceChildren(
    ...lists.map((list) => (list.profile ? domainCard(list) : sharedDomainCard(list, defaults))),
    ...(net.blocked.length ? [blockedDomainCard(net.blocked)] : []),
    ...browserDomainCard(lists.find((list) => !list.profile)?.hosts || []),
  );
}

// ------------------------------------------------------------------ GitHub tokens (one per organisation)
const GH_ORG_RE = /^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/;
const ghOrg = () => $("#ghOrg").value.trim().toLowerCase();

function renderGithubOrgs() {
  const box = $("#ghOrgs");
  const orgs = state.prefs.githubOrgs;
  box.hidden = !orgs.length;
  box.replaceChildren(
    ...orgs.map((org) => {
      const chip = el("button", "chip" + (org === ghOrg() ? " on" : ""), org);
      chip.type = "button";
      chip.onclick = () => {
        $("#ghOrg").value = org;
        loadGithubStatus();
      };
      return chip;
    }),
  );
}

function rememberGithubOrg(org, keep) {
  const orgs = state.prefs.githubOrgs.filter((o) => o !== org);
  state.prefs.githubOrgs = keep ? [...orgs, org].sort() : orgs;
  savePrefs();
}

// The tab only exists when gh is installed: the tokens are for the agent's `gh` in the sandbox.
async function refreshGithubTab(selected) {
  const available = await invoke("github_cli_available").catch(() => false);
  $("#tabGithub").hidden = !available;
  if (selected && !available) openTab("ui");
  if (selected && available) loadGithubStatus();
}

function renderGithubWarnings(codes) {
  const box = $("#ghWarnings");
  const lines = codes.map((c) => {
    const [code, arg] = c.split(":");
    return T(`gh.warn_${code}`, { n: arg ?? "" }) || c;
  });
  box.replaceChildren(...lines.map((l) => el("div", "", l)));
  box.hidden = !lines.length;
}

async function loadGithubStatus() {
  const org = ghOrg();
  renderGithubOrgs();
  $("#ghStatus").textContent = "";
  renderGithubWarnings([]);
  $("#ghRemove").disabled = true;
  const supported = await invoke("github_token_command_available").catch(() => false);
  $("#ghNoCmd").hidden = supported;
  $("#ghSave").disabled = !supported;
  if (!supported || !GH_ORG_RE.test(org)) return;
  const stored = await invoke("github_token_status", { org }).catch(() => false);
  $("#ghStatus").textContent = T(stored ? "gh.stored" : "gh.missing", { org });
  $("#ghRemove").disabled = !stored;
  if (stored) renderGithubWarnings(await invoke("github_token_check", { org }).catch(() => []));
}

$("#ghOrg").onchange = loadGithubStatus;
$("#ghSave").onclick = async () => {
  const org = ghOrg();
  const token = $("#ghToken").value.trim();
  if (!GH_ORG_RE.test(org)) return toast(T("gh.bad_org"), true);
  if (!token) return toast(T("gh.no_token"), true);
  await call("github_token_save", { org, token });
  $("#ghToken").value = "";
  rememberGithubOrg(org, true);
  toast(T("gh.saved", { org }));
  loadGithubStatus();
};
$("#ghRemove").onclick = async () => {
  if (!(await confirmAction(T("gh.remove_confirm", { org: ghOrg() }), T("confirm.remove")))) return;
  await call("github_token_remove", { org: ghOrg() });
  rememberGithubOrg(ghOrg(), false);
  toast(T("gh.removed", { org: ghOrg() }));
  loadGithubStatus();
};

/** Odesk's own changelog (ui/changelog.json), read once. */
let newsFile = null;
const newsReleases = () =>
  (newsFile ??= fetch("changelog.json")
    .then((r) => r.json())
    .catch(() => []));
/** How many releases, from the latest, came since What's new was last open. */
function newsUnread(list) {
  const seen = list.findIndex((r) => r.version === state.prefs.newsSeen);
  return seen < 0 ? Math.min(1, list.length) : seen;
}
async function updateNewsBadge() {
  const n = newsUnread(await newsReleases());
  $("#navNews").hidden = !n;
  $("#navNews").textContent = T("news.new");
}
/** An entry reads "Area: what changed": the area, then the rest with its capital. */
function newsParts(text) {
  const m = text.match(/^([^:.“«]{2,32}?)\s?: (.+)$/s);
  return m ? [m[1], m[2][0].toUpperCase() + m[2].slice(1)] : ["", text];
}
/** Where an entry's "Show me" leads: New conversation, or a page of the settings. */
function newsShow(go) {
  if (go !== "wizard") return openTab(go);
  $("#overlay").hidden = true;
  openWizard();
}
function newsEntry(it, unread) {
  const li = el("li", "news-item");
  const p = el("span", "news-text", newsParts(it[getLang()] || it.en)[1]);
  if (unread) p.prepend(el("span", "news-tag", T("news.new")));
  li.append(p);
  if (it.go) {
    const b = el("button", "btn sm", T("news.show"));
    b.type = "button";
    b.onclick = () => newsShow(it.go);
    li.append(b);
  }
  return li;
}
/** The releases of one version (0.64.0, 0.64.1…) on one card, their entries by area. */
function newsCard(name, releases, open) {
  const areas = new Map();
  for (const { rel, unread } of releases)
    for (const it of rel.items) {
      const area = newsParts(it[getLang()] || it.en)[0] || T("news.other");
      if (!areas.has(area)) areas.set(area, []);
      areas.get(area).push(newsEntry(it, unread));
    }
  const card = el("details", "news-card");
  card.open = open;
  const day = new Date(`${releases[0].rel.date}T12:00`);
  const head = el("summary", "news-head");
  head.append(
    el("b", "", name),
    el("span", "news-date", day.toLocaleDateString(getLang(), { day: "numeric", month: "long", year: "numeric" })),
    el("span", "news-areas", [...areas.keys()].join(" · ")),
  );
  if (releases.some((r) => r.unread)) head.append(el("span", "news-tag", T("news.new")));
  card.append(head);
  for (const [area, items] of areas) {
    const row = el("div", "news-area");
    const ul = el("ul");
    ul.append(...items);
    row.append(el("h5", "", area), ul);
    card.append(row);
  }
  return card;
}
async function loadNews() {
  const list = await newsReleases();
  const box = $("#newsList");
  if (!list.length) return box.replaceChildren(el("p", "hint", T("rel.empty")));
  const unread = newsUnread(list);
  const versions = new Map();
  list.forEach((rel, i) => {
    const name = rel.version.split(".").slice(0, 2).join(".");
    if (!versions.has(name)) versions.set(name, []);
    versions.get(name).push({ rel, unread: i < unread });
  });
  box.replaceChildren(
    ...[...versions].map(([name, releases], i) => newsCard(name, releases, !i || releases.some((r) => r.unread))),
  );
  if (state.prefs.newsSeen === list[0].version) return;
  state.prefs.newsSeen = list[0].version;
  savePrefs();
  $("#navNews").hidden = true;
}
/** The plugins odev really loads: those of its plugins folder, whatever [plugins] enabled says. */
function renderLoadedPlugins(list) {
  const plugins = list.filter((c) => c.name !== "odev");
  $("#cfgPlugins").replaceChildren(
    ...plugins.map((p) => {
      const li = el("li");
      li.append(el("span", "", baseName(p.name)), el("em", "", [p.version, p.branch].filter(Boolean).join(" · ")));
      return li;
    }),
  );
  $("#cfgPluginsBox").hidden = !plugins.length;
}
async function loadOdevReleaseNotes() {
  const box = $("#odevRelNotes");
  if (!box) return;
  box.replaceChildren(el("p", "hint", T("rel.loading")));
  const list = await call("odev_release_notes").catch(() => []);
  renderLoadedPlugins(list);
  if (!list.length) return box.replaceChildren(el("p", "hint", T("rel.empty")));
  box.replaceChildren(
    ...list.map((c, idx) => {
      const det = el("details", "rel-card");
      if (idx === 0) det.open = true;
      const sum = el("summary", "rel-head");
      sum.append(el("b", "", c.name));
      if (c.version) sum.append(el("span", "rel-ver mono", c.version));
      if (c.branch) sum.append(el("span", "rel-branch mono", c.branch));
      det.append(sum);
      if (!c.entries?.length) {
        det.append(el("p", "hint", T("rel.no_entries")));
        return det;
      }
      const ul = el("ul", "rel-entries");
      for (const e of c.entries) {
        const li = el("li", "rel-row");
        li.append(
          el("span", "rel-sha mono", e.version),
          el("span", "rel-date mono", e.date),
          el("span", "rel-msg", e.summary),
        );
        ul.append(li);
      }
      det.append(ul);
      return det;
    }),
  );
}
$("#refreshRelNotes").onclick = loadOdevReleaseNotes;

// ------------------------------------------------------------------ AGENTS.md
let currentAgentsFile = "AGENTS.md";
let selectedVersion = null;
let deleteArmedTimer = null;

function displayAgentsPath(path) {
  return path.startsWith("~/") ? path : `~/.agents/${path}`;
}

function resetDeleteArm() {
  clearTimeout(deleteArmedTimer);
  deleteArmedTimer = null;
  const btn = $("#deleteAgentsFile");
  if (!btn) return;
  delete btn.dataset.armed;
  btn.textContent = T("md.delete_file");
  const canDelete = !currentAgentsFile.startsWith("~/") && currentAgentsFile !== "AGENTS.md";
  btn.hidden = !canDelete;
}

function renderAgentsTreeList(ul, entries) {
  ul.innerHTML = "";
  if (!entries.length) {
    ul.append(el("li", "meta", T("md.empty_tree")));
    return;
  }
  entries.forEach((entry) => {
    const isDir = entry.kind === "dir";
    const li = el("li", isDir ? "is-dir" : "is-file", isDir ? `${entry.name}/` : entry.name);
    li.style.paddingLeft = `${6 + entry.depth * 14}px`;
    li.title = displayAgentsPath(entry.path);
    if (!isDir) {
      li.tabIndex = 0;
      li.dataset.path = entry.path;
      li.setAttribute("aria-selected", entry.path === currentAgentsFile ? "true" : "false");
      li.onclick = () => selectAgentsFile(entry.path);
    }
    ul.append(li);
  });
}

async function loadAgentsTree() {
  const tree = await call("list_agents_files");
  const badge = $("#agentsGitBadge");
  if (badge) badge.hidden = !tree.repo_ready;
  renderAgentsTreeList($("#agentsTree"), tree.entries || []);
  const refs = tree.referenced || [];
  const refWrap = $("#agentsRefWrap");
  if (refWrap) refWrap.hidden = !refs.length;
  if (refs.length) renderAgentsTreeList($("#agentsRefTree"), refs);
  return tree;
}

async function selectAgentsFile(path) {
  if (path !== currentAgentsFile && !(await mayDiscard($("#overlay")))) return;
  currentAgentsFile = path;
  $("#claudeMdPath").textContent = displayAgentsPath(path);
  $$("#agentsTree li.is-file, #agentsRefTree li.is-file").forEach((li) =>
    li.setAttribute("aria-selected", li.dataset.path === path ? "true" : "false"),
  );
  resetDeleteArm();
  mdSet("mdEd", await call("read_agents_file", { path }));
  mdTheme();
  await loadHistory();
}

async function loadClaudeMd() {
  await Promise.all([loadAgentsTree(), loadAgentsMdLinks()]);
  await selectAgentsFile(currentAgentsFile);
}

async function loadAgentsMdLinks() {
  const box = $("#agentsMdLinks");
  if (!box) return;
  const targets = (await call("agents_md_status")) || [];
  const visible = targets.filter((t) => t.state !== "not_installed");
  const labels = {
    linked: T("md.link_linked"),
    separate: T("md.link_separate"),
    other_link: T("md.link_other"),
    missing: T("md.link_missing"),
  };
  box.replaceChildren(
    ...visible.map((t) => {
      const cls = t.state === "linked" ? "ok" : t.state === "separate" ? "warn" : "";
      const pill = el("span", `md-link-pill ${cls}`.trim(), `${t.agent}: ${labels[t.state] || t.state}`);
      pill.title = t.path;
      return pill;
    }),
  );
}

async function loadHistory() {
  const ul = $("#hist");
  ul.innerHTML = "";
  selectedVersion = null;
  $("#restoreMd").disabled = true;
  if (currentAgentsFile.startsWith("~/")) {
    ul.append(el("li", "meta", T("md.none_external")));
    return;
  }
  const list = await call("agents_file_history", { path: currentAgentsFile });
  if (!list.length) ul.append(el("li", "meta", T("md.none")));
  list.forEach((c, i) => {
    const li = el("li");
    li.tabIndex = 0;
    li.append(
      el("span", "when", c.date + (i === 0 ? T("md.latest") : "")),
      el("span", "meta", `${c.short} · ${c.message}`),
    );
    li.onclick = () => {
      selectedVersion = c;
      $$("#hist li").forEach((x) => x.setAttribute("aria-selected", x === li));
      $("#restoreMd").disabled = false;
    };
    ul.append(li);
  });
}

$("#saveMd").onclick = async () => {
  const content = mdGet("mdEd");
  await call("save_agents_file", { path: currentAgentsFile, content });
  mdSaved("mdEd", content);
  const key = currentAgentsFile.startsWith("~/") ? "md.saved_external" : "md.saved";
  toast(T(key, { file: currentAgentsFile }));
  await Promise.all([loadAgentsTree(), loadHistory(), loadAgentsMdLinks()]);
};

$("#restoreMd").onclick = async () => {
  if (!selectedVersion) return;
  const content = await call("read_agents_file_version", {
    path: currentAgentsFile,
    hash: selectedVersion.hash,
  });
  mdSet("mdEd", content);
  editors.mdEd.dirty = true;
  toast(T("md.loaded", { when: selectedVersion.date }));
};

function closeNewAgentsFileRow() {
  const row = $("#newAgentsFileRow");
  if (row) row.hidden = true;
  const input = $("#newAgentsFileInput");
  if (input) input.value = "";
}

async function submitNewAgentsFile() {
  const input = $("#newAgentsFileInput");
  const raw = (input?.value || "").trim().replace(/^\/+/, "");
  if (!raw) return;
  const path = raw.includes(".") ? raw : `${raw}.md`;
  await call("create_agents_file", { path, content: "" });
  closeNewAgentsFileRow();
  toast(T("md.created", { file: path }));
  await loadAgentsTree();
  await selectAgentsFile(path);
}

$("#newAgentsFile").onclick = () => {
  const row = $("#newAgentsFileRow");
  if (!row) return;
  row.hidden = !row.hidden;
  if (!row.hidden) $("#newAgentsFileInput")?.focus();
};
$("#newAgentsFileOk").onclick = submitNewAgentsFile;
$("#newAgentsFileInput").onkeydown = (e) => {
  if (e.key === "Enter") submitNewAgentsFile();
  else if (e.key === "Escape") closeNewAgentsFileRow();
};

$("#deleteAgentsFile").onclick = async () => {
  const btn = $("#deleteAgentsFile");
  if (!btn.dataset.armed) {
    btn.dataset.armed = "1";
    btn.textContent = T("md.delete_confirm");
    clearTimeout(deleteArmedTimer);
    deleteArmedTimer = setTimeout(resetDeleteArm, 4000);
    return;
  }
  const target = currentAgentsFile;
  await call("delete_agents_file", { path: target });
  toast(T("md.deleted", { file: target }));
  currentAgentsFile = "AGENTS.md";
  await loadAgentsTree();
  await selectAgentsFile("AGENTS.md");
};

// ------------------------------------------------------------------ first-run setup
// The backend's setup_plan lists what odev needs (packages, patched wkhtmltopdf, PostgreSQL,
// odev itself, `odev setup`, the AI plugin, Claude Code), each with its done state and the
// command that does it. The steps still to do run one by one in a terminal on the splash,
// and the plan is checked again after each one: a step only counts as done once its check passes.
const setup = {
  plan: null,
  running: false,
  aborted: false,
  current: null,
  failed: null,
  skipped: new Set(),
  term: null,
  ptyKey: null,
  cancel: null,
};

async function loadPlan() {
  try {
    setup.plan = await invoke("setup_plan", { docs: !!state.prefs.docs });
  } catch (e) {
    toastError(e);
  }
  renderSetup();
  return setup.plan;
}
function setupStepState(st) {
  if (st.done) return "done";
  if (setup.current === st.id) return "run";
  if (setup.failed === st.id) return "fail";
  if (setup.skipped.has(st.id)) return "skipped";
  return st.command ? "todo" : "manual";
}
const SETUP_ICONS = { done: "✓", run: "", fail: "✗", skipped: "–", manual: "!" };
function renderSetup() {
  const plan = setup.plan;
  if (!plan) return;
  const steps = plan.steps;
  const done = steps.filter((x) => x.done).length;
  const pct = Math.round((done / steps.length) * 100);
  $("#setupBar").style.width = `${pct}%`;
  $("#setupProgress").setAttribute("aria-valuenow", pct);
  $("#setupPct").textContent = T("setup.progress", { done, total: steps.length });
  const cur = steps.find((x) => x.id === setup.current);
  $("#setupNow").textContent = cur ? T("setup.step_now", { label: setupLabel(cur) }) : "";
  $("#setupSteps").replaceChildren(
    ...steps.map((st, i) => {
      const stt = setupStepState(st);
      const li = el("li", stt);
      li.append(el("span", "ic", SETUP_ICONS[stt] ?? String(i + 1)), el("span", "nm", setupLabel(st)));
      const detail = stt === "manual" ? `${st.detail} · ${T("setup.manual")}` : st.detail;
      li.append(el("span", "dt", detail));
      if (st.command && !st.done) li.title = st.command;
      return li;
    }),
  );
  const todo = steps.filter((x) => !x.done && x.command && !setup.skipped.has(x.id));
  const go = $("#setupGo");
  go.disabled = setup.running;
  go.textContent = setup.running
    ? T("setup.running")
    : todo.length
      ? done
        ? T("setup.continue")
        : T("setup.start")
      : T("setup.finish");
  $("#setupSkipStep").hidden = !setup.failed || setup.running;
  $("#setupRecheck").disabled = setup.running;
  const fail = $("#setupFail");
  fail.hidden = !setup.failed;
  if (setup.failed) fail.replaceChildren(el("b", "", T("setup.failed_title")), el("p", "", T("setup.failed")));
}
const setupLabel = (st) => T(`setup.step.${st.id}`, {}, st.label);

function setupTerminal() {
  if (setup.term) return setup.term;
  const { term, fit, box } = createTerminal($("#setupTerm"));
  term.onData((data) => setup.ptyKey && invoke("pty_write", { id: setup.ptyKey, data }).catch(() => {}));
  term.onResize(
    ({ cols, rows }) => setup.ptyKey && invoke("pty_resize", { id: setup.ptyKey, cols, rows }).catch(() => {}),
  );
  new ResizeObserver(() => fit.fit()).observe(box);
  setup.term = { term, fit };
  return setup.term;
}

/** Run one step's command in the splash terminal; resolves when the process ends. */
async function runSetupStep(st) {
  const { term, fit } = setupTerminal();
  fit.fit();
  const key = safeKey(`setup-${st.id}-${Date.now()}`);
  term.write(`\r\n\x1b[1;35m▶ ${setupLabel(st)}\x1b[0m\r\n`);
  let resolveEnd;
  const ended = new Promise((resolve) => (resolveEnd = resolve));
  setup.cancel = resolveEnd;
  // Both listeners are in place before the process starts, so no output or exit is missed.
  const unExit = await listen(`pty-exit-${key}`, () => resolveEnd());
  const unData = await listen(`pty-data-${key}`, (e) => term.write(e.payload));
  setup.ptyKey = key;
  try {
    const line = await call("pty_spawn_shell", {
      id: key,
      command: st.command,
      cwd: null,
      cols: term.cols,
      rows: term.rows,
    });
    term.write(`\x1b[90m${line}\x1b[0m\r\n`);
    term.focus();
    await ended;
  } catch {
    term.write(`\x1b[31m${T("term.cmd_failed")}\x1b[0m\r\n`);
  } finally {
    setup.ptyKey = null;
    setup.cancel = null;
    unData();
    unExit();
  }
}

async function runSetup() {
  if (setup.running) return;
  setup.running = true;
  setup.aborted = false;
  setup.failed = null;
  renderSetup();
  for (;;) {
    const plan = await loadPlan();
    if (setup.aborted) break;
    const st = plan?.steps.find((x) => !x.done && x.command && !setup.skipped.has(x.id));
    if (!st) break;
    setup.current = st.id;
    renderSetup();
    await runSetupStep(st);
    setup.current = null;
    if (setup.aborted) break;
    const after = await loadPlan();
    if (setup.aborted) break;
    if (!after?.steps.find((x) => x.id === st.id)?.done) {
      setup.failed = st.id;
      break;
    }
  }
  setup.running = false;
  setup.current = null;
  renderSetup();
  if (!setup.failed && !setup.aborted) runCheck();
}

function openSetup() {
  $("#overlay").hidden = true;
  $("#setup").hidden = false;
  applyHeadLayout();
  loadPlan();
}
function closeSetup(force = false) {
  if (setup.running) {
    if (!force) return;
    setup.aborted = true;
    if (setup.ptyKey) invoke("pty_kill", { id: setup.ptyKey }).catch(() => {});
    setup.cancel?.();
  }
  $("#setup").hidden = true;
  applyHeadLayout();
}
$("#setupGo").onclick = () => {
  const plan = setup.plan;
  const todo = plan?.steps.some((x) => !x.done && x.command && !setup.skipped.has(x.id));
  if (todo) runSetup();
  else closeSetup();
};
$("#setupSkip").onclick = () => closeSetup(true);
$("#setupRecheck").onclick = () => {
  setup.failed = null;
  loadPlan();
};
$("#setupSkipStep").onclick = () => {
  setup.skipped.add(setup.failed);
  setup.failed = null;
  runSetup();
};
$("#openSetup").onclick = openSetup;
$("#setupDocs").onchange = (e) => {
  if (setup.running) return;
  setPref("docs", e.target.checked);
  loadPlan();
};

// ------------------------------------------------------------------ boot
// An unexpected error (often in a handler nobody awaits) is shown rather than lost: otherwise a
// click simply seems to do nothing.
window.addEventListener("error", (e) => toast(T("err.unexpected", { msg: e.message }), true));
window.addEventListener("unhandledrejection", (e) =>
  toast(T("err.unexpected", { msg: String(e.reason?.message || e.reason) }), true),
);
(async () => {
  state.prefs = loadPrefs();
  setLang(state.prefs.lang);
  applyI18n();
  applyIcons();
  renderTip();
  syncPrefControls();
  applyUiZoom();
  document.body.classList.toggle("no-side", !!state.prefs.sideHidden);
  applySideWidth();
  window.addEventListener("resize", () => dockOpen() && applyGitWidth());
  state.wsl = await invoke("is_wsl").catch(() => false);
  applyHeadLayout();
  applySbItems();
  if (PROJECT) {
    document.title = `${baseName(PROJECT)} — Odesk`;
    document.body.classList.add("project-window");
  }
  // Until the first page arrives: a line saying so rather than an empty list; and while the
  // conversations of the last run are reopened, no "Pick a conversation" in between.
  $("#convs").replaceChildren(
    ...Array.from({ length: 8 }, (_, i) => {
      const row = el("li", "skeleton");
      row.style.setProperty("--w", `${90 - ((i * 17) % 40)}%`);
      return row;
    }),
  );
  const reopening =
    !PROJECT && state.prefs.startOn === "last" && !!(state.prefs.lastOpen || state.prefs.openIds?.length);
  document.body.classList.add("starting");
  // Another window changed the preferences: follow them. WebKitGTK does not always deliver the
  // storage event to the other windows, so a window also re-reads them when it gets the focus:
  // otherwise it kept, and saved back on its next change, a list shown since hidden elsewhere.
  const followPrefs = async () => {
    const prevProject = projectConfigPayload();
    if (localStorage.getItem(PREFS_KEY) !== JSON.stringify(uiPrefsSnapshot())) {
      state.prefs = { ...loadPrefs(), ...prevProject };
      syncPrefControls();
      applyUiZoom();
      renderProfileSwitch();
      renderProfileBadge();
      applyHeadLayout();
      document.body.classList.toggle("no-side", !!state.prefs.sideHidden);
      applySideWidth();
      renderList();
    }
    await loadProjectConfig();
  };
  window.addEventListener("storage", (e) => e.key === PREFS_KEY && followPrefs());
  window.addEventListener("focus", followPrefs);
  document.addEventListener("visibilitychange", () => !document.hidden && followPrefs());
  await Promise.all([
    call("get_conv_settings")
      .catch(() => ({}))
      .then((s) => (state.settings = s)),
    loadProjectConfig().then(spacesFromGroups).then(loadProfiles),
  ]);
  const showHome = () => {
    initWizDraft();
    closeWizDocks();
    renderWizard();
    renderWizFiles();
    renderTabs();
  };
  // New conversation can be filled in while the list is still being read.
  if (!reopening) {
    showHome();
    document.body.classList.remove("starting");
  }
  void updateNewsBadge();
  invoke("yolo_authorized")
    .then((ok) => (state.yoloOk = !!ok))
    .catch(() => {});
  invoke("bookmarklet_authorized")
    .then((ok) => (state.bookmarkletOk = !!ok))
    .catch(() => {});
  invoke("installed_agents")
    .then((list) => {
      state.installedAgents = list;
      syncPrefControls();
    })
    .catch(() => {});
  invoke("task_commands")
    .then((tc) => {
      state.taskCommands = tc;
      // A task copied with the browser button while Odesk was closed (or that the link started).
      checkTaskCopy();
    })
    .catch(() => {});
  // A failed read is retried by the refresh below: it must not stop the start here.
  await loadPage(true).catch(() => {});
  if (reopening && !state.current) showHome();
  else if (wizVisible()) renderWizard();
  setInterval(refresh, 15000);
  // A conversation appeared in an agent's store (a new one, Claude's /clear or /new): read the
  // list at once rather than at the next refresh. At most one read per half second, as
  // Antigravity writes its database with every message; one arriving while the list is being
  // read is read again after.
  let soon = null;
  const refreshSoon = () => {
    if (soon) return;
    soon = setTimeout(() => {
      soon = null;
      if (state.loading) refreshSoon();
      else refresh();
    }, 500);
  };
  listen("sessions-changed", refreshSoon);
  loadNetBlocked();
  loadNetAllowed();
  invoke("net_allow_defaults")
    .then((hosts) => (net.defaults = hosts))
    .catch(() => {});
  listen("net-event", onNetEvent);
  listen("notif-clicked", ({ payload: key }) => openNotifTab(key));
  // odesk://task, opened by the browser button: the task is on the clipboard (bookmarklet.rs).
  listen("task-link", () => checkTaskCopy());
  window.addEventListener("focus", () => {
    focusOnReturn();
    checkTaskCopy();
    if (!wiz.active) {
      const t = state.terms.get(state.current?.key);
      if (t && (t.waiting || t.notified)) {
        t.notified = false;
        clearTabNotif(state.current.key, t);
        setWaiting(t, false);
      }
    }
    refresh();
  });
  // The checks, updates, last conversation and setup assistant belong to the main window.
  if (PROJECT) return;
  setTimeout(runCheck, 1500);
  setTimeout(checkUpdates, 4000);
  setInterval(checkUpdates, 3600 * 1000, true);
  if (state.prefs.notify !== "off") askNotifyPermission();
  // Start where the user left: reopen the conversations that were open at quit.
  if (reopening) reopenLast();
  else openSetReady = true;
  // First run: odev missing, not configured, or its AI plugin off → setup assistant.
  invoke("setup_plan", { docs: !!state.prefs.docs })
    .then((plan) => {
      setup.plan = plan;
      if (plan.needed) openSetup();
    })
    .catch(() => {});
})();

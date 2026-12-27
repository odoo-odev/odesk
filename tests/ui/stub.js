// Stands in for Tauri: Odesk's page in a plain browser. Its calls are kept in `calls`, its errors in `errs`.
(() => {
  window.calls = [];
  window.errs = [];
  addEventListener("error", (e) => window.errs.push(`${e.message} (line ${e.lineno})`));
  addEventListener("unhandledrejection", (e) => window.errs.push(`rejected: ${e.reason?.stack || e.reason}`));
  // A test can add its own.
  const answers = (window.answers = {
    list_sessions: () => ({ items: [], total: 0 }),
    ai_options: () => ({ structured: true, settings: true, structured_agents: true, structured_prompt: true }),
    net_filter_option: () => true,
    net_filter_get: () => "on",
    net_allow_defaults: () => ["github.com", "pypi.org"],
    net_allow_list: () => [{ profile: "", hosts: ["github.com", "pypi.org"] }],
    list_odoo_targets: () => ({ databases: [] }),
    check_workdir: ({ path }) => ({ risky: false, resolved: path, playground: "/h/playground" }),
    default_projects_dir: () => "/h/projects",
    get_conv_settings: () => ({}),
    installed_browsers: () => [],
  });
  const lists = /list|sessions|tasks|profiles|servers|links|recent|agents|databases|skills|repos/;
  const invoke = async (cmd, args = {}) => {
    window.calls.push([cmd, args]);
    if (answers[cmd]) return answers[cmd](args);
    return lists.test(cmd) ? [] : null;
  };
  // Any other part of the API: callable, answering nothing.
  const any = () =>
    new Proxy(function () {}, {
      get: (target, k) => (k === "then" ? undefined : k === "label" ? "main" : any()),
      apply: () => Promise.resolve(null),
    });
  // What the page listens to, by name: a test sends an event with `heard.get(name)({ payload })`.
  const heard = (window.heard = new Map());
  const listen = async (name, fn) => {
    heard.set(name, fn);
    return () => heard.get(name) === fn && heard.delete(name);
  };
  const api = {
    core: { invoke, convertFileSrc: (path) => path, Channel: class {} },
    event: { listen, emit: async () => {} },
    path: { homeDir: async () => "/h" },
    window: { getCurrentWindow: () => any() },
  };
  window.__TAURI__ = new Proxy(api, { get: (target, k) => target[k] ?? any() });
})();

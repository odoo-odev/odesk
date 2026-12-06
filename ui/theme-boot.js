// Theme and brand colours before the first paint: no flash from the default ones. A file of
// its own, loaded in <head>: the CSP allows no inline script.
try {
  const p = JSON.parse(localStorage.getItem("odev-desk.prefs") || "{}");
  const r = document.documentElement;
  if (p.theme === "light" || p.theme === "dark") r.dataset.theme = p.theme;
  if (p.brand?.accent) r.style.setProperty("--accent", p.brand.accent);
  if (p.brand?.action) r.style.setProperty("--action", p.brand.action);
} catch {
  /* defaults */
}

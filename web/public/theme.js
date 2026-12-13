// The console's theme before the first paint: the one picked there before,
// else the system's (its <html> sets none). The shell does not load this: it
// is dark only. A file of its own, not inline: the Content Security Policy allows
// only the site's own scripts (src/headers.ts).
try {
  const saved = localStorage.getItem("ursa-theme");
  if (saved === "light" || saved === "dark") document.documentElement.dataset.theme = saved;
} catch {}

// The theme before the first paint: the one picked here before, else the
// page's own default. The shell's <html> says data-theme="dark", so it starts
// dark; the console's says nothing, so it follows the system. A file of its own, not inline: the Content Security Policy allows
// only the site's own scripts (src/headers.ts).
try {
  const saved = localStorage.getItem("ursa-theme");
  if (saved === "light" || saved === "dark") document.documentElement.dataset.theme = saved;
} catch {}

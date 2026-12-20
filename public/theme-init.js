// Runs before first paint (a classic, blocking script; the extension's CSP
// forbids inline ones) so the page never flashes the wrong theme. Mirrors
// resolveTheme/applyTheme in src/theme.ts, which takes over once React loads.
(function () {
  var root = document.documentElement;
  var choice = "system";
  try {
    choice = localStorage.getItem("flare-desk:appearance") || "system";
  } catch (e) {}
  var theme =
    choice === "light" || choice === "dark"
      ? choice
      : window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "dark"
        : "light";
  root.setAttribute("data-theme", theme);
  root.style.colorScheme = theme;
  var meta = document.querySelector('meta[name="theme-color"]');
  if (meta)
    meta.setAttribute("content", theme === "dark" ? "#131612" : "#fafbf7");
})();

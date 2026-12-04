// Color scheme, applied before the page is drawn: "auto" follows the light or
// dark mode of the operating system, "light" and "dark" are fixed (per browser).
(function () {
  "use strict";
  const KEY = "spkfeed.theme";
  const media = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  function get() {
    try {
      const v = localStorage.getItem(KEY);
      if (v === "light" || v === "dark" || v === "auto") return v;
    } catch (e) { /* storage unavailable */ }
    return "auto";
  }
  function apply() {
    const pref = get();
    const dark = pref === "dark" || (pref === "auto" && media !== null && media.matches);
    document.documentElement.setAttribute("data-theme", dark ? "dark" : "light");
  }
  function set(pref) {
    try { localStorage.setItem(KEY, pref); } catch (e) { /* ignore */ }
    apply();
  }
  if (media) {
    if (media.addEventListener) media.addEventListener("change", apply);
    else if (media.addListener) media.addListener(apply);
  }
  apply();
  window.spkfeedTheme = { get: get, set: set };
})();

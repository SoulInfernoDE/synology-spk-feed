/* SPK Feed web interface. Plain JavaScript without external files, so it works
 * on a NAS without internet access. All texts come from i18n/ (English is the
 * base and the fallback); data is only ever inserted as text. */
(function () {
  "use strict";

  // ---------------------------------------------------------------------------
  // Texts
  // ---------------------------------------------------------------------------

  const I18N = { lang: "en", base: {}, cat: {} };
  const LANGS = { en: true, de: true };
  const DSM_LANGS = { enu: "en", ger: "de" };

  function detectLang() {
    const asked = new URLSearchParams(location.search).get("lang");
    if (asked && LANGS[asked]) return asked;
    try {
      const dsm = window.parent && window.parent.SYNO && window.parent.SYNO.SDS &&
        window.parent.SYNO.SDS.Session && window.parent.SYNO.SDS.Session.lang;
      if (dsm && dsm !== "def") return DSM_LANGS[dsm] || "en";
    } catch (e) { /* not inside DSM */ }
    const base = (navigator.language || "en").toLowerCase().slice(0, 2);
    return LANGS[base] ? base : "en";
  }

  async function loadTexts() {
    I18N.lang = detectLang();
    I18N.base = await fetch("i18n/en.json", { cache: "no-store" }).then((r) => r.json());
    I18N.cat = I18N.base;
    if (I18N.lang !== "en") {
      try {
        I18N.cat = await fetch("i18n/" + I18N.lang + ".json", { cache: "no-store" }).then((r) => r.json());
      } catch (e) { I18N.cat = I18N.base; }
    }
    document.documentElement.lang = I18N.lang;
  }

  function t(key, vars) {
    let s = I18N.cat[key];
    if (s === undefined) s = I18N.base[key];
    if (s === undefined) s = key;
    if (vars) s = s.replace(/\{(\w+)\}/g, (m, k) => (vars[k] !== undefined ? String(vars[k]) : m));
    return s;
  }

  function fmtDate(epoch) {
    if (!epoch) return "–";
    return new Intl.DateTimeFormat(I18N.lang, { dateStyle: "medium", timeStyle: "short" })
      .format(new Date(epoch * 1000));
  }

  // ---------------------------------------------------------------------------
  // DOM helpers
  // ---------------------------------------------------------------------------

  function el(tag, attrs, ...children) {
    const node = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") node.className = v;
      else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
      else if (v === true) node.setAttribute(k, "");
      else node.setAttribute(k, v);
    }
    for (const c of children.flat(Infinity)) {
      if (c === undefined || c === null || c === false) continue;
      node.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    return node;
  }

  function fill(node, ...kids) {
    node.replaceChildren(...kids.flat(Infinity).filter((k) => k !== null && k !== undefined && k !== false));
  }

  function button(label, opts) {
    opts = opts || {};
    return el("button", {
      type: "button",
      class: "btn " + (opts.kind || "secondary") + (opts.extra ? " " + opts.extra : ""),
      onclick: opts.onclick,
      disabled: opts.disabled
    }, label);
  }

  let toastTimer = null;
  function toast(text, bad) {
    const node = document.getElementById("toast");
    node.textContent = text;
    node.className = "toast" + (bad ? " bad" : "");
    node.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { node.hidden = true; }, 3500);
  }

  async function copy(text) {
    try {
      await navigator.clipboard.writeText(text);
    } catch (e) {
      const area = el("textarea", {}, text);
      document.body.append(area);
      area.select();
      document.execCommand("copy");
      area.remove();
    }
    toast(t("toast.copied"));
  }

  const WAVES = '<svg viewBox="0 0 128 128" xmlns="http://www.w3.org/2000/svg"><g fill="none" stroke="#fff" stroke-linecap="round" stroke-width="7"><path d="M51.3 52.3A18 18 0 0 1 76.7 52.3"/><path d="M41.4 42.4A32 32 0 0 1 86.6 42.4"/><path d="M31.5 32.5A46 46 0 0 1 96.5 32.5"/></g></svg>';

  function svg(markup, cls) {
    const holder = el("span");
    holder.innerHTML = markup; // constant markup only, never data
    const node = holder.firstChild;
    if (cls) node.setAttribute("class", cls);
    return node;
  }

  // ---------------------------------------------------------------------------
  // Talking to spkfeed and to DSM
  // ---------------------------------------------------------------------------

  function synoToken() {
    try { return window.parent.SYNO.SDS.Session.SynoToken || ""; } catch (e) { return ""; }
  }

  async function api(action, params) {
    const headers = { "X-SPKFeed": "1", "Content-Type": "application/json" };
    const token = synoToken();
    if (token) headers["X-SYNO-TOKEN"] = token;
    const abort = new AbortController();
    const timer = setTimeout(() => abort.abort(), 60000);
    try {
      const res = await fetch("api.cgi", {
        method: "POST", headers: headers, credentials: "same-origin", signal: abort.signal,
        body: JSON.stringify(Object.assign({ action: action }, params || {}))
      });
      return await res.json();
    } catch (e) {
      return { ok: false, error: "network" };
    } finally {
      clearTimeout(timer);
    }
  }

  // DSM's own web API, with the session of the signed-in administrator.
  async function dsm(apiName, method, version, params) {
    const body = new URLSearchParams({ api: apiName, method: method, version: String(version) });
    for (const [k, v] of Object.entries(params || {})) body.set(k, JSON.stringify(v));
    const res = await fetch("/webapi/entry.cgi", {
      method: "POST", credentials: "same-origin", body: body,
      headers: { "X-SYNO-TOKEN": synoToken() }
    });
    return res.json();
  }

  function errText(answer) {
    const code = (answer && answer.error) || "unknown";
    const text = t("err." + code);
    const message = text === "err." + code ? t("err.unknown") : text;
    return answer && answer.detail ? message + " (" + answer.detail + ")" : message;
  }

  // ---------------------------------------------------------------------------
  // State
  // ---------------------------------------------------------------------------

  const S = {
    tab: "overview",
    data: null,
    wizard: null,
    settings: null,
    expose: null,
    center: null,
    reading: false
  };

  const KINDS = ["forgejo-releases", "github-releases", "forgejo-packages", "directory"];
  const RELEASES = { "forgejo-releases": true, "github-releases": true };

  function clone(x) { return JSON.parse(JSON.stringify(x)); }

  function blankSource() {
    return { id: "", kind: "forgejo-releases", url: "", repos: [], owner: "", path: "", prereleases: false, exclude_versions: [] };
  }

  // mode "first": nothing set up yet; "add": a further source; "edit": source number `index`.
  function openWizard(mode, index) {
    const d = S.data;
    const s = clone(d.settings);
    if (mode === "first") { s.private = true; s.beta = "channel"; }
    if (!s.beta) s.beta = "channel";
    if (!s.max_age || s.max_age === "off") s.max_age = s.max_age || "1h";
    const src = mode === "edit" ? clone(d.settings.sources[index]) : blankSource();
    src.repos = src.repos || [];
    src.exclude_versions = src.exclude_versions || [];
    // The configuration keeps only the repositories; their owner is a good guess.
    if (src.kind === "github-releases" && !src.owner && src.repos.length) src.owner = src.repos[0].split("/")[0];
    S.wizard = {
      mode: mode, index: index, step: mode === "edit" ? 2 : 1, src: src, s: s,
      token: "", repos: null, files: null, busy: false, error: null, note: null, limited: null, newRepo: ""
    };
    S.tab = "sources";
    S.expose = null;
    render();
  }

  function hasToken(src) {
    const d = S.data;
    if (S.wizard && S.wizard.mode === "first") return !!d.token_set;
    return !!(src.id && d.tokens_set && d.tokens_set[src.id]);
  }

  // Saves all settings; `holder.busy` shows progress. Returns whether it worked.
  async function saveSettings(settings, holder, onError) {
    holder.busy = true; refresh();
    const answer = await api("save", { settings: settings });
    if (answer.ok) centerMark("pending");
    holder.busy = false;
    if (!answer.ok) { onError(errText(answer)); return false; }
    toast(answer.restart_needed ? t("toast.saved_restart") : t("toast.saved"));
    await load();
    settle();
    return true;
  }

  async function load() {
    const answer = await api("state");
    if (!answer.ok) {
      fill(view(), el("div", { class: "card" },
        el("div", { class: "notice bad" }, el("div", {}, el("b", {}, t("err.title")), errText(answer)))));
      return false;
    }
    S.data = answer;
    return true;
  }

  function view() { return document.getElementById("view"); }

  // ---------------------------------------------------------------------------
  // Frame: tabs, health, theme
  // ---------------------------------------------------------------------------

  function renderTabs() {
    const tabs = [["overview", t("tab.overview")], ["sources", t("tab.sources")]];
    if (S.data && S.data.configured) tabs.push(["settings", t("tab.settings")]);
    tabs.push(["log", t("tab.log")]);
    fill(document.getElementById("tabs"), tabs.map(([id, label]) => el("button", {
      type: "button", class: "tab", role: "tab", "aria-selected": String(S.tab === id),
      onclick: () => go(id)
    }, label)));
  }

  function renderHealth() {
    const pill = document.getElementById("health");
    const d = S.data;
    if (!d) { pill.hidden = true; return; }
    const failing = ((d.status && d.status.sources) || []).some((s) => s.error);
    let cls = "pill", text = t("health.ok");
    if (!d.configured) { cls = "pill warn"; text = t("health.setup"); }
    else if (failing) { cls = "pill bad"; text = t("health.source"); }
    pill.className = cls;
    pill.textContent = text;
    pill.hidden = false;
  }

  const THEME_ICONS = {
    auto: '<svg viewBox="0 0 24 24"><path d="M12 3a9 9 0 1 0 0 18V3z"/><path d="M12 3a9 9 0 0 1 0 18" fill="none" stroke="currentColor" stroke-width="2"/></svg>',
    light: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="4.5"/><path d="M12 1.5v3M12 19.5v3M1.5 12h3M19.5 12h3M4.2 4.2l2.1 2.1M17.7 17.7l2.1 2.1M4.2 19.8l2.1-2.1M17.7 6.3l2.1-2.1" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>',
    dark: '<svg viewBox="0 0 24 24"><path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z"/></svg>'
  };

  function renderThemeButton() {
    const btn = document.getElementById("theme");
    const pref = window.spkfeedTheme.get();
    btn.replaceChildren(svg(THEME_ICONS[pref]));
    btn.title = t("theme." + pref);
    btn.setAttribute("aria-label", t("theme." + pref));
    btn.onclick = () => {
      const next = { auto: "light", light: "dark", dark: "auto" }[pref];
      window.spkfeedTheme.set(next);
      renderThemeButton();
    };
  }

  async function go(tab) {
    S.tab = tab;
    S.expose = null;
    S.wizard = null;
    if (tab === "sources" && !S.data.configured) { openWizard("first"); return; }
    if (tab === "settings") S.settings = { s: clone(S.data.settings), busy: false, error: null };
    render();
  }

  function render() {
    renderTabs();
    renderHealth();
    refresh();
  }

  // Draws the current view again, keeping what is being edited.
  function refresh() {
    if (S.tab === "overview") renderOverview();
    else if (S.tab === "sources") { if (S.wizard) renderWizard(); else renderSources(); }
    else if (S.tab === "settings") renderSettings();
    else renderLog();
  }

  // ---------------------------------------------------------------------------
  // Overview
  // ---------------------------------------------------------------------------

  function addresses() {
    const d = S.data;
    const path = d.feed_path;
    const list = [];
    for (const url of d.settings.public_urls || []) {
      list.push({ label: t("addr.internet"), url: url.replace(/\/+$/, "") + path });
    }
    list.push({ label: t("addr.lan"), url: location.protocol.replace("https", "http") + "//" + location.hostname + ":" + d.settings.port + path });
    return list;
  }

  function addressRow(item) {
    const secretAt = item.url.indexOf("/private/");
    const code = secretAt >= 0
      ? el("code", {}, item.url.slice(0, secretAt + 9), el("span", { class: "secret" }, item.url.slice(secretAt + 9)))
      : el("code", {}, item.url);
    return el("div", { class: "address" },
      el("span", { class: "label" }, item.label), code,
      button(t("btn.copy"), { kind: "ghost", extra: "copy", onclick: () => copy(item.url) }));
  }

  // ---------------------------------------------------------------------------
  // Package Center of this NAS: it keeps its own list of sources and remembers
  // what they answered, so it has to be told about changes.
  // ---------------------------------------------------------------------------

  const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

  // What Package Center last read, so that it is asked to read again only when needed.
  function centerMark(value) {
    try {
      if (value === undefined) return localStorage.getItem("spkfeed.center");
      localStorage.setItem("spkfeed.center", String(value));
    } catch (e) { /* no storage: it is read again once more often */ }
    return null;
  }

  function changedMark() { return String((S.data.status && S.data.status.changed) || 0); }

  // "current", "old" (an address of SPK Feed that no longer works) or null (another source).
  function feedState(address) {
    const d = S.data;
    let url;
    try { url = new URL(address); } catch (e) { return null; }
    const port = String(d.settings.port);
    const here = ["127.0.0.1", "localhost", "[::1]", location.hostname].includes(url.hostname) && url.port === port;
    const named = (d.settings.public_urls || []).some((u) => {
      try { return new URL(u).host === url.host; } catch (e) { return false; }
    });
    const path = url.pathname.replace(/\/+$/, "");
    const secret = /\/private\/[^/]+$/.test(path);
    if (d.settings.private) {
      if (secret && path.endsWith(d.feed_path)) return "current";
      return (here || named) && (secret || path === "") ? "old" : null;
    }
    if (!here && !named) return null;
    return secret ? "old" : "current";
  }

  // Fills S.center; null when DSM does not say (then nothing is claimed).
  async function checkCenter() {
    try {
      const [listed, setting] = await Promise.all([
        dsm("SYNO.Core.Package.Feed", "list", 1, {}),
        dsm("SYNO.Core.Package.Setting", "get", 1, {})
      ]);
      if (!listed || !listed.success) throw new Error("dsm");
      const feeds = (listed.data && listed.data.items) || [];
      const channel = setting && setting.success && setting.data ? setting.data.update_channel : undefined;
      S.center = {
        current: feeds.filter((f) => feedState(f.feed) === "current"),
        old: feeds.filter((f) => feedState(f.feed) === "old"),
        beta: channel === undefined ? null : channel === true || channel === "beta"
      };
    } catch (e) {
      S.center = null;
    }
    return S.center;
  }

  // Makes Package Center ask its sources again. It would otherwise keep
  // showing what they answered before a change.
  async function reloadCenter() {
    const mark = changedMark();
    try {
      const answer = await dsm("SYNO.Core.Package.Server", "list", 2, { blforcereload: true, blloadothers: true });
      if (!answer || !answer.success) return false;
      centerMark(mark);
      return true;
    } catch (e) {
      return false;
    }
  }

  function showAgain() {
    renderHealth();
    if (!S.wizard && !S.expose && (S.tab === "overview" || S.tab === "sources")) refresh();
  }

  // After a change: the service reads its sources, which can take a while.
  // Follows it for a minute and hands every new state to Package Center.
  let settling = 0;
  async function settle() {
    const run = ++settling;
    let seen = null;
    for (const pause of [4, 4, 7, 10, 15, 20]) {
      await sleep(pause * 1000);
      if (run !== settling) return;
      const answer = await api("state");
      if (run !== settling) return;
      if (!answer.ok) continue;
      S.data = answer;
      const first = seen === null;
      if (!first && seen === changedMark()) continue;
      seen = changedMark();
      await checkCenter();
      if (run !== settling) return;
      showAgain();
      if (S.center && S.center.current.length) await reloadCenter();
    }
  }

  // Package Center refuses a name it already has.
  async function freeName(wanted) {
    const listed = await dsm("SYNO.Core.Package.Feed", "list", 1, {});
    const names = new Set(((listed && listed.data && listed.data.items) || []).map((f) => f.name));
    let name = wanted;
    for (let n = 2; names.has(name); n++) name = wanted + " " + n;
    return name;
  }

  async function addFeed(wanted, url, tries) {
    const name = await freeName(wanted || "SPK Feed");
    for (let i = 0; i < tries; i++) {
      if (i) await sleep(1500);
      // Package Center asks the address before it accepts it.
      const added = await dsm("SYNO.Core.Package.Feed", "add", 1,
        { list: JSON.stringify({ name: name, feed: url }) });
      if (added && added.success) return true;
    }
    return false;
  }

  async function addToPackageCenter(btn) {
    const d = S.data;
    btn.disabled = true;
    try {
      await checkCenter();
      if (S.center && S.center.current.length) {
        toast(t("toast.already_added"));
      } else if (await addFeed("SPK Feed", "http://127.0.0.1:" + d.settings.port + d.feed_path, 2)) {
        toast(t("toast.added"));
        await checkCenter();
        await reloadCenter();
      } else {
        toast(t("err.center_add"), true);
      }
    } catch (e) {
      toast(t("err.dsm"), true);
    } finally {
      btn.disabled = false;
      showAgain();
    }
  }

  // Replaces addresses that no longer work. Returns whether all were accepted.
  async function replaceOld() {
    await checkCenter();
    if (!S.center) return false;
    const d = S.data, old = S.center.old;
    if (!old.length) return true;
    const known = new Set(S.center.current.map((f) => f.feed));
    const removed = await dsm("SYNO.Core.Package.Feed", "delete", 1, { list: JSON.stringify(old.map((f) => f.feed)) });
    if (!removed || !removed.success) return false;
    let all = true;
    for (const f of old) {
      const base = f.feed.replace(/\/+$/, "").replace(/\/private\/[^/]+$/, "");
      const url = base + d.feed_path;
      if (known.has(url)) continue;
      known.add(url);
      if (!await addFeed(f.name, url, 6)) all = false;
    }
    await checkCenter();
    if (S.center && S.center.current.length) await reloadCenter();
    return all;
  }

  async function replaceOldAddress(btn) {
    btn.disabled = true;
    btn.textContent = t("btn.working");
    let ok = false;
    try { ok = await replaceOld(); } catch (e) { ok = false; }
    toast(t(ok ? "toast.center_replaced" : "err.center_add"), !ok);
    showAgain();
  }

  async function refreshCenter(btn) {
    btn.disabled = true;
    btn.textContent = t("btn.working");
    const ok = await reloadCenter();
    toast(t(ok ? "toast.center_fresh" : "err.dsm"), !ok);
    showAgain();
  }

  // Reads all sources at once and waits until the service says it is done.
  async function refreshIndex() {
    if (S.reading) return;
    const versions = () => ((S.data.status && S.data.status.packages) || []).map((p) => p.source + " " + p.package + " " + p.version + " " + p.archs);
    const known = new Set(versions());
    S.reading = true;
    showAgain();
    let done = false, problem = null;
    const asked = await api("refresh");
    if (!asked.ok) problem = errText(asked);
    for (let i = 0; !problem && !done && i < 120; i++) {
      await sleep(1000);
      const answer = await api("state");
      if (!answer.ok) continue;
      S.data = answer;
      done = !!answer.status && answer.status.answered === asked.request;
    }
    if (done) {
      await checkCenter();
      if (S.center && S.center.current.length) await reloadCenter();
    }
    S.reading = false;
    showAgain();
    if (problem) { toast(problem, true); return; }
    if (!done) { toast(t("toast.index_slow")); return; }
    if ((S.data.status.sources || []).some((x) => x.error)) { toast(t("toast.index_failed"), true); return; }
    const fresh = versions().filter((v) => !known.has(v)).length;
    toast(fresh === 0 ? t("toast.index_same") : fresh === 1 ? t("toast.index_one") : t("toast.index_new", { n: fresh }));
  }

  async function alwaysOfferBeta(btn) {
    btn.disabled = true;
    const settings = clone(S.data.settings);
    settings.beta = "always";
    await saveSettings(settings, { busy: false }, (err) => toast(err, true));
    render();
  }

  async function renewAddress(btn) {
    if (!window.confirm(t("renew.confirm"))) return;
    btn.disabled = true;
    btn.textContent = t("btn.working");
    const answer = await api("renew_secret");
    if (!answer.ok) {
      toast(errText(answer), true);
      renderSettings();
      return;
    }
    centerMark("pending");
    await load();
    let ok = false;
    try { ok = await replaceOld(); } catch (e) { ok = false; }
    toast(t(ok ? "toast.renewed" : "err.center_add"), !ok);
    go("overview");
  }

  // What keeps updates from this NAS, each with a button that fixes it.
  function centerNotices(groups) {
    const c = S.center, d = S.data;
    if (!c) return [];
    const note = (title, text, label, action) => el("div", { class: "notice" },
      el("div", { style: "flex:1" }, el("b", {}, title), text),
      button(label, { extra: "small", onclick: (e) => action(e.currentTarget) }));
    const list = [];
    if (c.old.length) list.push(note(t("center.old_title"), t("center.old"), t("center.replace"), replaceOldAddress));
    else if (!c.current.length) list.push(note(t("center.missing_title"), t("center.missing"), t("btn.add_here"), addToPackageCenter));
    const held = d.settings.beta === "channel" && c.beta === false ? groups.filter((g) => g.newest.beta) : [];
    if (held.length) {
      const names = held.map((g) => g.newest.name || g.package);
      list.push(note(t("center.beta_title"),
        t("center.beta", { list: names.slice(0, 5).join(", ") + (names.length > 5 ? " …" : "") }),
        t("center.beta_fix"), alwaysOfferBeta));
    }
    return list;
  }

  // ---------------------------------------------------------------------------
  // Reach from outside: DSM reverse proxy here, DNS and router in Advanced DNS
  // ---------------------------------------------------------------------------

  const ADVANCED_DNS = { app: "SYNO.SDS.AdvancedDNS.Application", id: "AdvancedDNS", min: "0.3.0-0019" };
  const HOSTNAME = /^(?=.{1,253}$)(?!-)[a-z0-9-]{1,63}(?<!-)(\.(?!-)[a-z0-9-]{1,63}(?<!-))+$/;

  function hostOf(url) {
    try { return new URL(url).hostname; } catch (e) { return ""; }
  }

  // "ok" (installed and new enough), "old", "missing" or "unknown".
  async function advancedDnsState() {
    let known = false;
    try { known = !!window.parent.SYNO.SDS.Config.FnMap[ADVANCED_DNS.app]; } catch (e) { known = false; }
    try {
      const listed = await dsm("SYNO.Core.Package", "list", 2, {});
      const pkgs = (listed && listed.data && listed.data.packages) || [];
      const p = pkgs.find((x) => x.id === ADVANCED_DNS.id);
      if (!p) return "missing";
      if (compareVersions(p.version, ADVANCED_DNS.min) < 0) return "old";
      return known ? "ok" : "unknown";
    } catch (e) {
      return known ? "ok" : "unknown";
    }
  }

  async function openExpose() {
    const d = S.data;
    const first = (d.settings.public_urls || []).map(hostOf).find((h) => h && h !== "localhost");
    S.expose = { name: first || "", busy: false, error: null, dns: "checking" };
    renderOverview();
    S.expose.dns = await advancedDnsState();
    if (S.expose && S.tab === "overview") renderOverview();
  }

  async function reverseProxy(name, port) {
    const listed = await dsm("SYNO.Core.AppPortal.ReverseProxy", "list", 1, {});
    if (!listed || !listed.success) throw new Error("dsm");
    const same = (listed.data.entries || []).find((e) => e.frontend && e.frontend.fqdn === name && e.frontend.port === 443);
    if (same) {
      const b = same.backend || {};
      const ours = (b.fqdn === "localhost" || b.fqdn === "127.0.0.1") && b.port === port;
      if (!ours) throw new Error("taken");
      return "kept";
    }
    const created = await dsm("SYNO.Core.AppPortal.ReverseProxy", "create", 1, { entry: {
      description: "SPK Feed",
      proxy_connect_timeout: 60, proxy_read_timeout: 60, proxy_send_timeout: 60,
      proxy_http_version: 1, proxy_intercept_errors: false,
      frontend: { acl: null, fqdn: name, port: 443, protocol: 1, https: { hsts: false } },
      backend: { fqdn: "localhost", port: port, protocol: 0 },
      customize_headers: []
    } });
    if (!created || !created.success) throw new Error("dsm");
    return "created";
  }

  async function runExpose() {
    const x = S.expose, d = S.data;
    const name = x.name.trim().toLowerCase().replace(/\.$/, "");
    if (!HOSTNAME.test(name)) {
      x.error = t("expose.bad_name");
      renderOverview();
      return;
    }
    x.name = name; x.busy = true; x.error = null; renderOverview();
    try {
      await reverseProxy(name, d.settings.port);
    } catch (e) {
      x.busy = false;
      x.error = t(e.message === "taken" ? "expose.taken" : "expose.proxy_failed");
      renderOverview();
      return;
    }
    const s = JSON.parse(JSON.stringify(d.settings));
    const url = "https://" + name;
    s.public_urls = [url].concat((s.public_urls || []).filter((u) => u.replace(/\/+$/, "") !== url));
    if (!(s.trusted_proxies || []).includes("127.0.0.1/32")) s.trusted_proxies = (s.trusted_proxies || []).concat("127.0.0.1/32");
    const saved = await api("save", { settings: s, token: null });
    x.busy = false;
    if (!saved.ok) {
      x.error = errText(saved);
      renderOverview();
      return;
    }
    if (x.dns === "ok") {
      try {
        window.parent.SYNO.SDS.AppLaunch(ADVANCED_DNS.app, { action: "expose", name: name, https_port: 443, requester: "SPK Feed" });
      } catch (e) {
        x.dns = "unknown";
      }
    }
    toast(t("expose.done"));
    await load();
    settle();
    S.expose = null;
    render();
  }

  function exposeCard() {
    const x = S.expose;
    const dnsText = {
      checking: t("expose.dns_checking"),
      ok: t("expose.dns_ok"),
      old: t("expose.dns_old"),
      missing: t("expose.dns_missing"),
      unknown: t("expose.dns_missing")
    }[x.dns];
    return el("section", { class: "card" },
      el("h2", {}, t("expose.title")),
      el("p", { class: "sub" }, t("expose.sub")),
      field(t("expose.name"),
        input({ type: "text", placeholder: "packages.example.com", spellcheck: "false", autocapitalize: "off" }, () => x.name, (v) => { x.name = v; }),
        t("expose.name_hint")),
      el("ol", { class: "plan" },
        el("li", {}, t("expose.step_proxy", { port: S.data.settings.port })),
        el("li", {}, t("expose.step_address")),
        el("li", {}, dnsText)),
      el("p", { class: "muted small" }, t("expose.cert_hint")),
      x.error ? el("div", { class: "notice bad" }, x.error) : null,
      el("div", { class: "actions" },
        button(x.busy ? t("expose.running") : t("expose.run"), { kind: "primary", disabled: x.busy || x.dns === "checking", onclick: runExpose }),
        button(t("btn.cancel"), { kind: "ghost", disabled: x.busy, onclick: () => { S.expose = null; renderOverview(); } })));
  }

  function groupPackages(list) {
    const by = new Map();
    for (const p of list) {
      if (!by.has(p.package)) by.set(p.package, []);
      by.get(p.package).push(p);
    }
    const groups = [];
    for (const [name, versions] of by) {
      versions.sort((a, b) => compareVersions(b.version, a.version));
      const archs = new Set();
      for (const v of versions) for (const a of v.archs || []) archs.add(a);
      groups.push({ package: name, newest: versions[0], count: versions.length, archs: [...archs] });
    }
    groups.sort((a, b) => a.newest.name.localeCompare(b.newest.name));
    return groups;
  }

  function compareVersions(a, b) {
    const pa = String(a).split(/[.-]/), pb = String(b).split(/[.-]/);
    for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
      const x = pa[i] || "0", y = pb[i] || "0";
      const nx = Number(x), ny = Number(y);
      const c = !isNaN(nx) && !isNaN(ny) ? nx - ny : x.localeCompare(y);
      if (c) return c;
    }
    return 0;
  }

  function renderOverview() {
    const d = S.data;
    const status = d.status || { packages: [], sources: [], left_out: [] };
    if (!d.configured) {
      fill(view(), el("div", { class: "stack" },
        el("section", { class: "hero" }, svg(WAVES, "waves"),
          el("h1", {}, t("welcome.title")),
          el("p", {}, t("welcome.text")),
          el("div", { class: "actions" }, button(t("welcome.start"), { kind: "primary", onclick: () => openWizard("first") }))),
        el("div", { class: "grid-3" },
          [1, 2, 3].map((n) => el("div", { class: "card" },
            el("h2", {}, t("welcome.p" + n + "_title")), el("p", { class: "sub" }, t("welcome.p" + n)))))));
      return;
    }
    const groups = groupPackages(status.packages || []);
    const errors = (status.sources || []).filter((s) => s.error);
    const c = S.center;
    // Without an answer from DSM the button stays; a missing entry has its own notice.
    const centerBtn = !c
      ? button(t("btn.add_here"), { kind: "ghost", onclick: (e) => addToPackageCenter(e.currentTarget) })
      : c.current.length ? button(t("btn.center_refresh"), { kind: "ghost", onclick: (e) => refreshCenter(e.currentTarget) }) : null;
    fill(view(), el("div", { class: "stack" },
      el("section", { class: "hero" }, svg(WAVES, "waves"),
        el("h1", {}, t("hero.title")),
        el("p", {}, d.settings.private ? t("hero.private") : t("hero.public")),
        addresses().map(addressRow),
        el("div", { class: "actions" },
          button(S.reading ? t("btn.index_running") : t("btn.index_refresh"), { kind: "ghost", disabled: S.reading, onclick: refreshIndex }),
          centerBtn,
          S.expose ? null : button(t("btn.expose"), { kind: "ghost", onclick: openExpose }),
          button(t("btn.settings"), { kind: "ghost", onclick: () => go("settings") }))),
      S.expose ? exposeCard() : null,
      centerNotices(groups),
      errors.map((e) => el("div", { class: "notice bad" },
        el("div", {}, el("b", {}, t("notice.source_failed")), e.error))),
      (status.sources || []).filter((st) => (st.prereleases_left_out || []).length).map((st) => {
        const i = (d.settings.sources || []).findIndex((src) => src.id === st.id);
        return i < 0 ? null : preNotice(i, st.prereleases_left_out);
      }),
      el("div", { class: "grid-3" },
        stat(groups.length, t("stat.packages")),
        stat((status.packages || []).length, t("stat.files")),
        stat(status.changed ? fmtDate(status.changed) : "–", t("stat.changed"))),
      el("section", { class: "card" },
        el("h2", {}, t("packages.title")),
        el("p", { class: "sub" }, t("packages.sub")),
        groups.length
          ? el("div", { class: "packages" }, groups.map(packageRow))
          : el("div", { class: "empty" }, el("strong", {}, t("packages.empty")), t("packages.empty_hint"))),
      (status.left_out || []).length
        ? el("section", { class: "card" },
          el("h2", {}, t("left_out.title")),
          el("p", { class: "sub" }, t("left_out.sub")),
          el("div", { class: "chips" }, status.left_out.map((p) => el("span", { class: "chip" }, p.package + " " + p.version))))
        : null,
      el("p", { class: "muted small" }, t("footer.version", { version: d.version }))));
  }

  function stat(value, label) {
    return el("div", { class: "card stat" }, el("span", { class: "value" }, value), el("span", { class: "label" }, label));
  }

  function packageRow(g) {
    const n = g.newest;
    return el("div", { class: "package" },
      el("div", { class: "glyph", "aria-hidden": "true" }, (n.name || g.package).slice(0, 1).toUpperCase()),
      el("div", {},
        el("div", { class: "name" }, n.name || g.package),
        el("div", { class: "meta" }, g.count > 1 ? t("packages.versions", { n: g.count }) : t("packages.one_version"))),
      el("div", { class: "right" },
        n.beta ? el("span", { class: "tag beta" }, "BETA") : null,
        g.archs.slice(0, 3).map((a) => el("span", { class: "tag" }, a)),
        el("span", { class: "tag version" }, n.version)));
  }

  // ---------------------------------------------------------------------------
  // Sources
  // ---------------------------------------------------------------------------

  function sourceWhere(src) {
    if (src.kind === "directory") return src.path;
    if (src.kind === "github-releases") return src.url || "github.com";
    if (src.kind === "forgejo-packages") return src.url + " · " + src.owner;
    return src.url;
  }

  function renderSources() {
    const d = S.data;
    const states = new Map(((d.status && d.status.sources) || []).map((st) => [st.id, st]));
    const list = d.settings.sources || [];
    fill(view(), el("section", { class: "card" },
      el("div", { class: "row" }, el("h2", {}, t("sources.title")), el("span", { style: "flex:1" }),
        button(t("sources.add"), { kind: "primary", extra: "small", onclick: () => openWizard("add") })),
      el("p", { class: "sub" }, t("sources.sub")),
      list.length
        ? el("div", { class: "sources" }, list.map((src, i) => sourceRow(src, i, states.get(src.id))))
        : el("div", { class: "empty" }, t("sources.empty"))));
  }

  function sourceRow(src, i, st) {
    const pre = (st && st.prereleases_left_out) || [];
    return el("div", { class: "source" },
      el("div", { class: "source-head" },
        el("div", { class: "what" },
          el("div", { class: "name" }, t("kind." + src.kind)),
          el("div", { class: "meta" }, sourceWhere(src))),
        el("div", { class: "right" },
          RELEASES[src.kind] && src.prereleases ? el("span", { class: "tag" }, t("sources.with_pre")) : null,
          src.kind !== "directory" && S.data.tokens_set && S.data.tokens_set[src.id] ? el("span", { class: "tag" }, t("sources.token")) : null,
          button(t("btn.edit"), { extra: "small", onclick: () => openWizard("edit", i) }),
          button(t("btn.remove"), { extra: "small", onclick: () => deleteSource(i) }))),
      (src.repos || []).length ? el("div", { class: "chips" }, src.repos.map((r) => el("span", { class: "chip plain" }, r))) : null,
      st && st.error ? el("div", { class: "notice bad" }, el("div", {}, el("b", {}, t("notice.source_failed")), st.error)) : null,
      pre.length ? preNotice(i, pre) : null);
  }

  // Releases with SPK files that a source leaves out only because they are pre-releases.
  function preNotice(i, pre) {
    // "owner/repo tag", newest tags first
    const tag = (x) => x.slice(x.lastIndexOf(" ") + 1).replace(/^v/i, "");
    const sorted = pre.slice().sort((a, b) => compareVersions(tag(b), tag(a)));
    const list = sorted.slice(0, 5).join(", ") + (pre.length > 5 ? " …" : "");
    return el("div", { class: "notice" },
      el("div", { style: "flex:1" }, el("b", {}, t("pre.title", { n: pre.length })), t("pre.text", { list: list })),
      button(t("pre.enable"), { extra: "small", onclick: (e) => enablePrereleases(i, e.currentTarget) }));
  }

  async function enablePrereleases(i, btn) {
    btn.disabled = true;
    const settings = clone(S.data.settings);
    settings.sources[i].prereleases = true;
    await saveSettings(settings, { busy: false }, (err) => toast(err, true));
    render();
  }

  async function deleteSource(i) {
    const list = S.data.settings.sources || [];
    if (list.length <= 1) { toast(t("sources.last"), true); return; }
    const what = t("kind." + list[i].kind) + " (" + sourceWhere(list[i]) + ")";
    if (!window.confirm(t("sources.confirm_delete", { what: what }))) return;
    const settings = clone(S.data.settings);
    settings.sources.splice(i, 1);
    await saveSettings(settings, { busy: false }, (err) => toast(err, true));
    render();
  }

  // ---------------------------------------------------------------------------
  // Assistant for one source
  // ---------------------------------------------------------------------------

  function renderWizard() {
    const w = S.wizard;
    const steps = [t("step.source"), t("step.connection"), t("step.options")];
    const body = w.step === 1 ? stepSource() : w.step === 2 ? stepConnection() : stepOptions();
    const title = w.mode === "add" ? t("wizard.add") : w.mode === "edit" ? t("wizard.edit") : null;
    fill(view(), el("section", { class: "card" },
      title ? el("h2", { class: "wizard-title" }, title) : null,
      el("div", { class: "steps" }, steps.map((label, i) => el("div", {
        class: "step" + (w.step === i + 1 ? " active" : "") + (w.step > i + 1 ? " done" : "")
      }, el("span", { class: "num" }, i + 1), label))),
      body,
      w.error ? el("div", { class: "notice bad" }, el("div", {}, el("b", {}, t("err.title")), w.error)) : null,
      el("div", { class: "footer-actions" },
        el("div", { class: "row" },
          w.step > 1 ? button(t("btn.back"), { onclick: () => { w.step--; w.error = null; renderWizard(); } }) : null,
          w.mode !== "first" ? button(t("btn.cancel"), { kind: "ghost", disabled: w.busy, onclick: () => { S.wizard = null; render(); } }) : null),
        w.step < 3
          ? button(t("btn.next"), { kind: "primary", onclick: next })
          : button(w.busy ? t("btn.saving") : t("btn.save"), { kind: "primary", disabled: w.busy, onclick: saveWizard }))));
  }

  function next() {
    const w = S.wizard;
    w.error = null;
    if (w.step === 2) {
      const s = w.src;
      if (s.kind !== "directory" && s.kind !== "github-releases" && !/^https?:\/\/[^\s/]+/.test(s.url || "")) {
        w.error = t("err.bad_url");
      } else if (RELEASES[s.kind] && !(s.repos || []).length) {
        w.error = t("err.no_repos");
      } else if (s.kind === "forgejo-packages" && !s.owner) {
        w.error = t("err.owner_needed");
      } else if (s.kind === "directory" && !s.path) {
        w.error = t("err.no_path");
      }
      if (w.error) { renderWizard(); return; }
    }
    w.step++;
    renderWizard();
  }

  function stepSource() {
    const w = S.wizard;
    return el("div", {},
      el("h2", {}, t("source.title")),
      el("p", { class: "sub" }, t("source.sub")),
      el("div", { class: "choices" }, KINDS.map((k) => el("button", {
        type: "button", class: "choice", "aria-pressed": String(w.src.kind === k),
        onclick: () => { if (w.src.kind !== k) { w.src.kind = k; w.repos = null; w.limited = null; w.note = null; } renderWizard(); }
      }, el("b", {}, t("kind." + k)), el("span", {}, t("kind." + k + ".hint"))))));
  }

  function input(attrs, get, set) {
    return el("input", Object.assign({ value: get() || "", oninput: (e) => set(e.target.value) }, attrs));
  }

  function field(label, control, hint) {
    return el("div", { class: "field" }, el("label", {}, label), control, hint ? el("span", { class: "hint" }, hint) : null);
  }

  function stepConnection() {
    const w = S.wizard, s = w.src;
    const parts = [el("h2", {}, t("conn.title")), el("p", { class: "sub" }, t("conn.sub." + s.kind))];
    if (s.kind === "directory") {
      parts.push(field(t("conn.path"), input({ type: "text", placeholder: "/volume1/packages" }, () => s.path, (v) => { s.path = v.trim(); }), t("conn.path_hint")));
    } else {
      if (s.kind === "github-releases") {
        parts.push(field(t("conn.owner"), input({ type: "text", placeholder: "octocat" }, () => s.owner, (v) => { s.owner = v.trim(); }), t("conn.owner_hint_github")));
      } else {
        parts.push(field(t("conn.url"), input({ type: "url", placeholder: "https://git.example.com" }, () => s.url, (v) => { s.url = v.trim(); }), t("conn.url_hint")));
      }
      if (s.kind === "forgejo-packages") {
        parts.push(field(t("conn.owner"), input({ type: "text" }, () => s.owner, (v) => { s.owner = v.trim(); }), t("conn.owner_hint")));
      }
      parts.push(field(t("conn.token"),
        input({ type: "password", autocomplete: "off", placeholder: hasToken(s) ? t("conn.token_kept") : "" }, () => w.token, (v) => { w.token = v; }),
        t("conn.token_hint." + (s.kind === "github-releases" ? "github" : "forgejo"))));
    }
    parts.push(el("div", { class: "row check" },
      button(w.busy ? t("btn.checking") : t("btn.check"), { kind: "secondary", disabled: w.busy, onclick: discover }),
      w.busy ? el("span", { class: "spinner" }) : null));
    if (s.kind === "directory" && w.files !== null) {
      parts.push(el("div", { class: "notice good" }, el("div", {}, t("conn.files", { n: w.files }))));
    }
    if (w.limited) {
      parts.push(el("div", { class: "notice" }, el("div", {}, el("b", {}, t("conn.rate_limited_title")),
        t("conn.rate_limited") + (w.limited.reset ? " " + t("conn.rate_again", { time: fmtTime(w.limited.reset) }) : ""))));
    }
    if (w.note) parts.push(el("div", { class: "notice good" }, el("div", {}, w.note)));
    if (RELEASES[s.kind]) parts.push(repoPicker());
    return el("div", {}, parts);
  }

  function fmtTime(epoch) {
    try { return new Date(epoch * 1000).toLocaleTimeString(I18N.lang, { hour: "2-digit", minute: "2-digit" }); } catch (e) { return ""; }
  }

  // Repositories with SPK files only in pre-releases need pre-releases switched on.
  function checkPrereleases() {
    const w = S.wizard, s = w.src;
    if (!w.repos || s.prereleases) return;
    const chosen = new Set(s.repos || []);
    const pre = w.repos.filter((r) => r.prerelease_only && chosen.has(r.name)).map((r) => r.name);
    if (pre.length) {
      s.prereleases = true;
      w.note = t("repos.prerelease_on", { repos: pre.join(", ") });
    }
  }

  async function discover() {
    const w = S.wizard, s = w.src;
    w.busy = true; w.error = null; w.note = null; w.limited = null; renderWizard();
    const answer = await api("discover", { kind: s.kind, url: s.url, owner: s.owner, path: s.path, token: w.token || null, id: s.id || null });
    w.busy = false;
    if (!answer.ok && answer.error === "rate_limited") {
      const reset = Number(answer.detail);
      w.error = t("err.rate_limited") + (reset ? " " + t("conn.rate_again", { time: fmtTime(reset) }) : "");
    } else if (!answer.ok) {
      w.error = errText(answer);
    } else if (s.kind === "directory") {
      w.files = answer.files;
    } else {
      w.repos = answer.repos || [];
      if (answer.rate_limited) w.limited = { reset: answer.reset };
      if (!(s.repos || []).length) s.repos = w.repos.filter((r) => r.spk).map((r) => r.name);
      if (!w.repos.length) w.error = t("conn.no_repos");
      checkPrereleases();
    }
    renderWizard();
  }

  function repoPicker() {
    const w = S.wizard, s = w.src;
    const chosen = new Set(s.repos || []);
    const toggle = (name, on) => {
      if (on) chosen.add(name); else chosen.delete(name);
      s.repos = [...chosen];
      if (on) checkPrereleases();
    };
    const rows = [];
    if (w.repos) {
      const owners = [...new Set(w.repos.filter((r) => r.spk).map((r) => r.name.split("/")[0]))];
      if (owners.length) {
        rows.push(el("div", { class: "row" }, el("span", { class: "muted small" }, t("repos.all_of")),
          owners.map((o) => button(o + "/*", {
            extra: "small", onclick: () => { toggle(o + "/*", !chosen.has(o + "/*")); renderWizard(); }
          }))));
      }
      rows.push(el("div", { class: "repos" }, w.repos.map((r) => el("label", { class: "repo" + (r.spk ? " spk" : "") },
        el("input", { type: "checkbox", checked: chosen.has(r.name), onchange: (e) => { toggle(r.name, e.target.checked); renderWizard(); } }),
        el("span", {}, r.name),
        el("span", { class: "right" },
          r.spk ? el("span", { class: "tag beta" }, "SPK")
            : el("span", { class: "muted small" }, r.checked === false ? t("repos.not_checked") : t("repos.no_spk")),
          r.prerelease_only ? el("span", { class: "tag" }, t("repos.prerelease_only")) : null,
          r.latest ? el("span", { class: "tag" }, r.latest) : null)))));
    }
    const extra = el("div", { class: "row" },
      input({ type: "text", placeholder: "owner/name" }, () => w.newRepo, (v) => { w.newRepo = v.trim(); }),
      button(t("btn.add"), {
        extra: "small", onclick: () => {
          if (/^[\w.-]+\/(\*|[\w.-]+)$/.test(w.newRepo)) { toggle(w.newRepo, true); w.newRepo = ""; renderWizard(); }
          else toast(t("err.bad_repo"), true);
        }
      }));
    return el("div", { class: "field" },
      el("label", {}, t("repos.title")),
      rows,
      el("div", { class: "chips" }, [...chosen].map((name) => el("span", { class: "chip" }, name,
        el("button", { type: "button", "aria-label": t("btn.remove"), onclick: () => { toggle(name, false); renderWizard(); } }, "×")))),
      extra,
      el("span", { class: "hint" }, t("repos.hint")));
  }

  function chipEditor(label, list, placeholder, hint, check) {
    const box = { value: "" };
    return el("div", { class: "field" },
      el("label", {}, label),
      el("div", { class: "chips" }, list.map((v, i) => el("span", { class: "chip" }, v,
        el("button", { type: "button", "aria-label": t("btn.remove"), onclick: () => { list.splice(i, 1); refresh(); } }, "×")))),
      el("div", { class: "row" },
        input({ type: "text", placeholder: placeholder }, () => box.value, (v) => { box.value = v.trim(); }),
        button(t("btn.add"), {
          extra: "small", onclick: () => {
            if (!box.value) return;
            if (check && !check(box.value)) { toast(t("err.bad_entry"), true); return; }
            list.push(box.value); refresh();
          }
        })),
      hint ? el("span", { class: "hint" }, hint) : null);
  }

  function switchRow(label, hint, get, set) {
    return el("label", { class: "switch" },
      el("input", { type: "checkbox", checked: get(), onchange: (e) => set(e.target.checked) }),
      el("div", {}, el("b", {}, label), el("span", {}, hint)));
  }

  function stepOptions() {
    const w = S.wizard, src = w.src;
    const parts = [el("h2", {}, t("opt.title")), el("p", { class: "sub" }, w.mode === "first" ? t("opt.sub") : t("opt.source_sub"))];
    if (RELEASES[src.kind]) {
      parts.push(switchRow(t("opt.prereleases"), t("opt.prereleases_hint"), () => src.prereleases, (v) => { src.prereleases = v; }));
    }
    parts.push(chipEditor(t("opt.exclude"), src.exclude_versions, "AdvancedACME=0.1.9*", t("opt.exclude_hint"),
      (v) => /^[A-Za-z0-9._-]+=[A-Za-z0-9._+~-]+\*?$/.test(v)));
    if (w.mode === "first") parts.push(generalOptions(w.s));
    return el("div", {}, parts);
  }

  // Options of the whole feed, the same for all sources.
  function generalOptions(s) {
    s.public_urls = s.public_urls || [];
    s.trusted_proxies = s.trusted_proxies || [];
    return el("div", {},
      field(t("opt.beta"), el("div", { class: "segmented", role: "group" }, ["channel", "always", "never"].map((b) =>
        el("button", { type: "button", "aria-pressed": String(s.beta === b), onclick: () => { s.beta = b; refresh(); } }, t("beta." + b)))),
      t("beta." + s.beta + ".hint")),
      switchRow(t("opt.private"), t("opt.private_hint"), () => s.private, (v) => { s.private = v; }),
      chipEditor(t("opt.public"), s.public_urls, "https://packages.example.com", t("opt.public_hint"),
        (v) => /^https?:\/\/[^\s]+$/.test(v)),
      el("details", { class: "more" }, el("summary", {}, t("opt.more")),
        field(t("opt.port"), input({ type: "number", min: "1024", max: "65535" }, () => String(s.port || 8095), (v) => { s.port = Number(v) || 8095; }), t("opt.port_hint")),
        chipEditor(t("opt.proxies"), s.trusted_proxies, "127.0.0.1/32", t("opt.proxies_hint"), (v) => /^[0-9a-fA-F.:]+\/\d{1,3}$/.test(v)),
        field(t("opt.max_age"), input({ type: "text" }, () => s.max_age, (v) => { s.max_age = v.trim(); }), t("opt.max_age_hint"))));
  }

  async function saveWizard() {
    const w = S.wizard, d = S.data;
    const settings = w.mode === "first" ? clone(w.s) : clone(d.settings);
    const sources = w.mode === "first" ? [] : clone(d.settings.sources || []);
    const src = clone(w.src);
    src.token = w.token ? w.token : null;
    if (w.mode === "edit") sources[w.index] = src; else sources.push(src);
    settings.sources = sources;
    const ok = await saveSettings(settings, w, (err) => { w.error = err; renderWizard(); });
    if (!ok) return;
    const first = w.mode === "first";
    S.wizard = null;
    go(first ? "overview" : "sources");
  }

  // ---------------------------------------------------------------------------
  // Settings of the whole feed
  // ---------------------------------------------------------------------------

  function renderSettings() {
    const x = S.settings;
    fill(view(), el("section", { class: "card" },
      el("h2", {}, t("opt.title")),
      el("p", { class: "sub" }, t("opt.general_sub")),
      generalOptions(x.s),
      S.data.settings.private ? field(t("renew.title"),
        el("div", {}, button(t("renew.button"), { extra: "small", disabled: x.busy, onclick: (e) => renewAddress(e.currentTarget) })),
        t("renew.hint")) : null,
      x.error ? el("div", { class: "notice bad" }, el("div", {}, el("b", {}, t("err.title")), x.error)) : null,
      el("div", { class: "footer-actions" }, el("span"),
        button(x.busy ? t("btn.saving") : t("btn.save"), {
          kind: "primary", disabled: x.busy, onclick: async () => {
            x.error = null;
            const ok = await saveSettings(clone(x.s), x, (err) => { x.error = err; renderSettings(); });
            if (ok) go("overview");
          }
        }))));
  }

  // ---------------------------------------------------------------------------
  // Log
  // ---------------------------------------------------------------------------

  async function renderLog() {
    fill(view(), el("section", { class: "card" }, el("h2", {}, t("log.title")), el("span", { class: "spinner" })));
    const answer = await api("log");
    if (S.tab !== "log") return;
    const lines = (answer.ok && answer.lines) || [];
    fill(view(), el("section", { class: "card" },
      el("div", { class: "row" }, el("h2", {}, t("log.title")), el("span", { style: "flex:1" }),
        button(t("btn.refresh"), { extra: "small", onclick: renderLog })),
      el("p", { class: "sub" }, t("log.sub")),
      lines.length
        ? el("pre", { class: "log" }, lines.map((line) => {
          const level = (line.match(/\b(WARN|ERROR)\b/) || [])[1] || "";
          return el("div", { class: level }, line);
        }))
        : el("div", { class: "empty" }, t("log.empty"))));
  }

  // ---------------------------------------------------------------------------
  // Start
  // ---------------------------------------------------------------------------

  (async function start() {
    await loadTexts();
    renderThemeButton();
    if (await load()) {
      if (!S.data.configured) S.tab = "overview";
      render();
      if (!S.data.configured) return;
      await checkCenter();
      showAgain();
      // Something changed while this window was closed.
      if (S.center && S.center.current.length && centerMark() !== changedMark()) await reloadCenter();
    }
  })();
})();

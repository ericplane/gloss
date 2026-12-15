// The gloss site script: theme toggle, menu, copy buttons, table of contents and search.
(function () {
  "use strict";

  var doc = document;
  var html = doc.documentElement;
  var body = doc.body;
  var root = html.getAttribute("data-root") || "";

  function all(selector, scope) {
    return Array.prototype.slice.call((scope || doc).querySelectorAll(selector));
  }

  function listen(query, handler) {
    if (!query) return;
    if (query.addEventListener) query.addEventListener("change", handler);
    else if (query.addListener) query.addListener(handler);
  }

  var live = doc.createElement("div");
  live.className = "sr-only";
  live.setAttribute("aria-live", "polite");
  body.appendChild(live);
  var liveTimer;
  function announce(text, delay) {
    clearTimeout(liveTimer);
    liveTimer = setTimeout(function () {
      live.textContent = text;
    }, delay || 0);
  }

  // Theme: the page's first script picked one before paint; the button flips and stores it.
  var THEME_KEY = "gloss-theme";
  function storedTheme() {
    try {
      return localStorage.getItem(THEME_KEY);
    } catch (e) {
      return null;
    }
  }
  function showTheme() {
    var dark = html.getAttribute("data-theme") === "dark";
    all("[data-theme-toggle]").forEach(function (button) {
      button.setAttribute("aria-pressed", String(dark));
    });
  }
  all("[data-theme-toggle]").forEach(function (button) {
    button.addEventListener("click", function () {
      var next = html.getAttribute("data-theme") === "dark" ? "light" : "dark";
      html.setAttribute("data-theme", next);
      try {
        localStorage.setItem(THEME_KEY, next);
      } catch (e) {}
      showTheme();
    });
  });
  listen(window.matchMedia && matchMedia("(prefers-color-scheme: dark)"), function (event) {
    var saved = storedTheme();
    if (saved !== "light" && saved !== "dark") {
      html.setAttribute("data-theme", event.matches ? "dark" : "light");
      showTheme();
    }
  });
  showTheme();

  // The sidebar is a drawer on narrow screens.
  var menuButton = doc.querySelector("[data-menu-toggle]");
  var sidebar = doc.getElementById("sidebar");
  function menuOpen() {
    return body.classList.contains("menu-open");
  }
  function setMenu(open, returnFocus) {
    body.classList.toggle("menu-open", open);
    if (menuButton) menuButton.setAttribute("aria-expanded", String(open));
    if (open && sidebar) {
      var first = sidebar.querySelector(".sidebar-nav a[aria-current='page']") || sidebar.querySelector("a, summary");
      if (first) first.focus();
    } else if (returnFocus && menuButton) {
      menuButton.focus();
    }
  }
  if (menuButton) {
    menuButton.addEventListener("click", function () {
      setMenu(!menuOpen(), false);
    });
  }
  all("[data-menu-close]").forEach(function (element) {
    element.addEventListener("click", function () {
      setMenu(false, false);
    });
  });
  if (sidebar) {
    sidebar.addEventListener("click", function (event) {
      if (menuOpen() && event.target.closest && event.target.closest("a")) setMenu(false, false);
    });
  }
  listen(window.matchMedia && matchMedia("(max-width: 799px)"), function (event) {
    if (!event.matches && menuOpen()) setMenu(false, false);
  });

  // Show the current page in the sidebar.
  var sidebarInner = doc.querySelector(".sidebar-inner");
  var currentLink = sidebarInner && sidebarInner.querySelector(".sidebar-nav a[aria-current='page']");
  if (currentLink) {
    var linkBox = currentLink.getBoundingClientRect();
    var innerBox = sidebarInner.getBoundingClientRect();
    if (linkBox.top < innerBox.top || linkBox.bottom > innerBox.bottom - 24) {
      sidebarInner.scrollTop += linkBox.top - innerBox.top - innerBox.height / 3;
    }
  }

  // Copy buttons on code blocks.
  var COPY_ICONS =
    '<svg class="icon-copy" viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h8"/></svg>' +
    '<svg class="icon-check" viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7.5"/></svg>';
  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) return navigator.clipboard.writeText(text);
    return new Promise(function (resolve, reject) {
      var area = doc.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.opacity = "0";
      body.appendChild(area);
      area.select();
      var done = false;
      try {
        done = doc.execCommand("copy");
      } catch (e) {}
      body.removeChild(area);
      if (done) resolve();
      else reject(new Error("copy failed"));
    });
  }
  all(".code-block").forEach(function (block) {
    var pre = block.querySelector("pre");
    if (!pre) return;
    var button = doc.createElement("button");
    button.type = "button";
    button.className = "copy-button";
    button.setAttribute("aria-label", "Copy code");
    button.innerHTML = COPY_ICONS;
    var timer;
    button.addEventListener("click", function () {
      copyText(pre.textContent).then(
        function () {
          button.focus();
          button.classList.add("copied");
          announce("Copied");
          clearTimeout(timer);
          timer = setTimeout(function () {
            button.classList.remove("copied");
          }, 1600);
        },
        function () {
          announce("Could not copy");
        }
      );
    });
    block.appendChild(button);
  });

  // Mark the section being read in "On this page".
  var header = doc.querySelector(".site-header");
  var toc = doc.querySelector(".toc");
  var tocLinks = all(".toc a[href^='#']");
  if (tocLinks.length) {
    var targets = tocLinks.map(function (link) {
      var id = link.getAttribute("href").slice(1);
      try {
        id = decodeURIComponent(id);
      } catch (e) {}
      return doc.getElementById(id);
    });
    var active = null;
    var queued = false;
    var spy = function () {
      queued = false;
      var line = (header ? header.offsetHeight : 0) + 48;
      var found = 0;
      for (var i = 0; i < targets.length; i++) {
        if (!targets[i]) continue;
        if (targets[i].getBoundingClientRect().top > line) break;
        found = i;
      }
      if (window.innerHeight + window.scrollY >= html.scrollHeight - 4) {
        for (var j = targets.length - 1; j > found; j--) {
          if (targets[j] && targets[j].getBoundingClientRect().top < window.innerHeight) {
            found = j;
            break;
          }
        }
      }
      var link = tocLinks[found];
      if (link === active) return;
      if (active) active.removeAttribute("aria-current");
      link.setAttribute("aria-current", "true");
      active = link;
      if (toc && toc.scrollHeight > toc.clientHeight) {
        var a = link.getBoundingClientRect();
        var b = toc.getBoundingClientRect();
        if (a.top < b.top + 48) toc.scrollTop -= b.top + 48 - a.top;
        else if (a.bottom > b.bottom - 48) toc.scrollTop += a.bottom - b.bottom + 48;
      }
    };
    window.addEventListener(
      "scroll",
      function () {
        if (!queued) {
          queued = true;
          requestAnimationFrame(spy);
        }
      },
      { passive: true }
    );
    window.addEventListener("resize", spy);
    spy();
  }

  // Search: a dialog over `_gloss/search.json`, loaded on first use.
  var KINDS = {
    namespace: "Namespace",
    class: "Class",
    function: "Function",
    method: "Method",
    callable: "Callable",
    property: "Property",
    type: "Type"
  };
  var SEARCH_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>';
  var HINT = "Search pages, sections and API members.";
  var LIMIT = 50;
  var dialog, input, list, status, records, loading;
  var selected = -1;

  function record(title, full, kind, context, text, url, rank) {
    title = title || "";
    text = text || "";
    return {
      title: title,
      kind: kind,
      context: context || "",
      text: text,
      url: url,
      rank: rank,
      lowTitle: title.toLowerCase(),
      lowFull: full.toLowerCase(),
      lowText: text.toLowerCase()
    };
  }

  function prepare(index) {
    var out = [];
    (index.members || []).forEach(function (member) {
      var full = member.path ? member.path + "." + member.name : member.name;
      out.push(record(member.name, full, KINDS[member.kind] || "API", member.path, member.summary, member.url, 2));
    });
    (index.pages || []).forEach(function (page) {
      out.push(record(page.title, page.title, "Page", "", page.excerpt, page.url, 1));
      (page.headings || []).forEach(function (heading) {
        out.push(record(heading.text, page.title + " " + heading.text, "Section", page.title, heading.excerpt, heading.url, 0));
      });
    });
    return out;
  }

  function every(words, text) {
    for (var i = 0; i < words.length; i++) {
      if (text.indexOf(words[i]) < 0) return false;
    }
    return true;
  }

  // Names above text; exact above prefix above substring.
  function level(entry, query, words) {
    var title = entry.lowTitle;
    if (title === query) return 6;
    if (title.indexOf(query) === 0) return 5;
    if (entry.rank === 2 && entry.lowFull.indexOf(query) === 0) return 4;
    if (title.indexOf(query) > 0) return 3;
    if (entry.lowFull.indexOf(query) >= 0 || every(words, entry.lowFull)) return 2;
    if (every(words, entry.lowFull + " " + entry.lowText)) return 1;
    return 0;
  }

  function load() {
    if (records || loading || !window.fetch) return;
    loading = fetch(root + "_gloss/search.json")
      .then(function (response) {
        if (!response.ok) throw new Error("HTTP " + response.status);
        return response.json();
      })
      .then(
        function (index) {
          records = prepare(index);
          loading = null;
          if (dialog && dialog.open) update();
        },
        function () {
          loading = null;
          if (dialog && dialog.open) {
            setStatus(
              location.protocol === "file:"
                ? "Search works when the site is served, for example by gloss serve."
                : "The search index could not be loaded."
            );
          }
        }
      );
  }

  function setStatus(text) {
    status.textContent = text;
  }

  // Puts `text` in `element` with the query's matches marked.
  function mark(element, text, query, words) {
    var low = text.toLowerCase();
    var ranges = [];
    if (low.length === text.length) {
      var at = low.indexOf(query);
      if (at >= 0) ranges.push([at, at + query.length]);
      else {
        words.forEach(function (word) {
          var found = low.indexOf(word);
          if (found >= 0) ranges.push([found, found + word.length]);
        });
      }
    }
    ranges.sort(function (a, b) {
      return a[0] - b[0];
    });
    var last = 0;
    ranges.forEach(function (range) {
      if (range[0] < last) return;
      if (range[0] > last) element.appendChild(doc.createTextNode(text.slice(last, range[0])));
      var marked = doc.createElement("mark");
      marked.textContent = text.slice(range[0], range[1]);
      element.appendChild(marked);
      last = range[1];
    });
    if (last < text.length) element.appendChild(doc.createTextNode(text.slice(last)));
  }

  // The part of an excerpt around its first match.
  function around(text, query, words) {
    var low = text.toLowerCase();
    var at = low.indexOf(query);
    if (at < 0) {
      for (var i = 0; i < words.length && at < 0; i++) at = low.indexOf(words[i]);
    }
    if (at < 48 || low.length !== text.length) return text;
    var start = text.lastIndexOf(" ", at - 24);
    return "…" + text.slice(start < 0 ? at - 24 : start + 1);
  }

  function update() {
    var raw = input.value.trim();
    var query = raw.toLowerCase();
    list.textContent = "";
    selected = -1;
    input.removeAttribute("aria-activedescendant");
    input.setAttribute("aria-expanded", "false");
    if (!query) {
      setStatus(HINT);
      return;
    }
    if (!records) {
      setStatus("Loading…");
      load();
      return;
    }
    var words = query.split(/\s+/);
    var scored = [];
    for (var i = 0; i < records.length; i++) {
      var found = level(records[i], query, words);
      if (found) scored.push({ entry: records[i], score: found * 4 + records[i].rank, index: i });
    }
    scored.sort(function (a, b) {
      return b.score - a.score || a.entry.title.length - b.entry.title.length || a.index - b.index;
    });
    if (!scored.length) {
      setStatus("No results for “" + raw + "”.");
      announce("No results", 400);
      return;
    }
    setStatus("");
    var fragment = doc.createDocumentFragment();
    scored.slice(0, LIMIT).forEach(function (hit, n) {
      var entry = hit.entry;
      var item = doc.createElement("li");
      item.className = "search-result";
      item.id = "gloss-result-" + n;
      item.setAttribute("role", "option");
      item.setAttribute("aria-selected", "false");
      var link = doc.createElement("a");
      link.href = root + entry.url;
      link.tabIndex = -1;
      var title = doc.createElement("span");
      title.className = "search-result-title";
      var name = doc.createElement("span");
      if (entry.rank === 2) name.className = "code";
      mark(name, entry.title, query, words);
      title.appendChild(name);
      var kind = doc.createElement("span");
      kind.className = "search-result-kind";
      kind.textContent = entry.context ? entry.kind + " in " + entry.context : entry.kind;
      title.appendChild(kind);
      link.appendChild(title);
      if (entry.text) {
        var text = doc.createElement("span");
        text.className = "search-result-text";
        mark(text, around(entry.text, query, words), query, words);
        link.appendChild(text);
      }
      item.appendChild(link);
      fragment.appendChild(item);
    });
    list.appendChild(fragment);
    input.setAttribute("aria-expanded", "true");
    select(0, false);
    var count = Math.min(scored.length, LIMIT);
    announce(count === 1 ? "1 result" : count + " results", 400);
  }

  function select(n, fromPointer) {
    var items = list.children;
    if (!items.length) return;
    if (items[selected]) items[selected].setAttribute("aria-selected", "false");
    selected = (n + items.length) % items.length;
    var item = items[selected];
    item.setAttribute("aria-selected", "true");
    input.setAttribute("aria-activedescendant", item.id);
    if (!fromPointer && item.scrollIntoView) item.scrollIntoView({ block: "nearest" });
  }

  function go(n) {
    var item = list.children[n];
    if (!item) return;
    var target = item.querySelector("a").href;
    dialog.close();
    location.href = target;
  }

  function build() {
    dialog = doc.createElement("dialog");
    dialog.className = "search-dialog";
    dialog.setAttribute("aria-label", "Search");
    dialog.innerHTML =
      '<div class="search-field">' +
      SEARCH_ICON +
      '<input type="search" role="combobox" aria-label="Search the docs" aria-expanded="false" aria-controls="gloss-search-results" aria-autocomplete="list" placeholder="Search the docs" autocomplete="off" autocapitalize="off" spellcheck="false">' +
      '<button type="button" class="search-close" aria-label="Close search"><span class="search-close-key">Esc</span><span class="search-close-word">Close</span></button>' +
      "</div>" +
      '<p class="search-status" role="status"></p>' +
      '<ul class="search-results" id="gloss-search-results" role="listbox" aria-label="Results"></ul>' +
      '<div class="search-footer" aria-hidden="true"><span><kbd>↑</kbd> <kbd>↓</kbd> to choose</span><span><kbd>Enter</kbd> to open</span><span><kbd>Esc</kbd> to close</span></div>';
    body.appendChild(dialog);
    input = dialog.querySelector("input");
    list = dialog.querySelector(".search-results");
    status = dialog.querySelector(".search-status");
    setStatus(HINT);
    input.addEventListener("input", update);
    input.addEventListener("keydown", function (event) {
      if (event.isComposing) return;
      if (event.key === "ArrowDown") {
        event.preventDefault();
        select(selected + 1, false);
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        select(selected - 1, false);
      } else if (event.key === "Enter") {
        event.preventDefault();
        go(selected < 0 ? 0 : selected);
      }
    });
    list.addEventListener("mousemove", function (event) {
      var item = event.target.closest && event.target.closest(".search-result");
      if (!item) return;
      var n = Array.prototype.indexOf.call(list.children, item);
      if (n !== selected) select(n, true);
    });
    list.addEventListener("click", function (event) {
      if (event.ctrlKey || event.metaKey || event.shiftKey || event.button !== 0) return;
      if (event.target.closest && event.target.closest("a")) dialog.close();
    });
    dialog.querySelector(".search-close").addEventListener("click", function () {
      dialog.close();
    });
    dialog.addEventListener("click", function (event) {
      if (event.target === dialog) dialog.close();
    });
  }

  function openSearch() {
    if (!window.HTMLDialogElement) return;
    if (!dialog) build();
    if (menuOpen()) setMenu(false, false);
    if (!dialog.open) dialog.showModal();
    input.focus();
    input.select();
    load();
    if (input.value.trim() && records) update();
  }

  function typing(target) {
    return target && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName));
  }

  var mac = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent || "");
  if (mac) {
    all(".search-key").forEach(function (key) {
      key.textContent = "⌘ K";
    });
  }
  all("[data-search-open]").forEach(function (button) {
    if (mac) button.setAttribute("aria-keyshortcuts", "Meta+K");
    button.addEventListener("click", openSearch);
    button.addEventListener("pointerenter", load);
    button.addEventListener("focus", load);
  });

  doc.addEventListener("keydown", function (event) {
    var key = event.key;
    if ((key === "k" || key === "K") && (event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey) {
      event.preventDefault();
      openSearch();
    } else if (key === "/" && !event.ctrlKey && !event.metaKey && !event.altKey && !typing(event.target) && !(dialog && dialog.open)) {
      event.preventDefault();
      openSearch();
    } else if (key === "Escape" && menuOpen()) {
      setMenu(false, true);
    }
  });
})();

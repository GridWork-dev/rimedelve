// The page shell: what a visitor sees while the game loads and when a file does not load. A
// classic script, so it runs before and without the wasm, the glue or the module graph: if one of
// those fails to load, this is all that is left of the page.
//
// It never touches the game. Once the wasm runs, `web_shell.rs` writes the same elements.
// Element ids: loading, failure, failure-text. The Reload button is wired by the small inline
// script in index.html, so it works even if this file did not load.
//
// A failure shown from here is provisional: it may be an error that did not matter. If the game
// starts after all, web_shell.rs takes the panel down (`ready`); one the game itself raised stays.
(function () {
  "use strict";

  var failedFiles = [];
  var timer = 0;

  function element(id) {
    return document.getElementById(id);
  }

  function setHidden(id, hidden) {
    var node = element(id);
    if (node) node.hidden = hidden;
  }

  // The last path segment of a URL: the name a visitor can read out or search for.
  function fileName(url) {
    try {
      var path = new URL(url, location.href).pathname;
      return path.slice(path.lastIndexOf("/") + 1) || path;
    } catch (e) {
      return String(url);
    }
  }

  // The page has started once the game publishes its report; after that the game owns the page.
  function started() {
    return typeof window.__rimedelve === "object" && window.__rimedelve !== null;
  }

  function showFailure() {
    timer = 0;
    if (started()) return;
    var text = failedFiles.length
      ? "The file " + failedFiles.join(" and ") + " did not load."
      : "The page could not start.";
    var node = element("failure-text");
    if (node) node.textContent = text;
    setHidden("loading", true);
    setHidden("failure", false);
  }

  // A short pause lets the browser report every file that failed (the preload of the wasm and
  // the loader's own request both fail) before the one line is written.
  function scheduleFailure() {
    if (!timer) timer = setTimeout(showFailure, 50);
  }

  // A file the page asked for did not load: a link or a script reports an error event that does
  // not bubble, so this listens in the capture phase.
  window.addEventListener(
    "error",
    function (event) {
      var target = event.target;
      if (target && target !== window && (target.tagName === "LINK" || target.tagName === "SCRIPT")) {
        var url = target.href || target.src;
        if (url) {
          var name = fileName(url);
          if (failedFiles.indexOf(name) < 0) failedFiles.push(name);
        }
        scheduleFailure();
      } else if (!started()) {
        // An uncaught error before the game started: the loader's own request failed, say.
        scheduleFailure();
      }
    },
    true
  );
  window.addEventListener("unhandledrejection", function () {
    if (!started()) scheduleFailure();
  });

  // Called by web/initializer.js while the wasm downloads. It shows the megabytes received so far
  // and no total: the total that Trunk passes is the size before wasm-opt, which is not the size of
  // the file that is downloaded.
  window.__rimedelveShell = {
    progress: function (current) {
      var node = element("loading");
      if (!node || started()) return;
      var megabytes = (Math.round(current / 100000) / 10).toFixed(1);
      node.textContent = "Loading Rimedelve... " + megabytes + " MB";
    },
    failed: scheduleFailure,
  };
})();

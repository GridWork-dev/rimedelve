// Trunk's loader hooks (`data-initializer` on the rust link in index.html): the wasm download
// reports its progress to the page shell, and a failed load reaches it. `web/shell.js` is a
// classic script that is already running by the time this module is imported; if it is missing
// these calls do nothing.
export default function initializer() {
  return {
    onProgress: ({ current, total }) => {
      if (window.__rimedelveShell) window.__rimedelveShell.progress(current, total);
    },
    onFailure: () => {
      if (window.__rimedelveShell) window.__rimedelveShell.failed();
    },
  };
}

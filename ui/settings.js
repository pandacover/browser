(() => {
  // Only the app's top-level Settings tab performs host actions.
  if (window !== window.top) return;
  const $ = (id) => document.getElementById(id);
  const webview = window.chrome?.webview;
  const send = (cmd) => (webview ?? window.ipc)?.postMessage(JSON.stringify({ cmd }));
  const action = $("update-action");
  const restart = $("restart");
  let update = null;

  function write(id, text) {
    const el = $(id);
    const value = text || "";
    if (el.textContent !== value) el.textContent = value;
    el.hidden = !value;
  }

  function renderUpdate(nextUpdate) {
    update = nextUpdate;
    const { status, current, next, percent, checked, canInstall, unavailable, notes, error } = update;
    const details = {
      idle: error ? "Update check failed." : checked ? "Browser is up to date." : "Check for a newer version.",
      checking: "Checking for updates…",
      available: "Version " + next + " is available.",
      downloading: "Downloading " + next + " · " + percent + "%",
      ready: "Version " + next + " is ready to install.",
      installing: "Installing the update…",
    };
    write("version", current);
    write("update-state", details[status]);
    write("update-error", error);
    write("update-note", !canInstall ? unavailable : status === "ready" ? "The update also installs when you quit." : "");
    write("release-notes", notes);
    $("releases").hidden = status !== "available" || canInstall;
    action.textContent = status === "ready" ? "Restart to update"
      : status === "available" && canInstall ? "Download update" : "Check for updates";
    action.disabled = ["checking", "downloading", "installing"].includes(status);
    if (status !== "ready" && restart.open) restart.close("cancel");
  }

  function receive(data) {
    if (data?.type !== "browserSettings") return;
    renderUpdate(data.update);
    $("sidebar").setAttribute("aria-checked", String(data.sidebarDocked));
    for (const button of document.querySelectorAll("[data-command]")) {
      button.disabled = button.hasAttribute("data-import") && data.importBusy;
    }
    write("arc-status", data.arcStatus);
    write("password-status", data.passwordStatus);
    write("storage-issue", data.storageIssue);
    write("storage-error", data.storageError && data.storageError + " Browser will retry while it’s open.");
  }

  for (const button of document.querySelectorAll("[data-command]")) {
    button.addEventListener("click", () => send(button.dataset.command));
  }
  action.addEventListener("click", () => {
    if (update?.status === "ready") {
      restart.returnValue = "cancel";
      restart.showModal();
    } else if (update?.status === "available" && update.canInstall) {
      send("downloadUpdate");
    } else {
      send("checkUpdate");
    }
  });
  restart.addEventListener("close", () => {
    if (restart.returnValue === "restart" && update?.status === "ready") send("restartForUpdate");
  });
  webview?.addEventListener("message", (event) => receive(event.data));
  window.__browserReceive = receive;
  send("ready");
})();

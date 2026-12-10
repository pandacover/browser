(() => {
  const bridge = window.chrome?.webview;
  if (!bridge || window !== window.top) return;

  const $ = (selector) => document.querySelector(selector);
  const nav = $("nav");
  const filter = $("#filter");
  const entries = $("#entries");
  const empty = $("#empty");
  const notice = $("#notice");
  const date = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
  const emptyCopy = {
    bookmarks: "No bookmarks yet. Use the star in the address bar to save a page.",
    downloads: "New downloads will appear here.",
    history: "No browsing history yet.",
  };
  let section = "bookmarks";
  let offset = 0;
  let nextOffset = 0;
  let previousOffset = 0;
  let request = 0;
  let update;

  const send = (cmd, detail) => bridge.postMessage(JSON.stringify({ cmd, ...detail }));
  function list() {
    clearTimeout(update);
    if (section !== "passwords") send("list", { section, offset, query: filter.value, request: ++request });
  }

  nav.addEventListener("click", (event) => {
    const button = event.target.closest("[data-section]");
    if (!button || button.dataset.section === section) return;
    section = button.dataset.section;
    request++;
    offset = 0;
    filter.value = "";
    filter.placeholder = section === "history" ? "Search history" : "Search " + section;
    filter.setAttribute("aria-label", filter.placeholder);
    $("#records").setAttribute("aria-label", button.textContent);
    $("#records").hidden = section === "passwords";
    $("#passwords").hidden = section !== "passwords";
    $("#downloads-folder").hidden = section !== "downloads";
    $("#pages").hidden = notice.hidden = empty.hidden = true;
    entries.replaceChildren();
    for (const item of nav.querySelectorAll("button")) item.setAttribute("aria-pressed", String(item === button));
    list();
  });
  filter.addEventListener("input", () => {
    request++;
    offset = 0;
    clearTimeout(update);
    update = setTimeout(list, 120);
  });
  $("#manage-passwords").addEventListener("click", () => send("managePasswords"));
  $("#downloads-folder").addEventListener("click", () => {
    notice.hidden = true;
    send("openDownloadsFolder");
  });
  $("#previous").addEventListener("click", () => { offset = previousOffset; list(); });
  $("#next").addEventListener("click", () => { offset = nextOffset; list(); });

  function element(tag, text, className) {
    const node = document.createElement(tag);
    node.className = className;
    node.textContent = text;
    return node;
  }
  function action(label, className, cmd, detail, name = "") {
    const button = element("button", label, className);
    button.type = "button";
    if (name) button.setAttribute("aria-label", label + " " + name);
    button.addEventListener("click", () => {
      notice.hidden = true;
      send(cmd, detail);
    });
    return button;
  }
  function row(item) {
    const download = section === "downloads";
    const title = download ? item.name || "Download" : item.title || item.url;
    const location = item.path || item.url || "";
    const li = element("li", "", "entry");
    const summary = document.createElement("div");
    const buttons = element("div", "", "actions");
    if (download) {
      summary.append(element("span", title, "entry-title"));
      if (item.state === "completed") {
        if (item.open) buttons.append(action("Open", "", "openDownload", { id: item.id }, title));
        buttons.append(action("Show in folder", "", "revealDownload", { id: item.id }, title));
      }
    } else {
      summary.append(action(title, "entry-title", "openPage", { url: item.url }));
      if (section === "bookmarks") buttons.append(action("Remove", "", "removeBookmark", { url: item.url }, title));
    }
    if (location) {
      const address = element("div", location, "entry-location");
      address.title = location;
      summary.append(address);
    }
    const state = {
      in_progress: "Downloading…",
      completed: "Completed",
      interrupted: item.reason ? "Interrupted · " + item.reason : "Interrupted",
    }[item.state];
    const time = new Date(item.at * 1000);
    const timestamp = item.at && Number.isFinite(time.getTime()) ? date.format(time) : "";
    const detail = [state, item.size, timestamp].filter(Boolean).join(" · ");
    if (detail) summary.append(element("div", detail, "entry-status"));
    li.append(summary, buttons);
    return li;
  }
  bridge.addEventListener("message", ({ data }) => {
    if (typeof data === "string") data = JSON.parse(data);
    if (data.type === "libraryNotice") {
      notice.textContent = data.text;
      notice.hidden = false;
    }
    if (data.type === "libraryChanged" && data.section === section) list();
    if (data.type !== "libraryPage" || data.request !== request || section === "passwords") return;
    entries.replaceChildren(...data.rows.map(row));
    empty.hidden = data.rows.length > 0;
    empty.textContent = filter.value.trim() ? "No matching results." : emptyCopy[section];
    offset = data.offset;
    nextOffset = offset + data.rows.length;
    previousOffset = Math.max(0, offset - data.pageSize);
    $("#range").textContent = `${offset + 1}–${nextOffset} of ${data.total}`;
    $("#previous").disabled = offset === 0;
    $("#next").disabled = nextOffset >= data.total;
    $("#pages").hidden = offset === 0 && nextOffset >= data.total;
  });
  document.addEventListener("visibilitychange", () => { if (!document.hidden) list(); });
  list();
})();

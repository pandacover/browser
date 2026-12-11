(() => {
  const bridge = window.chrome?.webview;
  if (!bridge || window !== window.top) return;

  const $ = (selector) => document.querySelector(selector);
  const nav = $("nav");
  const filter = $("#filter");
  const entries = $("#entries");
  const empty = $("#empty");
  const notice = $("#notice");
  const selection = $("#selection");
  const selectPage = $("#select-page");
  const deleteSelected = $("#delete-selected");
  const deleteDialog = $("#delete-dialog");
  const previous = $("#previous");
  const next = $("#next");
  const selected = new Set();
  const recordNames = { bookmarks: "bookmark", history: "history entry", downloads: "download record" };
  const pluralRecordNames = { bookmarks: "bookmarks", history: "history entries", downloads: "download records" };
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
  let resetScroll = false;
  let renderedRows;
  let deletion;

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
    $("#pages").hidden = notice.hidden = empty.hidden = entries.hidden = true;
    entries.replaceChildren();
    renderedRows = undefined;
    resetPage();
    for (const item of nav.querySelectorAll("button")) item.setAttribute("aria-pressed", String(item === button));
    list();
  });
  filter.addEventListener("input", () => {
    request++;
    offset = 0;
    resetPage();
    clearTimeout(update);
    update = setTimeout(list, 120);
  });
  $("#manage-passwords").addEventListener("click", () => send("managePasswords"));
  $("#downloads-folder").addEventListener("click", () => {
    notice.hidden = true;
    send("openDownloadsFolder");
  });
  function goToPage(pageOffset) {
    offset = pageOffset;
    resetPage();
    list();
  }
  previous.addEventListener("click", () => goToPage(previousOffset));
  next.addEventListener("click", () => goToPage(nextOffset));

  const checkboxes = () => entries.querySelectorAll("input[type=checkbox]");
  const keyFor = (item) => section === "downloads" ? String(item.id) : item.key;
  function updateSelection() {
    const boxes = checkboxes();
    let checked = 0;
    for (const box of boxes) {
      box.checked = selected.has(box.value);
      checked += Number(box.checked);
    }
    selection.hidden = boxes.length === 0;
    selectPage.checked = checked > 0 && checked === boxes.length;
    selectPage.indeterminate = checked > 0 && checked < boxes.length;
    deleteSelected.disabled = selected.size === 0;
    const label = selected.size ? `Delete selected (${selected.size})` : "Delete selected";
    if (deleteSelected.textContent !== label) deleteSelected.textContent = label;
  }
  function resetPage() {
    resetScroll = true;
    selected.clear();
    updateSelection();
  }
  selectPage.addEventListener("change", () => {
    selected.clear();
    if (selectPage.checked) {
      for (const box of checkboxes()) selected.add(box.value);
    }
    updateSelection();
  });
  entries.addEventListener("change", ({ target }) => {
    if (target.checked) selected.add(target.value);
    else selected.delete(target.value);
    updateSelection();
  });
  function confirmDelete(keys) {
    deletion = { section, keys };
    $("#delete-heading").textContent = keys.length === 1
      ? `Delete this ${recordNames[section]}?`
      : `Delete ${keys.length} ${pluralRecordNames[section]}?`;
    deleteDialog.returnValue = "cancel";
    deleteDialog.showModal();
  }
  deleteSelected.addEventListener("click", () => confirmDelete([...selected]));
  deleteDialog.addEventListener("close", () => {
    if (deleteDialog.returnValue !== "delete") return;
    const { section: targetSection, keys } = deletion;
    if (section === targetSection) {
      notice.hidden = true;
      for (const key of keys) selected.delete(key);
      updateSelection();
      (entries.hidden ? filter : entries).focus({ preventScroll: true });
    }
    send("deleteEntries", { section: targetSection, keys: targetSection === "downloads" ? keys.map(Number) : keys });
  });

  function element(tag, text, className) {
    const node = document.createElement(tag);
    node.className = className;
    node.textContent = text;
    return node;
  }
  function action(label, control, run, name = "") {
    const button = element("button", label, control === "open-page" ? "entry-title" : "");
    button.type = "button";
    button.dataset.control = control;
    if (name) button.setAttribute("aria-label", label + " " + name);
    button.addEventListener("click", () => {
      notice.hidden = true;
      run();
    });
    return button;
  }
  function row(item) {
    const download = section === "downloads";
    const title = download ? item.name || "Download" : item.title || item.url;
    const location = item.path || item.url || "";
    const li = element("li", "", "entry");
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.value = keyFor(item);
    checkbox.dataset.control = "select";
    checkbox.setAttribute("aria-label", "Select " + title);
    const summary = document.createElement("div");
    const buttons = element("div", "", "actions");
    if (download) {
      summary.append(element("span", title, "entry-title"));
      if (item.state === "completed") {
        if (item.open) buttons.append(action("Open", "open-download", () => send("openDownload", { id: item.id }), title));
        buttons.append(action("Show in folder", "reveal", () => send("revealDownload", { id: item.id }), title));
      }
    } else {
      summary.append(action(title, "open-page", () => send("openPage", { url: item.url })));
    }
    buttons.append(action("Delete", "delete", () => confirmDelete([checkbox.value]), title));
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
    li.append(checkbox, summary, buttons);
    return li;
  }

  function renderRows(rows, active) {
    const signature = JSON.stringify(rows);
    if (signature === renderedRows) return;
    renderedRows = signature;
    const key = active.closest(".entry")?.querySelector("input").value;
    const replacement = key === undefined ? -1 : rows.findIndex((item) => keyFor(item) === key);
    entries.replaceChildren(...rows.map(row));
    entries.hidden = rows.length === 0;
    if (key !== undefined) {
      const control = entries.children[replacement]?.querySelector(`[data-control="${active.dataset.control}"]`);
      (control || (entries.hidden ? filter : entries)).focus({ preventScroll: true });
    } else if (entries.hidden && active === entries) {
      filter.focus({ preventScroll: true });
    }
  }

  bridge.addEventListener("message", ({ data }) => {
    if (typeof data === "string") data = JSON.parse(data);
    if (data.type === "libraryNotice") {
      notice.textContent = data.text;
      notice.hidden = false;
    }
    if (data.type === "libraryChanged" && data.section === section) list();
    if (data.type !== "libraryPage" || data.request !== request || section === "passwords") return;
    const newPage = resetScroll || data.offset !== offset;
    const scrollTop = newPage ? 0 : entries.scrollTop;
    const active = document.activeElement;
    if (newPage) selected.clear();
    const keys = new Set(data.rows.map(keyFor));
    for (const key of selected) {
      if (!keys.has(key)) selected.delete(key);
    }
    renderRows(data.rows, active);
    updateSelection();
    empty.hidden = !entries.hidden;
    empty.textContent = filter.value.trim() ? "No matching results." : emptyCopy[section];
    offset = data.offset;
    nextOffset = offset + data.rows.length;
    previousOffset = Math.max(0, offset - data.pageSize);
    $("#range").textContent = `${offset + 1}–${nextOffset} of ${data.total}`;
    previous.disabled = offset === 0;
    next.disabled = nextOffset >= data.total;
    $("#pages").hidden = offset === 0 && nextOffset >= data.total;
    entries.scrollTop = scrollTop;
    if (newPage && (active === previous || active === next)) {
      (entries.hidden ? filter : entries).focus({ preventScroll: true });
    }
    resetScroll = false;
  });
  document.addEventListener("visibilitychange", () => { if (!document.hidden) list(); });
  list();
})();

"use strict";

{
  const byId = (id) => document.getElementById(id);
  const filters = document.querySelectorAll("[data-filter]");
  const progress = document.querySelector("progress");
  const groups = byId("groups");
  const expand = byId("expand");
  const undo = byId("undo-change");
  const rows = [];
  const tasks = [];
  const key = "cozycode.goals.v1";
  let filter = "all";
  let previous = null;

  function sessionOnly() {
    byId("storage").textContent = "Changes last until reload";
  }

  function readChanges() {
    try {
      return JSON.parse(localStorage.getItem(key)) || {};
    } catch {
      sessionOnly();
      return {};
    }
  }

  // Reuse the original eleven keys on the equivalent subtasks.
  const changes = readChanges();
  function makeTask(list, [id, done, title]) {
    const item = document.createElement("li");
    const label = document.createElement("label");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.id = id;
    box.defaultChecked = done;
    box.checked = typeof changes[id] === "boolean" ? changes[id] : done;
    label.append(box, title);
    item.append(label);
    list.append(item);
    tasks.push(box);
    return box;
  }

  function disclose(row, open) {
    row.button.setAttribute("aria-expanded", String(open));
    row.list.hidden = !open;
  }

  function makeFeature(group, name, steps) {
    const item = byId("feature").content.firstElementChild.cloneNode(true);
    const parent = item.querySelector("input");
    const button = item.querySelector("button");
    const list = item.querySelector("ul");
    const count = button.querySelector("small");
    const boxes = steps.map((step) => makeTask(list, step));
    const row = { item, parent, button, count, list, boxes };
    parent.setAttribute("aria-label", name);
    button.querySelector("span").textContent = name;
    list.id = "steps-" + boxes[0].id;
    list.setAttribute("aria-label", name);
    button.setAttribute("aria-controls", list.id);
    button.onclick = () => {
      disclose(row, list.hidden);
      updateExpand();
    };
    parent.onchange = () => {
      previous = boxes.map((box) => [box, box.checked]);
      for (const box of boxes) box.checked = parent.checked;
      change();
    };
    list.onchange = ({ target }) => {
      previous = [[target, !target.checked]];
      change();
    };
    rows.push(row);
    group.append(item);
  }

  for (const [title, entries] of Object.entries(features)) {
    const section = document.createElement("section");
    const heading = document.createElement("h2");
    const group = document.createElement("ul");
    heading.textContent = title;
    for (const [name, steps] of Object.entries(entries)) makeFeature(group, name, steps);
    section.append(heading, group);
    groups.append(section);
  }

  function updateExpand() {
    const visible = rows.filter((row) => !row.item.hidden);
    expand.hidden = !visible.length;
    expand.textContent = visible.some((row) => row.list.hidden) ? "Expand all" : "Collapse all";
    byId("empty").hidden = visible.length > 0;
    byId("empty").textContent = filter === "todo" ? "Everything is done." : "No completed features yet.";
  }

  function render() {
    let completed = 0;
    for (const { item, parent, count, boxes } of rows) {
      const n = boxes.filter((box) => box.checked).length;
      parent.checked = n === boxes.length;
      parent.indeterminate = n > 0 && !parent.checked;
      count.textContent = n + "/" + boxes.length;
      if (parent.checked) completed++;
      item.hidden = filter === "done" ? !parent.checked : filter === "todo" && parent.checked;
      for (const box of boxes) box.closest("li").hidden = filter === "todo" && box.checked;
    }
    for (const section of groups.children) section.hidden = !section.querySelector(":scope > ul > li:not([hidden])");
    progress.max = rows.length;
    progress.value = completed;
    byId("total").textContent = completed + " of " + rows.length + " done";
    updateExpand();
  }

  function save() {
    const overrides = {};
    for (const box of tasks) {
      if (box.checked !== box.defaultChecked) overrides[box.id] = box.checked;
    }
    try {
      localStorage.setItem(key, JSON.stringify(overrides));
    } catch {
      sessionOnly();
    }
    render();
  }

  // A single undo restores even a partly checked list after a bulk change.
  function change() {
    undo.hidden = false;
    const focus = document.activeElement;
    save();
    if (focus.closest("[hidden]")) undo.focus({ preventScroll: true });
  }

  function restore() {
    if (!previous) return;
    const [[first]] = previous;
    for (const [box, checked] of previous) box.checked = checked;
    previous = null;
    undo.hidden = true;
    save();
    const row = first.closest(".steps").previousElementSibling;
    const target = row.closest("[hidden]") ? document.querySelector("[aria-pressed=true]") :
      first.closest("[hidden]") ? row.querySelector("input") : first;
    target.focus({ preventScroll: true });
  }

  undo.onclick = restore;
  document.addEventListener("keydown", (event) => {
    if (previous && (event.ctrlKey || event.metaKey) && !event.shiftKey && event.key === "z") {
      event.preventDefault();
      restore();
    }
  });
  for (const button of filters) {
    button.onclick = () => {
      filter = button.dataset.filter;
      for (const option of filters) option.setAttribute("aria-pressed", String(option === button));
      render();
    };
  }
  expand.onclick = () => {
    const open = rows.some((row) => !row.item.hidden && row.list.hidden);
    for (const row of rows) if (!row.item.hidden) disclose(row, open);
    updateExpand();
  };
  render();
}

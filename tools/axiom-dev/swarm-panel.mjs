// Native swarm board for the panel: the supervisor stays its own process, but its state and controls are
// shown here through the panel's proxy (/swarm/*) instead of an iframe. The supervisor's own page stays
// reachable as "classic" for the controls this board does not carry yet (security hold, design stage).
const token = location.hash.slice(1);
const headers = { "X-Axiom-Session": token };
let ctl = "";

const h = (tag, props = {}, ...kids) => {
  const element = Object.assign(document.createElement(tag), props);
  element.append(...kids.filter(kid => kid != null && kid !== false));
  return element;
};
const money = value => "$" + Number(value ?? 0).toFixed(2);
const ago = ms => { const s = Math.max(0, Math.round((Date.now() - ms) / 1000)); return s < 90 ? s + " s" : s < 5400 ? Math.round(s / 60) + " min" : Math.round(s / 3600) + " h"; };
const GOOGLE = ["gemini-4-neon-low", "gemini-4-neon-medium", "gemini-4-neon-high", "gemini-4-carbon-medium", "gemini-4-argon-low",
  "gemini-4-argon-medium", "gemini-4-hydrogen-low", "gemini-3.8-flash-medium"];

async function get(route, text = false) {
  const response = await fetch("/swarm" + route, { headers, signal: AbortSignal.timeout(5000) });
  if (!response.ok) throw new Error(response.statusText);
  return text ? response.text() : response.json();
}
/** The control token is injected into the supervisor's own page; the panel reads it from there. */
async function controlToken() {
  if (ctl) return ctl;
  const page = await fetch("/swarm/", { signal: AbortSignal.timeout(5000) }).then(r => r.text());
  ctl = /<meta name="swarm-ctl" content="([^"]*)"/.exec(page)?.[1] ?? "";
  return ctl;
}
async function post(route, body) {
  const response = await fetch("/swarm" + route, { method: "POST", signal: AbortSignal.timeout(8000),
    headers: { ...headers, "x-swarm-token": await controlToken(), "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });
  if (!response.ok) throw new Error((await response.text().catch(() => "")).slice(0, 160) || response.statusText);
}

export function mountSwarmPanel(host) {
  let state, filter = "", only = "all", note = "";
  const top = h("div", { className: "sw-top" });
  const workers = h("div", { className: "sw-col" });
  const queue = h("div", { className: "sw-col" });
  const results = h("div", { className: "sw-col" });
  const settings = h("div", { className: "sw-col" });
  const form = h("form", { className: "sw-form" });
  const message = h("p", { className: "sw-note", role: "status" });
  host.replaceChildren(h("div", { className: "sw" }, top, message,
    h("div", { className: "sw-grid" },
      h("section", {}, h("h2", {}, "Working now"), workers, h("h2", {}, "Add a row"), form),
      h("section", {}, h("h2", {}, "Queue"), queue, h("h2", {}, "Settings"), settings),
      h("section", {}, h("h2", {}, "Results"), results))));

  const act = async (label, route, body) => {
    try { await post(route, body); message.textContent = label + " · done"; await refresh(); }
    catch (error) { message.textContent = label + " failed: " + error.message; }
  };
  const button = (text, route, body, title) => h("button", { type: "button", title, onclick: () => act(text, route, body) }, text);

  form.append(
    h("input", { name: "label", placeholder: "Short label", required: true, "aria-label": "Row label" }),
    h("input", { name: "area", placeholder: "Area: what changes, in one sentence", required: true, "aria-label": "Row area" }),
    h("textarea", { name: "notes", rows: 5, required: true, "aria-label": "Work order",
      placeholder: "Work order: files in backticks, symbols, numbers, what to observe. The swarm's proof must be able to see the effect: rows touching only documents or lab tools are refused." }),
    h("button", { type: "submit" }, "Add to queue"));
  form.onsubmit = async event => {
    event.preventDefault();
    const data = Object.fromEntries(new FormData(form));
    try {
      const response = await fetch("/api/swarm/row", { method: "POST", headers: { ...headers, "content-type": "application/json" }, body: JSON.stringify(data) });
      const result = await response.json();
      message.textContent = result.ok ? "Row added: " + result.id : "Refused: " + (result.reason ?? result.error);
      if (result.ok) { form.reset(); await refresh(); }
    } catch (error) { message.textContent = "Could not add the row: " + error.message; }
  };

  function render() {
    if (!state) { top.replaceChildren(h("strong", {}, "Swarm supervisor is not running."), " Start AxiomSwarm.cmd."); return; }
    const busy = state.workers.filter(worker => worker.status === "working");
    const usage = state.claudeUsage;
    top.replaceChildren(...[
      h("strong", {}, state.paused ? "Paused" : busy.length ? busy.length + " working" : "Idle"),
      h("span", {}, `${state.cfg.profile} · ${state.cfg.workers} workers · provider ${state.cfg.provider}`),
      h("span", {}, `Claude 5 h ${Math.round((usage?.five_hour?.utilization ?? 0) * 100)}% · week ${Math.round((usage?.seven_day?.utilization ?? 0) * 100)}%`),
      h("span", {}, `spent ${money(state.spend?.total)} of ${money(state.cfg.budget)}`),
      h("span", {}, `landed ${state.proof?.landed ?? 0} · proven ${state.proof?.proven ?? 0}`),
      state.hold ? h("strong", { className: "sw-bad" }, "Security hold: clear it in the classic board") : null,
      state.paused ? button("Resume", "/ctl/resume") : button("Pause", "/ctl/pause"),
      button("Checkpoint", "/ctl/checkpoint"), button("Requeue blocked", "/ctl/requeue"),
      h("a", { href: "/swarm/#" + token, target: "_blank", rel: "noopener" }, "Classic board")].filter(Boolean));

    workers.replaceChildren(...(busy.length ? busy.map(worker => {
      const row = state.queue.find(item => item.id === worker.row);
      return h("details", { className: "sw-card", open: true },
        h("summary", {}, h("b", {}, worker.id), " ", row?.label ?? worker.row ?? ""),
        ...(worker.activity ?? []).slice(0, 8).map(item => h("p", {}, ago(item.t) + " · " + item.text)),
        button("Stop", "/ctl/kill-" + worker.id));
    }) : [h("p", { className: "sw-dim" }, state.idle?.text ?? "No worker is running.")]));

    queue.replaceChildren(...(state.queue.length ? state.queue.map(item => h("div", { className: "sw-row" },
      h("span", {}, (item.pinned ? "★ " : "") + item.label, h("small", {}, " " + item.tier + " · " + item.id.slice(-8))),
      item.pinned ? button("Unpin", "/ctl/unpin/" + item.id) : button("Pin", "/ctl/pin/" + item.id),
      button("Park", "/ctl/park/" + item.id, undefined, "Keep this row out of the queue"))) : [h("p", { className: "sw-dim" }, "Queue empty.")]));

    const num = (name, value, min, max) => h("input", { type: "number", value, min, max, "aria-label": name,
      onchange: event => act(name, "/ctl/set", { [name]: Number(event.target.value) }) });
    const pick = (name, value) => { const list = h("datalist", { id: "sw-" + name }, ...GOOGLE.map(id => h("option", { value: id })));
      const input = h("input", { value, "aria-label": name, onchange: event => act(name, "/ctl/set", { [name]: event.target.value.trim() }) });
      input.setAttribute("list", list.id); // `list` is a read-only property on inputs
      return h("span", {}, input, list); };
    settings.replaceChildren(
      h("label", {}, "workers ", num("workers", state.cfg.workers, 1, 16)),
      h("label", {}, "budget $ ", num("budget", state.cfg.budget, 0, 10000)),
      h("label", {}, "Google main ", pick("googleModel", state.cfg.googleModel)),
      h("label", {}, "Google cheap ", pick("googleModelCheap", state.cfg.googleModelCheap)),
      h("small", { className: "sw-dim" }, "Models apply to the next row. Claude builds; Google reviews and takes read-only work."));

    const query = filter.trim().toLowerCase();
    const rows = (Array.isArray(state.results) ? state.results : Object.values(state.results ?? {}))
      .filter(r => (only === "all" || r.status === only) && (!query || [r.id, r.label, r.summary, r.status].join(" ").toLowerCase().includes(query)))
      .sort((a, b) => b.at - a.at).slice(0, 40);
    const statuses = ["all", ...new Set((Array.isArray(state.results) ? state.results : Object.values(state.results ?? {})).map(r => r.status))];
    results.replaceChildren(
      h("div", { className: "sw-tools" },
        h("input", { type: "search", placeholder: "Filter results", value: filter, "aria-label": "Filter results", oninput: event => { filter = event.target.value; render(); event.target.focus(); } }),
        h("select", { "aria-label": "Status", onchange: event => { only = event.target.value; render(); } }, ...statuses.map(s => h("option", { value: s, selected: s === only }, s)))),
      ...rows.map(r => h("details", { className: "sw-card" },
        h("summary", {}, h("b", { className: "sw-" + r.status }, r.status), " ", r.label, h("small", {}, " " + ago(r.at) + " ago")),
        h("p", {}, r.summary ?? ""), r.files?.length ? h("small", {}, r.files.join(" · ")) : null,
        h("p", {}, h("a", { href: "/swarm/diff/" + encodeURIComponent(r.id), target: "_blank", rel: "noopener" }, "Diff"), " ",
          r.log ? h("a", { href: "/swarm/log/" + encodeURIComponent(r.id), target: "_blank", rel: "noopener" }, "Log") : null,
          " ", button("Retry", "/ctl/retry/" + r.id)))));
  }

  async function refresh() {
    try { state = await get("/state"); } catch { state = undefined; }
    render();
  }
  refresh();
  const timer = setInterval(() => { if (host.isConnected && !host.hidden && !document.hidden) refresh(); }, 2500);
  return { refresh, stop: () => clearInterval(timer) };
}

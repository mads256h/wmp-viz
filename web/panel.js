// The parameter panel: the visualization's parameters (the module's
// wmpvis_params list, see wmpvis_core::params) as controls, and custom presets made
// from them, kept in localStorage and listed in the preset menu after the stock ones.

const STORE = "wmpvis.customPresets";

// COLORREF (0x00BBGGRR) <-> "#rrggbb".
const toHex = (c) => "#" + [c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff].map((v) => v.toString(16).padStart(2, "0")).join("");
const fromHex = (s) => {
  const v = parseInt(s.slice(1), 16);
  return ((v >> 16) & 0xff) | (v & 0xff00) | ((v & 0xff) << 16);
};

export function loadCustoms() {
  try {
    const list = JSON.parse(localStorage.getItem(STORE) ?? "[]");
    return Array.isArray(list) ? list.filter((c) => c && typeof c.vis === "string" && typeof c.values === "string") : [];
  } catch {
    return [];
  }
}

export function saveCustoms(list) {
  localStorage.setItem(STORE, JSON.stringify(list));
}

// `env`: { wasm, h, text(len), visId(), activeCustom() (its name or null),
//         onPresetsChanged(name or null), onReset() }.
export function createPanel(root, env) {
  const { wasm, h } = env;
  let list = [], signature = "", controls = [];

  const fetchParams = () => JSON.parse(env.text(wasm.wmpvis_params(h)));

  function set(i, v) {
    wasm.wmpvis_set_param(h, i, v);
    refresh();
  }

  function control(p, i) {
    const row = document.createElement("label");
    row.className = "param";
    const name = document.createElement("span");
    name.textContent = p.label;
    row.append(name);
    let update;
    if (p.kind === "bool") {
      const box = Object.assign(document.createElement("input"), { type: "checkbox" });
      box.onchange = () => set(i, box.checked ? 1 : 0);
      row.prepend(box);
      update = (v) => (box.checked = v !== 0);
    } else if (p.kind === "color") {
      const pick = Object.assign(document.createElement("input"), { type: "color" });
      pick.oninput = () => set(i, fromHex(pick.value));
      row.append(pick);
      update = (v) => (pick.value = toHex(v));
    } else if (p.kind === "choice") {
      const sel = document.createElement("select");
      p.names.forEach((n, k) => sel.add(new Option(n, k)));
      sel.onchange = () => set(i, Number(sel.value));
      row.append(sel);
      update = (v) => (sel.value = v);
    } else {
      // float or int: a slider over the suggested range and a box for any value.
      // Without a range, the slider spans the value's size either side of 0 (or of
      // the value), fixed until the panel is built again.
      const int = p.kind === "int";
      let [min, max] = [p.min, p.max];
      if (min === max) {
        const m = Math.max(1, 2 * Math.abs(p.value));
        const span = 10 ** Math.ceil(Math.log10(m));
        [min, max] = p.value >= 0 && span > 1 ? [0, span] : [-span, span];
      }
      const range = Object.assign(document.createElement("input"), {
        type: "range", min, max, step: int ? 1 : (max - min) / 1000,
      });
      const num = Object.assign(document.createElement("input"), { type: "number", step: int ? 1 : "any" });
      range.oninput = () => set(i, Number(range.value));
      num.onchange = () => num.value !== "" && set(i, Number(num.value));
      row.append(range, num);
      update = (v) => {
        range.value = v;
        if (document.activeElement !== num) num.value = int ? v : Number(v.toPrecision(7));
      };
    }
    return { row, update };
  }

  function build() {
    const body = root.querySelector(".params");
    body.replaceChildren();
    controls = [];
    if (!list.length) {
      body.textContent = "No parameters for this visualization yet.";
      return;
    }
    let group = null, box = null;
    list.forEach((p, i) => {
      if (p.group !== group) {
        group = p.group;
        box = document.createElement("fieldset");
        const legend = document.createElement("legend");
        legend.textContent = group;
        box.append(legend);
        body.append(box);
      }
      const c = control(p, i);
      box.append(c.row);
      controls.push(c);
    });
  }

  // Reads the list again: rebuilt if it changed shape (Battery's components), else
  // the values are updated.
  function refresh() {
    list = fetchParams();
    const sig = list.map((p) => p.id + ":" + p.kind).join(",");
    if (sig !== signature) {
      signature = sig;
      build();
    }
    list.forEach((p, i) => controls[i]?.update(p.value));
    const custom = env.activeCustom();
    const del = root.querySelector(".delete");
    del.hidden = custom === null;
    del.textContent = custom === null ? "Delete" : `Delete “${custom}”`;
  }

  root.querySelector(".reset").onclick = () => {
    env.onReset();
    refresh();
  };
  root.querySelector(".save").onclick = () => {
    const nameBox = root.querySelector(".name");
    const name = nameBox.value.trim();
    if (!name) {
      nameBox.focus();
      return;
    }
    const values = env.text(wasm.wmpvis_params_save(h));
    const customs = loadCustoms().filter((c) => !(c.vis === env.visId() && c.name === name));
    customs.push({ vis: env.visId(), name, base: wasm.wmpvis_current_preset(h), values });
    saveCustoms(customs);
    nameBox.value = "";
    env.onPresetsChanged(name);
  };
  root.querySelector(".delete").onclick = () => {
    const name = env.activeCustom();
    if (name === null) return;
    saveCustoms(loadCustoms().filter((c) => !(c.vis === env.visId() && c.name === name)));
    env.onPresetsChanged(null);
  };
  root.querySelector(".close").onclick = () => toggle(false);

  function toggle(on = root.hidden) {
    root.hidden = !on;
    if (on) {
      signature = "";
      refresh();
    }
  }

  return {
    toggle,
    // After the visualization or preset changed.
    changed() {
      if (!root.hidden) {
        signature = "";
        refresh();
      }
    },
  };
}

// Applies custom preset `c`: its base preset, then its values.
export function applyCustom(wasm, h, writeText, c) {
  if (!wasm.wmpvis_select_preset(h, c.base)) return false;
  wasm.wmpvis_params_load(h, writeText(c.values));
  return true;
}

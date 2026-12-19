// @ts-check
import * as api from "./api.js";
import { h } from "./dom.js";
import { search } from "./search.js";
import { label } from "./names.js";

/**
 * @param {number} from
 * @param {number} to
 * @param {boolean} indirect
 * @param {(id:number)=>void} go
 * @param {(hop:api.Hop)=>Promise<void>} open
 */
export function pathView(from, to, indirect, go, open) {
  const result = h("section", {class:"journey", "aria-live":"polite"});
  const run = h("button", {class:"primary"}, "Trace path");
  const possible = h("input", {type:"checkbox", checked:indirect});
  const ids = [from, to];
  let version = 0;
  const reset = () => {
    version++;
    result.replaceChildren();
    run.disabled = !ids.every(Boolean);
  };
  const fields = ["From", "To"].map((name, i) => {
    const input = h("input", {type:"search", id:"endpoint-"+i, autocomplete:"off", spellcheck:"false",
      placeholder:"Function name", role:"combobox", "aria-expanded":"false", "aria-autocomplete":"list", "aria-controls":"matches-"+i});
    const list = h("ul", {id:"matches-"+i, class:"results", hidden:true, role:"listbox"});
    const where = h("small");
    /** @param {api.Hit} sym */
    const select = (sym) => {
      input.value = sym.name;
      ids[i] = sym.id;
      where.textContent = sym.path ? sym.path + ":" + sym.line : "External";
      where.title = where.textContent;
    };
    input.oninput = () => {
      ids[i] = 0;
      where.textContent = "";
      reset();
    };
    search(input, list, (_, hit) => {
      select(hit);
      reset();
      if (run.disabled) fields[1-i].input.focus();
      else run.focus();
    }, true);
    return {input, select, where, node:h("div", {class:"endpoint"},
      h("label", {for:input.id}, name), h("div", {class:"search"}, input, list), where)};
  });
  const swap = h("button", {class:"swap", title:"Reverse direction", "aria-label":"Reverse direction"}, "⇄");
  swap.onclick = () => {
    const [a,b] = fields;
    [a.input.value,b.input.value] = [b.input.value,a.input.value];
    [a.where.textContent,b.where.textContent] = [b.where.textContent,a.where.textContent];
    [a.where.title,b.where.title] = [b.where.title,a.where.title];
    ids.reverse();
    reset();
  };
  const view = h("div", {class:"finder"},
    h("div", {class:"eyebrow"}, "Call graph"),
    h("h1", null, "Find a path"),
    h("div", {class:"endpoints"}, fields[0].node, swap, fields[1].node),
    h("div", {class:"options"}, h("label",null,possible, "Include possible pointer calls"), run),
    result);
  possible.onchange = reset;
  run.onclick = () => {
    const hash = "#/path/" + ids.join("/") + "/" + Number(possible.checked);
    if (hash === location.hash) load();
    else location.hash = hash;
  };
  const error = () => result.replaceChildren(h("p", {class:"warn"}, "Could not load this path. Check the index and choose both functions again."));
  async function load() {
    const stamp = ++version;
    run.disabled = true;
    try {
      if (from && to) result.replaceChildren(h("p",null,"Following calls…"));
      await Promise.all([from,to].map(async (id,i) => {
        if (!id) return;
        const {symbol} = await api.symbol(id);
        if (stamp === version) fields[i].select(symbol);
      }));
      if (stamp !== version) return;
      if (!from || !to) {
        fields[from ? 1 : 0].input.focus();
        return;
      }
      run.disabled = false;
      const hops = await api.trace(from,to,indirect);
      if (stamp !== version || !view.isConnected) return;
      if (!hops.length) {
        result.replaceChildren(h("p", null, indirect ? "No path found in the indexed calls." :
          "No direct path found. Try including possible pointer calls."));
        return;
      }
      const count = hops.length-1;
      const summary = h("h2", null, count === 0 ? "Same function" : count + (count === 1 ? " call" : " calls"),
        h("small", null, hops.some(s => s.via) ? "Possible path" : "Direct path"));
      const steps = h("ol");
      const nodes = hops.map((hop,i) => {
        const sym = hop.sym;
        const source = h("button",{class:"inspect", title:"Show source"},
          h("b", null,sym.name), h("small",null, hop.path ? hop.path+":"+(hop.line ?? sym.line) : "External"));
        source.onclick = () => {
          for (const b of nodes) b.setAttribute("aria-current",String(source === b));
          open(hop).catch(error);
        };
        source.disabled = hop.file == null;
        const step = h("li",{class:hop.via ? "uncertain" : "",style:"--delay:"+Math.min(500,i*65)+"ms"},
          h("span",{class:"step"},String(i+1)),
          h("div",{class:"hop"},source,h("button",{class:"explore",onclick:()=>go(sym.id),title:"Explore "+sym.name},"Map ↗")),
          hop.via ? h("details",{class:"via"},
            h("summary",null, (hop.receiver ? hop.receiver.name + "." + hop.via.name : "Possible via " + label(hop.via,true)),
              h("span",null,"Why?")),
            h("p",null,hop.receiver ? "Bound to a constant table at this call site." :
              "The index found this assignment chain. The actual target depends on runtime state."),
            (hop.evidence ?? []).map(e => h("button", {onclick:() => {
              open({sym:e.value,via:null,file:e.file,line:e.line,path:e.path}).catch(error);
            }},h("b",null,label(e.slot,true)+" ← "+label(e.value,true)),h("span",null,e.path+":"+e.line)))) : null);
        steps.append(step);
        return source;
      });
      result.replaceChildren(summary,steps);
      if (!matchMedia("(max-width: 699px)").matches) nodes[0].click();
    } catch { if (stamp === version) error(); }
  }
  load();
  return view;
}

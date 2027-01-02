// jsdom 31.0.1 under tsn: parse and query a page, change its DOM, dispatch events, and create a window with
// `runScripts: "outside-only"` (jsdom makes that window with vm.createContext(vm.constants.DONT_CONTEXTIFY) and reads
// each JavaScript global into it with vm.runInContext(globalName, window)). Prints the same as
//   node --experimental-strip-types main.ts
// See README.md. tsn has no engine to compile code at run time: in that window only `this` and single names run.
import * as vm from "node:vm";
import { JSDOM, VirtualConsole } from "jsdom";

const html = `<!doctype html>
<html lang="en">
<head><title>Orders</title></head>
<body>
  <h1 class="title">Orders</h1>
  <table id="orders">
    <thead><tr><th>id</th><th>merchant</th><th>amount</th><th>status</th></tr></thead>
    <tbody>
      <tr data-id="1001"><td>1001</td><td>Blue Cafe</td><td>12.50</td><td>paid</td></tr>
      <tr data-id="1002"><td>1002</td><td>Noodle Bar</td><td>8.00</td><td>refunded</td></tr>
      <tr data-id="1003"><td>1003</td><td>Blue Cafe</td><td>23.75</td><td>paid</td></tr>
    </tbody>
  </table>
  <form id="search"><input name="q" value="cafe"><select name="status"><option>all</option><option selected>paid</option></select></form>
  <ul id="log"></ul>
</body>
</html>`;

// 1. Parse and query (no scripts)
{
  const dom = new JSDOM(html, { url: "https://example.test/orders?page=2" });
  const { document } = dom.window;
  console.log("title:", document.title, "| lang:", document.documentElement.lang);
  console.log("location:", dom.window.location.pathname, dom.window.location.search);
  const rows = [...document.querySelectorAll("#orders tbody tr")];
  const table = rows.map((tr) => [...tr.querySelectorAll("td")].map((td) => td.textContent));
  console.log("rows:", JSON.stringify(table));
  const paid = table.filter((r) => r[3] === "paid").reduce((s, r) => s + Number(r[2]), 0);
  console.log("paid total:", paid.toFixed(2));
  const form = document.getElementById("search") as HTMLFormElement;
  const fields = [...form.elements].map((e) => `${(e as HTMLInputElement).name}=${(e as HTMLInputElement).value}`);
  console.log("form:", fields.join("&"));
  console.log("closest:", document.querySelector("td")!.closest("table")!.id, "| matches:", rows[1].matches("[data-id='1002']"));
  dom.window.close();
}

// 2. Change the DOM, events, serialization
{
  const dom = new JSDOM(html);
  const { document } = dom.window;
  const tbody = document.querySelector("#orders tbody")!;
  const tr = document.createElement("tr");
  tr.dataset.id = "1004";
  for (const text of ["1004", "Tea House", "5.20", "paid"]) {
    const td = document.createElement("td");
    td.textContent = text;
    tr.append(td);
  }
  tbody.append(tr);
  tbody.querySelector("[data-id='1002']")!.remove();
  document.querySelector("h1")!.classList.add("updated");
  console.log("ids:", [...tbody.children].map((r) => (r as HTMLElement).dataset.id).join(","));
  console.log("h1:", document.querySelector("h1")!.outerHTML);

  const log = document.getElementById("log")!;
  const seen: string[] = [];
  document.body.addEventListener("click", (e) => seen.push(`body:${(e.target as Element).tagName}`));
  tbody.addEventListener("click", (e) => {
    seen.push(`tbody:${(e.target as Element).textContent}`);
    const li = document.createElement("li");
    li.textContent = `clicked ${(e.target as Element).textContent}`;
    log.append(li);
  });
  const cell = tbody.querySelector("td")!;
  cell.dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true }));
  const custom = new dom.window.CustomEvent("order", { detail: { id: 1001 }, cancelable: true });
  cell.addEventListener("order", (e) => e.preventDefault());
  console.log("events:", seen.join(" "), "| custom cancelled:", !cell.dispatchEvent(custom));
  console.log("log:", log.innerHTML);
  console.log("serialized length:", dom.serialize().length);
  dom.window.close();
}

// 3. A window with a context (runScripts: "outside-only")
{
  const errors: string[] = [];
  const virtualConsole = new VirtualConsole();
  virtualConsole.on("jsdomError", (e) => errors.push(e.message));
  const dom = new JSDOM(html, { runScripts: "outside-only", virtualConsole });
  const ctx = dom.getInternalVMContext();
  const window = dom.window as any;
  console.log("context:", vm.isContext(ctx), "| globals:", ["Object", "Array", "JSON", "Promise", "Math"].map((n) => typeof window[n]).join(","));
  console.log("window object:", vm.runInContext("this", ctx) === window, vm.runInContext("window", ctx) === window, vm.runInContext("globalThis", ctx) === window);
  console.log("document:", vm.runInContext("document", ctx) === window.document, window.document.title);
  console.log("built-ins:", ["Object", "Math", "parseInt"].map((n) => vm.runInContext(n, ctx) === window[n]).join(","));
  window.total = 0;
  window.document.addEventListener("click", (e: any) => (window.total += Number(e.target.closest("tr")?.dataset.id ?? 0)));
  window.document.querySelector("[data-id='1003'] td").click();
  window.document.body.click();
  console.log("total:", vm.runInContext("total", ctx));
  console.log("errors:", errors.length);
  dom.window.close();
}

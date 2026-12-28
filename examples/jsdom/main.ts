// jsdom 31.0.1 under tsn: parse and query a page, change its DOM, dispatch events, and run scripts in a window made by
// `runScripts: "outside-only"` (jsdom makes that window with vm.createContext(vm.constants.DONT_CONTEXTIFY) and reads
// each JavaScript global into it with vm.runInContext(globalName, window)). Prints the same as
//   node --experimental-strip-types main.ts
// See README.md. Code given to node:vm here is a string literal or a template literal without substitutions, written at
// the call: tsn compiles it with the program (it has no engine to compile code it only sees at run time, so even
// "a" + "b" there would be refused when it runs).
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

// 3. Scripts run in the window (runScripts: "outside-only")
{
  const errors: string[] = [];
  const virtualConsole = new VirtualConsole();
  virtualConsole.on("jsdomError", (e) => errors.push(e.message));
  const dom = new JSDOM(html, { runScripts: "outside-only", virtualConsole });
  const ctx = dom.getInternalVMContext();
  const window = dom.window as any;
  console.log("context:", vm.isContext(ctx), "| globals:", ["Object", "Array", "JSON", "Promise", "Math"].map((n) => typeof window[n]).join(","));
  console.log("document.title:", vm.runInContext("document.title", ctx));
  console.log("rows:", vm.runInContext("document.querySelectorAll('#orders tbody tr').length", ctx));
  vm.runInContext(
    `var total = 0;
    function addRow(id, merchant, amount) {
      var tr = document.createElement("tr");
      tr.dataset.id = String(id);
      tr.innerHTML = "<td>" + id + "</td><td>" + merchant + "</td><td>" + amount.toFixed(2) + "</td><td>new</td>";
      document.querySelector("#orders tbody").appendChild(tr);
      total += amount;
      return tr.dataset.id;
    }`,
    ctx,
  );
  console.log("from outside:", window.addRow(2001, "Dumpling Hut", 9.5), window.addRow(2002, "Juice Stand", 4.25), window.total);
  console.log("in the window:", vm.runInContext("total === window.total && typeof addRow", ctx));
  vm.runInContext(
    `var clicks = [];
    document.addEventListener("click", function (e) { clicks.push(e.target.dataset.id || e.target.tagName); });`,
    ctx,
  );
  const added = window.document.querySelector("[data-id='2001']");
  added.click();
  window.document.body.click();
  console.log("clicks:", window.clicks.join(","));
  console.log("window object:", vm.runInContext("this === window && globalThis === window", ctx));
  console.log("errors:", errors.length);
  dom.window.close();
}

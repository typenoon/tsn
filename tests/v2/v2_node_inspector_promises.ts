import inspector from "node:inspector";
import api, { Session, close, url, waitForDebugger } from "node:inspector/promises";

const s = new Session();
console.log(api.Session === Session, s instanceof inspector.Session, api.open === inspector.open);
console.log(url(), close(), s.disconnect(), s.disconnect());
for (const [method, params] of [[4, {}], ["noop", []], ["noop", 1], ["noop", null], ["noop", {}]] as any[]) {
  let phase = "call";
  try {
    const promise = s.post(method, params);
    phase = "await";
    await promise;
    console.log("unexpected success");
  } catch (e: any) {
    console.log(phase, e.name, e.code);
  }
}
try {
  waitForDebugger();
} catch (e: any) {
  console.log(e.name, e.code);
}

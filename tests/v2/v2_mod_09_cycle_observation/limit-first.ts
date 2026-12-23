import { limit } from "./limit.ts";
try {
  console.log("early", limit);
} catch (e) {
  console.log("early", (e as Error).name, (e as Error).message);
}

//= true 42
// The symlink makes tsrs find the package via node_modules, but its source
// and transitive imports are workspace TS. Keep one identity for metadata.
import { Counter } from "@suite/math";

let matches = false;
(Reflect as any).metadata = (key: string, value: any) => () => {
    if (key === "design:paramtypes") matches = value[0] === Counter;
};
function mark(target: Function) {}
@mark
class Handler {
    constructor(readonly service: Counter) {}
}
console.log(matches, new Handler(new Counter()).service.get());

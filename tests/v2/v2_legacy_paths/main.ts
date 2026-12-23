//= 42
// The paths target has type=module, while this compilation emits CommonJS.
import { add } from "@suite/math";
function mark(target: Function) {}
@mark
class Handler {
    run() { return add(15, 27); }
}
console.log(new Handler().run());

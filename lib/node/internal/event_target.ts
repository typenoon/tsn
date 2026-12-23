// Web platform event globals for v2 (Node's lib/internal/event_target.js, lib/internal/abort_controller.js and
// lib/internal/per_context/domexception.js, v24): Event, CustomEvent, EventTarget, DOMException, AbortController,
// AbortSignal. Instance state lives in private fields so the objects carry no own enumerable properties (as in Node, where it
// is in private symbols).
import { invalidArgType, codedError, codedTypeError } from "./errors.ts";
import { defineGlobal } from "./globals.ts";

// ---- DOMException ----

const domCodes: { [k: string]: number } = {
  IndexSizeError: 1, DOMStringSizeError: 2, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5,
  NoDataAllowedError: 6, NoModificationAllowedError: 7, NotFoundError: 8, NotSupportedError: 9, InUseAttributeError: 10,
  InvalidStateError: 11, SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15,
  ValidationError: 16, TypeMismatchError: 17, SecurityError: 18, NetworkError: 19, AbortError: 20, URLMismatchError: 21,
  QuotaExceededError: 22, TimeoutError: 23, InvalidNodeTypeError: 24, DataCloneError: 25,
};

export class DOMException extends Error {
  constructor(message?: string, options?: string | { name?: string; cause?: unknown }) {
    super(message === undefined ? "" : String(message));
    let name = "Error";
    if (options !== undefined && options !== null && typeof options === "object") {
      if ("cause" in options) {
        Object.defineProperty(this, "cause", { value: options.cause, writable: true, enumerable: false, configurable: true });
      }
      if (options.name !== undefined) name = String(options.name);
    } else if (options !== undefined) {
      name = String(options);
    }
    Object.defineProperty(this, "name", { value: name, writable: true, enumerable: false, configurable: true });
  }
  get code(): number {
    const c = domCodes[this.name];
    return c === undefined ? 0 : c;
  }
  static readonly INDEX_SIZE_ERR = 1;
  static readonly DOMSTRING_SIZE_ERR = 2;
  static readonly HIERARCHY_REQUEST_ERR = 3;
  static readonly WRONG_DOCUMENT_ERR = 4;
  static readonly INVALID_CHARACTER_ERR = 5;
  static readonly NO_DATA_ALLOWED_ERR = 6;
  static readonly NO_MODIFICATION_ALLOWED_ERR = 7;
  static readonly NOT_FOUND_ERR = 8;
  static readonly NOT_SUPPORTED_ERR = 9;
  static readonly INUSE_ATTRIBUTE_ERR = 10;
  static readonly INVALID_STATE_ERR = 11;
  static readonly SYNTAX_ERR = 12;
  static readonly INVALID_MODIFICATION_ERR = 13;
  static readonly NAMESPACE_ERR = 14;
  static readonly INVALID_ACCESS_ERR = 15;
  static readonly VALIDATION_ERR = 16;
  static readonly TYPE_MISMATCH_ERR = 17;
  static readonly SECURITY_ERR = 18;
  static readonly NETWORK_ERR = 19;
  static readonly ABORT_ERR = 20;
  static readonly URL_MISMATCH_ERR = 21;
  static readonly QUOTA_EXCEEDED_ERR = 22;
  static readonly TIMEOUT_ERR = 23;
  static readonly INVALID_NODE_TYPE_ERR = 24;
  static readonly DATA_CLONE_ERR = 25;
}

// ---- Event ----

// Node dispatches on one target. During a dispatch currentTarget is target and
// eventPhase is AT_TARGET. Outside it they are null and NONE, even on redispatch.
// Keep the independent flags in one slot of the private state object.
const Bubbles = 1, Cancelable = 2, Composed = 4;
const DefaultPrevented = 8, Stop = 16, StopImmediate = 32;
const Canceled = Cancelable | DefaultPrevented;

interface EvState {
  type: string;
  flags: number;
  timeStamp: number;
  target: any;
  dispatching: boolean;
}
let evState: (e: unknown) => EvState | undefined;

function ev(e: unknown): EvState {
  const s = evState(e);
  if (s === undefined) throw codedTypeError("ERR_INVALID_THIS", 'Value of "this" must be of type Event');
  return s;
}

const startTime = Date.now();
const noOptions: { bubbles?: boolean; cancelable?: boolean; composed?: boolean } = {};

export class Event {
  #s: EvState;
  static {
    evState = (e) => (typeof e === "object" && e !== null && #s in e ? e.#s : undefined);
  }
  constructor(...args: [type: string, options?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean }]) {
    const type = args[0], options = args[1];
    if (args.length === 0) throw codedTypeError("ERR_MISSING_ARGS", 'The "type" argument must be specified');
    if (options !== undefined && options !== null && typeof options !== "object") throw invalidArgType("options", "object", options);
    const o = options === undefined || options === null ? noOptions : options;
    this.#s = {
      type: String(type),
      flags: (o.bubbles ? Bubbles : 0) | (o.cancelable ? Cancelable : 0) | (o.composed ? Composed : 0),
      timeStamp: Date.now() - startTime, target: null, dispatching: false,
    };
  }
  get type(): string { return ev(this).type; }
  get bubbles(): boolean { return (ev(this).flags & Bubbles) !== 0; }
  get cancelable(): boolean { return (ev(this).flags & Cancelable) !== 0; }
  get composed(): boolean { return (ev(this).flags & Composed) !== 0; }
  get defaultPrevented(): boolean { return (ev(this).flags & Canceled) === Canceled; }
  get timeStamp(): number { return ev(this).timeStamp; }
  get isTrusted(): boolean { return false; }
  get target(): any { return ev(this).target; }
  get currentTarget(): any { const s = ev(this); return s.dispatching ? s.target : null; }
  get srcElement(): any { return ev(this).target; }
  get eventPhase(): number { return ev(this).dispatching ? 2 : 0; }
  get returnValue(): boolean { return (ev(this).flags & Canceled) !== Canceled; }
  get cancelBubble(): boolean { return (ev(this).flags & Stop) !== 0; }
  set cancelBubble(v: boolean) { if (v) ev(this).flags |= Stop; }
  preventDefault(): void { ev(this).flags |= DefaultPrevented; }
  stopPropagation(): void { ev(this).flags |= Stop; }
  stopImmediatePropagation(): void { ev(this).flags |= Stop | StopImmediate; }
  composedPath(): any[] { const s = ev(this); return s.dispatching ? [s.target] : []; }
  static readonly NONE = 0;
  static readonly CAPTURING_PHASE = 1;
  static readonly AT_TARGET = 2;
  static readonly BUBBLING_PHASE = 3;
}

export class CustomEvent<T = any> extends Event {
  #detail: T | null;
  constructor(...args: [type: string, options?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean; detail?: T }]) {
    if (args.length === 0) throw codedTypeError("ERR_MISSING_ARGS", 'The "type" argument must be specified');
    super(args[0], args[1]);   // (no spread: it would copy the array twice for every event)
    const options = args[1];
    this.#detail = options !== undefined && options !== null && options.detail !== undefined ? options.detail : null;
  }
  get detail(): T | null { return #detail in this ? this.#detail : (undefined as any); }
}

// ---- EventTarget ----

// The listeners of a type are a list, as in Node: a listener added while the event is dispatched runs unless the last one added it,
// and one removed meanwhile still leads to the ones after it.
interface Listener {
  prev: Listener | undefined; // (the first of a list stands for no listener)
  next: Listener | undefined;
  fn: any;
  capture: boolean;
  once: boolean;
  passive: boolean;
  removed: boolean;
  resist: boolean; // events.addAbortListener's: runs although an earlier listener called stopImmediatePropagation
  abortCleanup?: () => void;
}
// the option of such a listener (Node's kResistStopPropagation)
export const kResistStop = Symbol("kResistStopPropagation");
const others = new WeakMap<object, Map<string, Listener>>(); // of objects that EventTarget's methods are called on, and not its constructor
let listenersOf: (t: object) => Map<string, Listener>;

function unlink(target: EventTarget, type: string, l: Listener): void {
  if (l.removed) return;
  l.removed = true;
  l.prev!.next = l.next;
  if (l.next !== undefined) l.next.prev = l.prev;
  const c = l.abortCleanup;
  if (c !== undefined) {
    l.abortCleanup = undefined;
    c();
  }
  if (type === "abort") {
    const st = sigState(target);
    if (st !== undefined && st.abortListeners > 0) {
      st.abortListeners--;
      if (st.abortListeners === 0 && st.sources !== undefined) {
        releaseStrongDeps(target as unknown as AbortSignal, st);
      }
    }
  }
}

function reportListenerError(err: unknown): void {
  // Node reports an exception thrown by a listener as an uncaught exception, after the dispatch
  queueMicrotask(() => { throw err; });
}

export class EventTarget {
  #m: Map<string, Listener> = new Map();
  static {
    listenersOf = (t) => {
      if (#m in t) return t.#m;
      let m = others.get(t);
      if (m === undefined) others.set(t, m = new Map());
      return m;
    };
  }
  addEventListener(...args: [type: string, listener: any, options?: boolean | { once?: boolean; capture?: boolean; passive?: boolean; signal?: AbortSignal }]): void {
    let type = args[0];
    const listener = args[1], options = args[2];
    if (args.length < 2) throw codedTypeError("ERR_MISSING_ARGS", 'The "type" and "listener" arguments must be specified');
    if (listener === null || listener === undefined) return;
    if (typeof listener !== "function" && typeof listener !== "object") throw invalidArgType("listener", "EventListener", listener);
    let capture = false, once = false, passive = false, resist = false;
    let signal: AbortSignal | undefined = undefined;
    if (typeof options === "boolean") capture = options;
    else if (options !== undefined && options !== null) {
      capture = !!options.capture;
      once = !!options.once;
      passive = !!options.passive;
      signal = options.signal;
      resist = !!(options as Record<symbol, unknown>)[kResistStop];
    }
    if (signal !== undefined && signal.aborted) return;
    type = String(type);
    const m = listenersOf(this);
    let list = m.get(type);
    if (list === undefined) {
      list = { prev: undefined, next: undefined, fn: null, capture: false, once: false, passive: false, removed: false, resist: false };
      m.set(type, list);
    }
    let last = list;
    while (last.next !== undefined) {
      last = last.next;
      if (last.fn === listener && last.capture === capture) return;
    }
    const node: Listener = { prev: last, next: undefined, fn: listener, capture, once, passive, removed: false, resist };
    last.next = node;
    if (signal !== undefined) {
      const onAbort = () => {
        node.abortCleanup = undefined;
        this.removeEventListener(type, listener, capture);
      };
      node.abortCleanup = () => { signal!.removeEventListener("abort", onAbort); };
      signal.addEventListener("abort", onAbort, { once: true });
    }
    if (type === "abort") {
      const st = sigState(this);
      if (st !== undefined) {
        st.abortListeners++;
        if (st.abortListeners === 1 && !st.aborted && st.sources !== undefined) {
          for (const src of st.sources) {
            const ss = sigState(src);
            if (ss !== undefined && !ss.aborted) {
              if (ss.strongDeps === undefined) ss.strongDeps = new Set();
              ss.strongDeps.add(this as unknown as AbortSignal);
            }
          }
        }
      }
    }
  }
  removeEventListener(type: string, listener: any, options?: boolean | { capture?: boolean }): void {
    // Node reads `options?.capture === true` here: a boolean `true` (unlike in addEventListener) means no capture
    const capture = typeof options === "object" && options !== null && options.capture === true;
    const t = String(type);
    const list = listenersOf(this).get(t);
    if (list === undefined) return;
    for (let l = list.next; l !== undefined; l = l.next) {
      if (l.fn === listener && l.capture === capture) {
        unlink(this, t, l);
        return;
      }
    }
  }
  dispatchEvent(event: Event): boolean {
    const s = evState(event);
    if (s === undefined) throw invalidArgType("event", "Event", event);
    if (s.dispatching) throw codedError("ERR_EVENT_RECURSION", `The event "${s.type}" is already being dispatched`);
    s.dispatching = true;
    s.target = this;
    const list = listenersOf(this).get(s.type);
    if (list !== undefined) {
      let next: Listener | undefined;
      for (let l = list.next; l !== undefined; l = next) {
        next = l.next;
        if (l.removed || ((s.flags & StopImmediate) !== 0 && !l.resist)) continue;
        if (l.once) unlink(this, s.type, l);
        try {
          const fn = l.fn;
          if (typeof fn === "function") fn.call(this, event);
          else if (fn !== null && typeof fn.handleEvent === "function") fn.handleEvent(event);
        } catch (err) {
          reportListenerError(err);
        }
      }
    }
    s.dispatching = false;
    return (s.flags & Canceled) !== Canceled;
  }
}

// events.listenerCount uses the size of the listener list in Node. Here the head is a sentinel,
// and removed entries are unlinked, so only count its successors. Look up the key without coercion.
export function countEventTargetListeners(target: EventTarget, type: string | symbol): number {
  const list = listenersOf(target).get(type as string);
  if (list === undefined) return 0;
  let count = 0;
  for (let l = list.next; l !== undefined; l = l.next) count++;
  return count;
}

// ---- AbortSignal / AbortController ----

interface SigState {
  aborted: boolean;
  reason: unknown;
  onabort: any;
  handlerAdded: boolean; // the onabort event handler's listener is registered (where it was first set, like the DOM's)
  abortListeners: number;
  sources?: AbortSignal[];
  selfRef?: WeakRef<AbortSignal>;
  deps?: Set<WeakRef<AbortSignal>>;
  depsPruneAt: number;
  strongDeps?: Set<AbortSignal>;
}
let sigState: (t: unknown) => SigState | undefined;
let constructing = false;

function releaseStrongDeps(signal: AbortSignal, st: SigState): void {
  if (st.sources === undefined) return;
  for (const src of st.sources) {
    const ss = sigState(src);
    if (ss !== undefined && ss.strongDeps !== undefined) ss.strongDeps.delete(signal);
  }
}

function pruneDeps(st: SigState): void {
  const deps = st.deps;
  if (deps === undefined) return;
  for (const ref of deps) {
    if (ref.deref() === undefined) deps.delete(ref);
  }
  st.depsPruneAt = deps.size < 8 ? 16 : deps.size * 2;
}

function sig(t: unknown): SigState {
  const s = sigState(t);
  if (s === undefined) throw codedTypeError("ERR_INVALID_THIS", 'Value of "this" must be of type AbortSignal');
  return s;
}

function newSignal(): AbortSignal {
  constructing = true;
  const s = new AbortSignal();
  constructing = false;
  return s;
}

function abortSignal(signal: AbortSignal, reason: unknown): void {
  const s = sig(signal);
  if (s.aborted) return;
  s.aborted = true;
  setShown(signal, "aborted", true);
  s.reason = reason === undefined ? new DOMException("This operation was aborted", "AbortError") : reason;
  if (s.sources !== undefined) {
    releaseStrongDeps(signal, s);
    if (s.selfRef !== undefined) {
      for (const src of s.sources) {
        const ss = sigState(src);
        if (ss !== undefined && ss.deps !== undefined) ss.deps.delete(s.selfRef);
      }
      s.selfRef = undefined;
    }
    s.sources = undefined;
  }
  const deps = s.deps;
  const strong = s.strongDeps;
  s.deps = undefined;
  s.strongDeps = undefined;
  signal.dispatchEvent(new Event("abort"));
  if (deps !== undefined) {
    for (const ref of deps) {
      const dep = ref.deref();
      if (dep !== undefined) abortSignal(dep, s.reason);
    }
  }
  if (strong !== undefined) {
    for (const dep of strong) abortSignal(dep, s.reason);
  }
}

// Node prints `AbortSignal { aborted: false }` and `AbortController { signal: AbortSignal { ... } }` (custom inspect); v2's
// inspect has no custom hook, so these are own enumerable read-only data properties (redefined when the signal aborts)
function setShown(o: object, k: string, v: unknown): void {
  Object.defineProperty(o, k, { value: v, writable: false, enumerable: true, configurable: true });
}

export class AbortSignal extends EventTarget {
  declare readonly aborted: boolean;
  #s: SigState;
  static {
    sigState = (t) => (typeof t === "object" && t !== null && #s in t ? t.#s : undefined);
  }
  constructor() {
    if (!constructing) throw codedTypeError("ERR_ILLEGAL_CONSTRUCTOR", "Illegal constructor");
    super();
    this.#s = { aborted: false, reason: undefined, onabort: null, handlerAdded: false, abortListeners: 0, depsPruneAt: 16 };
    setShown(this, "aborted", false);
  }
  get reason(): unknown { return sig(this).reason; }
  get onabort(): any { return sig(this).onabort; }
  set onabort(f: any) {
    const s = sig(this);
    s.onabort = typeof f === "function" ? f : null;
    if (s.onabort !== null && !s.handlerAdded) {
      s.handlerAdded = true;
      const self = this;
      this.addEventListener("abort", function (e: Event) {
        const h = s.onabort;
        if (typeof h === "function") h.call(self, e);
      });
    }
  }
  throwIfAborted(): void {
    const s = sig(this);
    if (s.aborted) throw s.reason;
  }
  static abort(reason?: unknown): AbortSignal {
    const s = newSignal();
    abortSignal(s, reason);
    return s;
  }
  static timeout(ms: number): AbortSignal {
    if (typeof ms !== "number") throw invalidArgType("delay", "number", ms);
    const s = newSignal();
    const tm: any = setTimeout(() => abortSignal(s, new DOMException("The operation was aborted due to timeout", "TimeoutError")), ms);
    // Node's timeout signal does not keep the process alive (v2 timers have no unref yet: then it does)
    if (tm !== null && typeof tm === "object" && typeof tm.unref === "function") tm.unref();
    return s;
  }
  static any(signals: AbortSignal[]): AbortSignal {
    const s = newSignal();
    const srcs: AbortSignal[] = [];
    for (const x of signals) {
      if (x.aborted) {
        abortSignal(s, x.reason);
        return s;
      }
      const xs = sig(x);
      if (xs.sources !== undefined) {
        for (const root of xs.sources) {
          if (!srcs.includes(root)) srcs.push(root);
        }
      } else if (!srcs.includes(x)) {
        srcs.push(x);
      }
    }
    if (srcs.length > 0) {
      const st = sig(s);
      const ref = new WeakRef(s);
      st.sources = srcs;
      st.selfRef = ref;
      for (const x of srcs) {
        const xs = sig(x);
        if (xs.deps === undefined) xs.deps = new Set();
        else if (xs.deps.size >= xs.depsPruneAt) pruneDeps(xs);
        xs.deps.add(ref);
      }
    }
    return s;
  }
}

export class AbortController {
  declare readonly signal: AbortSignal;
  constructor() {
    setShown(this, "signal", newSignal());
  }
  abort(reason?: unknown): void {
    abortSignal(this.signal, reason);
  }
}
// the globals this module implements (nodelib::GLOBALS) on the global object
for (const [k, v] of [["Event", Event], ["CustomEvent", CustomEvent], ["EventTarget", EventTarget], ["DOMException", DOMException], ["AbortController", AbortController], ["AbortSignal", AbortSignal]] as [string, unknown][]) defineGlobal(k, v);

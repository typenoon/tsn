// Port of Node.js v24.22.2 lib/internal/util/{debounce,throttle}.js.
// Copyright Node.js contributors. MIT terms in THIRD_PARTY_NOTICES.md.
// Use tsn's monotonic clock, Timeout, promises and abort listener in place of
// the private timers/util bindings. The callback receiver is the wrapper itself.
import { addAbortListener } from "../events.ts";
import { AbortError, codedError, invalidArgValue, outOfRange, validateAbortSignal } from "./errors.ts";
import { validateBoolean, validateFunction, validateNumber, validateObject } from "./validators.ts";

type Fn = (...args: any[]) => any;
type Call = { promise: Promise<unknown>; resolve: (value: unknown) => void; reject: (error: unknown) => void };
type Queued = Call & { args: unknown[] };
type DebounceOptions = { leading?: boolean; rejectOnCancel?: boolean; signal?: AbortSignal };
type ThrottleOptions = { concurrency?: number; maxPending?: number; strict?: boolean; overflow?: string; signal?: AbortSignal };
const timeoutMax = 2147483647;
const empty = Object.create(null);

function integer(n: number, name: string, min: number, max: number = Number.MAX_SAFE_INTEGER): void {
  validateNumber(n, name);
  if (!Number.isInteger(n)) throw outOfRange(name, "an integer", n);
  if (n < min || n > max) throw outOfRange(name, `>= ${min} && <= ${max}`, n);
}

function method(value: Fn) {
  return { value, writable: true, enumerable: true, configurable: true };
}

function cancellation(reason: unknown): AbortError {
  return reason === undefined ? new AbortError() : new AbortError(undefined, reason);
}

// Like Node's markPromiseAsHandled, keep the original rejected promise available
// to the caller. tsn has no direct JS binding for the handled bit.
function handled(promise: Promise<unknown>): void {
  promise.catch(() => {});
}

export function debounce(fn: Fn, wait: number, options: DebounceOptions = empty) {
  validateFunction(fn, "fn");
  integer(wait, "wait", 0, timeoutMax);
  validateObject(options, "options");
  const { leading = false, rejectOnCancel = false, signal } = options;
  validateBoolean(leading, "options.leading");
  validateBoolean(rejectOnCancel, "options.rejectOnCancel");
  validateAbortSignal(signal, "options.signal");
  if (signal?.aborted) throw new AbortError(undefined, signal.reason);

  let timer: ReturnType<typeof setTimeout> | undefined;
  let refed = true;
  let aborted: AbortError | undefined;
  let args: unknown[] | undefined;
  let calls: Call[] = [];

  function rejectPending(error: AbortError) {
    const group = calls;
    calls = [];
    for (let i = 0; i < group.length; i++) group[i].reject(error);
  }
  function stop(error: AbortError) {
    if (timer === undefined) return;
    clearTimeout(timer);
    timer = undefined;
    args = undefined;
    rejectPending(error);
  }
  function cancel(reason?: unknown) {
    if (timer !== undefined) stop(cancellation(reason));
  }
  function abort() {
    if (aborted === undefined) aborted = cancellation(signal!.reason);
    stop(aborted);
  }
  function ref() { refed = true; timer?.ref(); return debounced; }
  function unref() { refed = false; timer?.unref(); return debounced; }

  function invoke(values: unknown[], group: Call[]) {
    let result: unknown;
    try {
      if (signal?.aborted) {
        abort();
        throw aborted;
      }
      result = Reflect.apply(fn, debounced, values);
    } catch (error) {
      for (let i = 0; i < group.length; i++) group[i].reject(error);
      return;
    }
    for (let i = 0; i < group.length; i++) group[i].resolve(result);
  }
  function onTimeout() {
    // Detach the entire group before calling user code, which may call us again.
    timer = undefined;
    const values = args;
    args = undefined;
    const group = calls;
    calls = [];
    if (group.length !== 0) invoke(values!, group);
  }
  function flush() {
    if (calls.length === 0) return;
    clearTimeout(timer);
    onTimeout();
  }
  function debounced(...values: unknown[]): Promise<unknown> {
    if (signal?.aborted) abort();
    if (aborted !== undefined) return Promise.reject(aborted);
    const immediate = leading && timer === undefined;
    if (timer === undefined) {
      timer = setTimeout(onTimeout, wait);
      if (!refed) timer.unref();
    } else {
      if (calls.length !== 0) {
        handled(calls[calls.length - 1].promise);
        if (rejectOnCancel) rejectPending(new AbortError("The debounced call was superseded"));
      }
      timer.refresh();
    }
    if (signal?.aborted) {
      abort();
      return Promise.reject(aborted);
    }
    const call: Call = (Promise as any).withResolvers();
    if (immediate) invoke(values, [call]);
    else {
      calls.push(call);
      args = values;
    }
    return call.promise;
  }
  Object.defineProperties(debounced, {
    cancel: method(cancel), flush: method(flush), ref: method(ref), unref: method(unref),
    pending: { get() { return calls.length ? calls[calls.length - 1].promise : null; } },
    pendingCount: { get() { return calls.length; } },
    length: { configurable: true, value: fn.length },
    name: { configurable: true, value: fn.name },
  });
  if (signal !== undefined) addAbortListener(signal, abort);
  return debounced;
}

function clock(): number {
  return Math.floor(performance.now());
}

export function throttle(fn: Fn, limit: number, interval: number, options: ThrottleOptions = empty) {
  validateFunction(fn, "fn");
  integer(limit, "limit", 1);
  integer(interval, "interval", 0, timeoutMax);
  validateObject(options, "options");
  const { concurrency = Infinity, maxPending = Infinity, overflow = "queue", signal, strict = false } = options;
  if (concurrency !== Infinity) integer(concurrency, "options.concurrency", 1);
  if (maxPending !== Infinity) integer(maxPending, "options.maxPending", 0);
  if (overflow !== "queue" && overflow !== "drop")
    throw invalidArgValue("options.overflow", overflow, "must be one of: 'queue', 'drop'");
  validateAbortSignal(signal, "options.signal");
  validateBoolean(strict, "options.strict");
  if (signal?.aborted) throw new AbortError(undefined, signal.reason);

  let timer: ReturnType<typeof setTimeout> | undefined;
  let aborted: AbortError | undefined;
  let refed = true;
  let active = 0;
  let queue: (Queued | undefined)[] = [];
  let head = 0;
  let ticks: number[] = [];
  let first = 0;
  let start: number | undefined;
  let count = 0;

  function pendingCount() { return queue.length - head; }
  function dequeue(): Queued {
    const call = queue[head]!;
    queue[head++] = undefined;
    if (head === queue.length) {
      queue = [];
      head = 0;
    } else if (head > 1024 && head * 2 >= queue.length) {
      queue = queue.slice(head);
      head = 0;
    }
    return call;
  }
  function stop(error: AbortError) {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
    ticks = [];
    first = 0;
    count = 0;
    start = undefined;
    const calls = queue;
    const index = head;
    queue = [];
    head = 0;
    for (let i = index; i < calls.length; i++) calls[i]!.reject(error);
  }
  function cancel(reason?: unknown) { stop(cancellation(reason)); }
  function abort() {
    if (aborted === undefined) aborted = cancellation(signal!.reason);
    stop(aborted);
  }
  function ref() { refed = true; timer?.ref(); return throttled; }
  function unref() { refed = false; timer?.unref(); return throttled; }

  function firstLive(now: number) {
    let i = first;
    while (i < ticks.length && now - ticks[i] >= interval) i++;
    return i;
  }
  // Inspecting capacity must not start a new window.
  function hasImmediateCapacity() {
    if (signal?.aborted || pendingCount() !== 0 || active >= concurrency) return false;
    const now = clock();
    if (strict) return ticks.length - firstLive(now) < limit;
    return start === undefined || now - start >= interval || count < limit;
  }
  function hasCapacity(now: number): boolean {
    if (strict) {
      first = firstLive(now);
      if (first === ticks.length) {
        ticks = [];
        first = 0;
      } else if (first > 1024 && first * 2 >= ticks.length) {
        ticks = ticks.slice(first);
        first = 0;
      }
      return ticks.length - first < limit;
    }
    if (start === undefined || now - start >= interval) {
      start = now;
      count = 0;
    }
    return count < limit;
  }
  function reserve(now: number) {
    if (strict) ticks.push(now);
    else count++;
  }
  function settled() {
    active--;
    drain();
  }
  function invoke(call: Queued) {
    active++;
    let result: Promise<unknown>;
    try {
      result = Promise.resolve(Reflect.apply(fn, throttled, call.args));
    } catch (error) {
      result = Promise.reject(error);
    }
    call.resolve(result);
    result.then(settled, settled);
  }
  function onTimeout() {
    timer = undefined;
    drain();
  }
  function schedule() {
    if (timer !== undefined || pendingCount() === 0 || active >= concurrency) return;
    const now = clock();
    if (hasCapacity(now)) {
      drain();
      return;
    }
    timer = setTimeout(onTimeout, (strict ? ticks[first] : start!) + interval - now);
    if (!refed) timer.unref();
  }
  function drain() {
    if (signal?.aborted) {
      abort();
      return;
    }
    while (pendingCount() !== 0 && active < concurrency) {
      const now = clock();
      if (!hasCapacity(now)) break;
      const call = dequeue();
      reserve(now);
      invoke(call);
    }
    schedule();
  }
  function throttled(...args: unknown[]): Promise<unknown> {
    if (signal?.aborted) abort();
    if (aborted !== undefined) return Promise.reject(aborted);
    const now = clock();
    const immediate = pendingCount() === 0 && active < concurrency && hasCapacity(now);
    if (!immediate && (overflow === "drop" || pendingCount() >= maxPending)) {
      const dropped = Promise.reject(codedError("ERR_THROTTLED", "The call was dropped by the throttled function"));
      handled(dropped);
      return dropped;
    }
    const call: Queued = (Promise as any).withResolvers();
    call.args = args;
    if (immediate) {
      reserve(now);
      invoke(call);
    } else {
      queue.push(call);
      schedule();
    }
    return call.promise;
  }
  Object.defineProperties(throttled, {
    cancel: method(cancel), hasImmediateCapacity: method(hasImmediateCapacity), ref: method(ref), unref: method(unref),
    pending: { get() { return pendingCount() ? queue[queue.length - 1]!.promise : null; } },
    pendingCount: { get: pendingCount },
    activeCount: { get() { return active; } },
    length: { configurable: true, value: fn.length },
    name: { configurable: true, value: fn.name },
  });
  if (signal !== undefined) addAbortListener(signal, abort);
  return throttled;
}

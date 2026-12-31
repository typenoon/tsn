// tsn2_node.h — the native layer of Node's built-in modules in v2 (lib/node/*.ts, src/nodelib.rs).
//
// ABI: a lib file declares `declare function __tsn2_xxx(a: …, b: …): …`; a call compiles to the C call
// `__tsn2_xxx(a, b)` with every argument and the result a TsnV (missing arguments are undefined). Natives keep to
// primitives (numbers, strings, booleans, arrays of them) at the boundary where they can: object shapes are built in
// TypeScript. System-call logic is ported from v1's rt/tsn_node.h.
//
// Errors: a failing system call throws a Node-shaped error (code / errno / syscall / path, see tsn2_node_throw) through
// the pending-exception flag (design §8.1).
#ifndef TSN2_NODE_H
#define TSN2_NODE_H
#include <errno.h>
#include <limits.h>
#include <unistd.h>
#include <time.h>
#include <sys/utsname.h>
#ifdef __APPLE__
#include <crt_externs.h>
#include <mach-o/dyld.h>
#include <sys/sysctl.h>
#include <sys/time.h>
#include <mach/mach.h>
#include <mach/mach_host.h>
#include <mach/processor_info.h>
#endif

extern char **environ;

// ---- strings at the boundary: the OS speaks UTF-8 ----
// tsn2_node_utf8: a JS string as malloc'd UTF-8 bytes (NUL-terminated; *n = byte count; lone surrogates become U+FFFD like
// Node's Buffer.from(s, "utf8")); tsn2_node_from_utf8: bytes → a JS string (invalid sequences become U+FFFD).
#ifdef TSN2_STR_H
TSN2_FN char *tsn2_node_utf8(TsnV v, size_t *n) {
  TsnBuf2 b = {0}; tsn2_str_utf8out(&b, tsn2_s(tsn2_isstr(v) ? v : tsn2_tostr(v)));
  if (n) *n = b.n;
  tsn2_bput(&b, "", 1);
  return b.p;
}
TSN2_FN TsnV tsn2_node_from_utf8(const char *p, size_t n) { return tsn2_sv(tsn2_str_utf8(p, n)); }
#else
TSN2_FN char *tsn2_node_utf8(TsnV v, size_t *n) {
  TsnStr2 *s = tsn2_s(tsn2_isstr(v) ? v : tsn2_tostr(v));
  char *p = (char *)malloc((size_t)s->len + 1);
  memcpy(p, s->b, s->len); p[s->len] = 0;
  if (n) *n = s->len;
  return p;
}
TSN2_FN TsnV tsn2_node_from_utf8(const char *p, size_t n) { return tsn2_str_lit(p, n); }
#endif
TSN2_FN char *tsn2_node_cstr(TsnV v) { return tsn2_node_utf8(v, NULL); }
TSN2_FN TsnV tsn2_node_str(const char *p) { return tsn2_node_from_utf8(p, strlen(p)); }
// arrays built from C: the values made so far live in a malloc'd array the GC cannot see, so it is filled with
// undefined and scanned conservatively for the scope
#define TSN2_NODE_ROOT_ARR(a, n) TSN2_TMP_ROOTS(a, n)
TSN2_FN TsnV *tsn2_node_vals(size_t n) {
  TsnV *a = (TsnV *)malloc(sizeof(TsnV) * (n ? n : 1));
  if (!a) { fputs("tsn: out of memory\n", stderr); exit(134); }
  for (size_t i = 0; i < n; i++) a[i] = TSN2_UNDEF;
  return a;
}
TSN2_FN TsnV tsn2_node_strs(int n, char **v) {
  TsnV *a = tsn2_node_vals((size_t)(n > 0 ? n : 0));
  TSN2_NODE_ROOT_ARR(a, n > 0 ? n : 0);
  for (int i = 0; i < n; i++) a[i] = tsn2_node_str(v[i]);
  TsnV r = tsn2_new_arr((uint32_t)n, a);
  free(a);
  return r;
}
TSN2_FN int tsn2_node_int(TsnV v) { return (int)tsn2_toi32(tsn2_tonum(v)); }

// error number → Node's code and libuv's description text.
static const struct { int no; const char *name; const char *msg; } tsn2_node_errs[] = {
  { E2BIG, "E2BIG", "argument list too long" }, { EACCES, "EACCES", "permission denied" }, { EAGAIN, "EAGAIN", "resource temporarily unavailable" },
  { EBADF, "EBADF", "bad file descriptor" }, { EBUSY, "EBUSY", "resource busy or locked" }, { EEXIST, "EEXIST", "file already exists" },
  { EFAULT, "EFAULT", "bad address in system call argument" }, { EFBIG, "EFBIG", "file too large" }, { EINTR, "EINTR", "interrupted system call" },
  { EINVAL, "EINVAL", "invalid argument" }, { EIO, "EIO", "i/o error" }, { EISDIR, "EISDIR", "illegal operation on a directory" },
  { ELOOP, "ELOOP", "too many symbolic links encountered" }, { EMFILE, "EMFILE", "too many open files" }, { EMLINK, "EMLINK", "too many links" },
  { ENAMETOOLONG, "ENAMETOOLONG", "name too long" }, { ENFILE, "ENFILE", "file table overflow" }, { ENODEV, "ENODEV", "no such device" },
  { ENOENT, "ENOENT", "no such file or directory" }, { ENOMEM, "ENOMEM", "not enough memory" }, { ENOSPC, "ENOSPC", "no space left on device" },
  { ENOSYS, "ENOSYS", "function not implemented" }, { ENOTDIR, "ENOTDIR", "not a directory" }, { ENOTEMPTY, "ENOTEMPTY", "directory not empty" },
  { ENOTSUP, "ENOTSUP", "operation not supported on socket" }, { ENXIO, "ENXIO", "no such device or address" }, { EPERM, "EPERM", "operation not permitted" },
  { EPIPE, "EPIPE", "broken pipe" }, { ERANGE, "ERANGE", "result too large" }, { EROFS, "EROFS", "read-only file system" },
  { ESPIPE, "ESPIPE", "invalid seek" }, { ESRCH, "ESRCH", "no such process" }, { ETXTBSY, "ETXTBSY", "text file is busy" }, { EXDEV, "EXDEV", "cross-device link not permitted" },
  // sockets / network (used by node:net, node:http)
  { EADDRINUSE, "EADDRINUSE", "address already in use" }, { EADDRNOTAVAIL, "EADDRNOTAVAIL", "address not available" }, { ECONNREFUSED, "ECONNREFUSED", "connection refused" },
  { ECONNRESET, "ECONNRESET", "connection reset by peer" }, { ECANCELED, "ECANCELED", "operation canceled" }, { ECONNABORTED, "ECONNABORTED", "software caused connection abort" }, { ENOTSOCK, "ENOTSOCK", "socket operation on non-socket" },
  { ETIMEDOUT, "ETIMEDOUT", "connection timed out" }, { EHOSTUNREACH, "EHOSTUNREACH", "no route to host" }, { ENETUNREACH, "ENETUNREACH", "network is unreachable" },
  { ENOTCONN, "ENOTCONN", "transport endpoint is not connected" }, { ESHUTDOWN, "ESHUTDOWN", "cannot send after transport endpoint shutdown" }, { EISCONN, "EISCONN", "transport endpoint is already connected" },
  { ENOBUFS, "ENOBUFS", "no buffer space available" },
  { EALREADY, "EALREADY", "operation already in progress" }, { EINPROGRESS, "EINPROGRESS", "operation now in progress" }, { EAFNOSUPPORT, "EAFNOSUPPORT", "address family not supported by protocol" },
  { EOPNOTSUPP, "EOPNOTSUPP", "operation not supported" }, { EPROTONOSUPPORT, "EPROTONOSUPPORT", "protocol not supported" }, { EPROTOTYPE, "EPROTOTYPE", "protocol wrong type for socket" },
};
TSN2_FN const char *tsn2_errname(int e) { for (size_t i = 0; i < sizeof tsn2_node_errs / sizeof tsn2_node_errs[0]; i++) if (tsn2_node_errs[i].no == e) return tsn2_node_errs[i].name; return "UNKNOWN"; }
TSN2_FN const char *tsn2_errmsg(int e) { for (size_t i = 0; i < sizeof tsn2_node_errs / sizeof tsn2_node_errs[0]; i++) if (tsn2_node_errs[i].no == e) return tsn2_node_errs[i].msg; return "unknown error"; }

// ---- errors: Node's uvException (lib/internal/errors.js) ----
// `Error: ENOENT: no such file or directory, open 'p'` with own properties errno (negative), code, syscall, path, dest
// (in that order); path / dest may be undefined (TSN2_UNDEF).
#ifndef TSN2_EXC_H
// (until the exception runtime is in: report and stop)
TSN2_FN void tsn2_node_throw(int e, const char *syscall, TsnV path, TsnV dest) {
  (void)dest; tsn2_flush();
  char *p = tsn2_isstr(path) ? tsn2_node_cstr(path) : NULL;
  fprintf(stderr, "Error: %s: %s, %s%s%s%s\n", tsn2_errname(e), tsn2_errmsg(e), syscall, p ? " '" : "", p ? p : "", p ? "'" : "");
  exit(1);
}
#else
TSN2_FN void tsn2_node_throw(int e, const char *syscall, TsnV path, TsnV dest) {
  TsnBuf2 b = {0};
  const char *code = tsn2_errname(e), *msg = tsn2_errmsg(e);
  tsn2_bput(&b, code, strlen(code)); tsn2_bput(&b, ": ", 2); tsn2_bput(&b, msg, strlen(msg));
  tsn2_bput(&b, ", ", 2); tsn2_bput(&b, syscall, strlen(syscall));
  if (tsn2_isstr(path)) { size_t n; char *p = tsn2_node_utf8(path, &n); tsn2_bput(&b, " '", 2); tsn2_bput(&b, p, n); tsn2_bput(&b, "'", 1); free(p); }
  if (tsn2_isstr(dest)) { size_t n; char *p = tsn2_node_utf8(dest, &n); tsn2_bput(&b, " -> '", 5); tsn2_bput(&b, p, n); tsn2_bput(&b, "'", 1); free(p); }
  TsnV m = tsn2_node_from_utf8(b.p, b.n); free(b.p);
  TsnV err = tsn2_mk_error(TSN2_E_ERROR, m, TSN2_UNDEF, NULL);
  TsnObj2 *o = tsn2_o(err);
  tsn2_put(o, "errno", tsn2_num(-(double)e));
  tsn2_put(o, "code", tsn2_node_str(code));
  tsn2_put(o, "syscall", tsn2_node_str(syscall));
  if (tsn2_isstr(path)) tsn2_put(o, "path", path);
  if (tsn2_isstr(dest)) tsn2_put(o, "dest", dest);
  tsn2_rethrow(err);
}
// Node's internal errors (lib/internal/errors.js) capture their stack with the code in the name: the stack header is
// "TypeError [ERR_X]: message" while toString() stays "TypeError: message". Called once the code is set.
// "Name [CODE]: message" from the error's current name, code and message
TSN2_FN TsnV tsn2_node_coded_text(TsnV e) {
  TsnV nv = tsn2_getk(e, tsn2_k_name), mv = tsn2_getk(e, tsn2_k_message), cv = tsn2_getk(e, tsn2_k("code"));
  TsnV h = tsn2_sv(tsn2_str_cat(nv == TSN2_UNDEF ? tsn2_iname("Error") : tsn2_tostr_s(nv), tsn2_iname(" [")));
  h = tsn2_sv(tsn2_str_cat(tsn2_str_cat(tsn2_s(h), tsn2_tostr_s(cv)), tsn2_iname("]: ")));
  return tsn2_sv(tsn2_str_cat(tsn2_s(h), mv == TSN2_UNDEF ? tsn2_iname("") : tsn2_tostr_s(mv)));
}
// Node's internal errors' toString (makeNodeErrorWithCode): `${name} [${code}]: ${message}`
TSN2_NATIVE(tsn2_node_coded_tostring) { TSN2_UNUSED; return tsn2_isobj(t) ? tsn2_node_coded_text(t) : tsn2_sv(tsn2_iname("Error")); }
TSN2_VAR TsnV tsn2_node_coded_ts TSN2_I(= 0);
// lib internal errors: the stack header `Name [CODE]: message` and the own hidden toString giving the same
TSN2_FN TsnV __tsn2_err_code_header(TsnV e, TsnV code) {
  (void)code;
  if (!tsn2_iserr(e)) return TSN2_UNDEF;
  if (!tsn2_node_coded_ts) { tsn2_node_coded_ts = tsn2_native("toString", tsn2_node_coded_tostring); tsn2_gc_root(&tsn2_node_coded_ts); }
  tsn2_put_hidden(tsn2_o(e), "toString", tsn2_node_coded_ts);
  TsnV st = tsn2_node_coded_text(e);
  ((TsnErr2 *)tsn2_o(e))->stack = st; tsn2_wb(&((TsnErr2 *)tsn2_o(e))->stack);
  return TSN2_UNDEF;
}
#endif
// util.promisify / callbackify: the new function takes the original's name (Node copies the own property descriptors);
// only for functions lib just created
TSN2_FN TsnV __tsn2_fn_rename(TsnV f, TsnV name) {
  if (tsn2_isobj(f) && tsn2_o(f)->hc->kind == TSN2_K_FUNC && tsn2_isstr(name)) ((TsnFn2 *)tsn2_o(f))->name = tsn2_node_cstr(name);
  return TSN2_UNDEF;
}
// util.types: the object kind of v (its hidden class's TSN2_K_*), -1 for a primitive
TSN2_FN TsnV __tsn2_kind(TsnV v) { return tsn2_num(tsn2_isobj(v) ? (double)tsn2_o(v)->hc->kind : -1.0); }
// Object.create(null) for lib (the global Object.create is not in v2 yet): a plain object with no [[Prototype]]
TSN2_VAR TsnHC2 *tsn2_node_nullroot;
// `require.extensions` written in a CommonJS file (src/hir_creq_value.rs): one object for the program with Node's three
// keys; a loader in it stops the program when called (there is no module loader at run time). What a library registers
// (handlebars' `.hbs`) stays in it and is never called: no file is loaded at run time.
TSN2_FN TsnV tsn2_require_ext_call(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)t; (void)argc; (void)argv;
  return tsn2_unsup("a loader of require.extensions called (no module loader at run time)");
}
TSN2_VAR TsnV tsn2_require_ext;
TSN2_FN TsnV __tsn2_require_extensions(void) {
  if (!tsn2_require_ext) {
    TsnObj2 *o = tsn2_new_plain(4);
    tsn2_require_ext = tsn2_ov(o);
    static const char *const ks[] = { ".js", ".json", ".node" };
    for (int i = 0; i < 3; i++) tsn2_setk(tsn2_require_ext, tsn2_iname(ks[i]), tsn2_native("", tsn2_require_ext_call));
  }
  return tsn2_require_ext;
}
// Normalize the lookup key exactly once. JSON may also be loaded through
// createRequire's independent store, so never report an absolute JSON key as a miss.
TSN2_FN TsnV __tsn2_require_cache_key(TsnV key) {
  TsnStr2 *k = tsn2_key(key);
  if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_key_symbol(k)) {
    uint32_t n = k->len;
    if (n >= 6 && tsn2_cu(k, 0) == '/' && tsn2_cu(k, n - 5) == '.' && tsn2_cu(k, n - 4) == 'j' &&
        tsn2_cu(k, n - 3) == 's' && tsn2_cu(k, n - 2) == 'o' && tsn2_cu(k, n - 1) == 'n')
      return tsn2_unsup("require.cache for JSON modules");
  }
  return tsn2_keyv(k);
}
TSN2_FN TsnV __tsn2_null_object(void) {
  if (!tsn2_node_nullroot) tsn2_node_nullroot = tsn2_hc_newroot(4, TSN2_K_PLAIN, NULL);
  return tsn2_ov(tsn2_obj_alloc(tsn2_node_nullroot));
}
// a lib feature that is not there yet: the explicit refusal (a catchable Error, tsn2_unsup), never a wrong result
TSN2_FN TsnV __tsn2_unsupported(TsnV what) { char *w = tsn2_node_cstr(what); tsn2_unsup(w); free(w); return TSN2_UNDEF; }
// Recognize built-ins without exports in this program, after all linked names have missed.
// src/hir_creq.rs supplies a flat ASCII constant [max length + 32, (prefix policy, length + 32, name)...].
TSN2_FN TsnV __tsn2_builtin_known(TsnV id, TsnV names) {
  if (!tsn2_isstr(id) || !tsn2_isstr(names)) return TSN2_FALSE;
  TsnStr2 *s = tsn2_s(id), *table = tsn2_s(names);
  if (table->kind != TSN2_S1 || !table->len) return TSN2_FALSE;
  uint32_t n = s->len, max = tsn2_s1p(table)[0];
  if (!n || max < 32 || n > max - 32 + 5) return TSN2_FALSE;
  uint32_t off;
  TsnStr2 *f = tsn2_flat_at(s, &off);
  if (off > f->len || n > f->len - off) return TSN2_FALSE;
  bool prefixed = n >= 5 && tsn2_cu(f, off) == 'n' && tsn2_cu(f, off + 1) == 'o' &&
                  tsn2_cu(f, off + 2) == 'd' && tsn2_cu(f, off + 3) == 'e' && tsn2_cu(f, off + 4) == ':';
  if (prefixed) { off += 5; n -= 5; }
  const uint8_t *t = tsn2_s1p(table);
  for (uint32_t pos = 1; table->len - pos >= 2;) {
    bool allowed = prefixed || t[pos] == '+';
    uint32_t len = t[pos + 1] - 32u;
    pos += 2;
    if (len > table->len - pos) break;
    if (allowed && n == len) {
      uint32_t j = 0;
      while (j < n && tsn2_cu(f, off + j) == t[pos + j]) j++;
      if (j == n) return TSN2_TRUE;
    }
    pos += len;
  }
  return TSN2_FALSE;
}
// a compiler intrinsic (src/hir_creq.rs lowers every call of it): never called; defined for the natives check
TSN2_FN TsnV __tsn2_builtin_module(TsnV id) { (void)id; return tsn2_unsup("__tsn2_builtin_module outside lib/node/process.ts"); return TSN2_UNDEF; }
// throw Node's uvException for errno e (TS-side checks that end in a system error)
TSN2_FN TsnV __tsn2_uv_throw(TsnV e, TsnV syscall, TsnV path) { char *sc = tsn2_node_cstr(syscall); tsn2_node_throw(tsn2_node_int(e), sc, path, TSN2_UNDEF); free(sc); return TSN2_UNDEF; }
// errno of a failed call as Node's (code, message) pair: [code, description]
TSN2_FN TsnV __tsn2_errname(TsnV e) { return tsn2_node_str(tsn2_errname(tsn2_node_int(e))); }
TSN2_FN TsnV __tsn2_errmsg(TsnV e) { return tsn2_node_str(tsn2_errmsg(tsn2_node_int(e))); }

// ---- process ----
// the command line, from /proc/self/cmdline on Linux or _NSGetArgc/_NSGetArgv on macOS (the runtime's main does not have to hand argv over)
TSN2_FN TsnV __tsn2_argv(void) {
#ifdef __APPLE__
  char raw[PATH_MAX], exe[PATH_MAX]; uint32_t rsz = (uint32_t)sizeof raw;
  if (_NSGetExecutablePath(raw, &rsz) != 0) raw[0] = 0;
  const char *ep = raw[0] && realpath(raw, exe) ? exe : raw;
  int narg = *_NSGetArgc();
  char **av = *_NSGetArgv();
  int argc = 0;
  char **argv = (char **)malloc(sizeof(char *) * (size_t)(narg + 2));
  argv[argc++] = (char *)ep;
  argv[argc++] = (char *)ep;
  for (int i = 1; i < narg; i++) argv[argc++] = av[i];
  TsnV r = tsn2_node_strs(argc, argv);
  free(argv);
  return r;
#else
  char exe[PATH_MAX]; ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
  exe[n > 0 ? n : 0] = 0;
  FILE *f = fopen("/proc/self/cmdline", "rb");
  char *buf = NULL; size_t len = 0, cap = 0;
  if (f) {
    for (;;) {
      if (len == cap) { cap = cap ? cap * 2 : 4096; buf = (char *)realloc(buf, cap); }
      size_t r = fread(buf + len, 1, cap - len, f);
      if (r == 0) break;
      len += r;
    }
    fclose(f);
  }
  // Node's shape: [execPath, script, args...]; a tsn program is both
  int argc = 0; char **argv = (char **)malloc(sizeof(char *) * (len + 2));
  argv[argc++] = exe; argv[argc++] = exe;
  size_t at = 0; int idx = 0;
  while (at < len) {
    char *s = buf + at; size_t l = strnlen(s, len - at);
    if (idx++ > 0) argv[argc++] = s;
    at += l + 1;
  }
  TsnV r = tsn2_node_strs(argc, argv);
  free(argv); free(buf);
  return r;
#endif
}
// the environment as [name, value, name, value, ...] (entries without '=' or with an empty name are skipped, as Node)
TSN2_FN TsnV __tsn2_environ(void) {
  int n = 0;
  for (char **e = environ; e && *e; e++) n++;
  TsnV *a = tsn2_node_vals((size_t)(2 * n)); int k = 0;
  TSN2_NODE_ROOT_ARR(a, 2 * n);
  for (char **e = environ; e && *e; e++) {
    const char *eq = strchr(*e, '=');
    if (!eq || eq == *e) continue;
    a[k++] = tsn2_node_from_utf8(*e, (size_t)(eq - *e));
    a[k++] = tsn2_node_str(eq + 1);
  }
  TsnV r = tsn2_new_arr((uint32_t)k, a);
  free(a);
  return r;
}
TSN2_FN TsnV __tsn2_cwd(void) {
  char buf[PATH_MAX];
  if (!getcwd(buf, sizeof buf)) { tsn2_node_throw(errno, "uv_cwd", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_node_str(buf);
}
// process.env writes and deletes (lib/node/process.ts keeps it a Proxy) reach the C environment, so that getenv and the
// environment of a child process see them, as in Node. Node's rules: a name setenv refuses ("" or one with '=') is ignored
// rather than thrown, and the value is already String(value) (the Proxy does that). false = the name is not in the
// environment now, and the JavaScript object does not keep it either.
TSN2_FN TsnV __tsn2_setenv(TsnV k, TsnV v) {
  char *ks = tsn2_node_cstr(k), *vs = tsn2_node_cstr(v);
  int r = setenv(ks, vs, 1);
  free(ks); free(vs);
#ifdef TSN2_INSPECT_H
  tsn2_colorize_reset();   // FORCE_COLOR / NO_COLOR: the console decides per write again (tsn2_should_colorize)
#endif
  return tsn2_bool(r == 0);
}
TSN2_FN TsnV __tsn2_unsetenv(TsnV k) {
  char *ks = tsn2_node_cstr(k);
  int r = unsetenv(ks);
  free(ks);
#ifdef TSN2_INSPECT_H
  tsn2_colorize_reset();
#endif
  return tsn2_bool(r == 0);
}
// process.chdir (node_process_methods.cc Chdir): uvException with the old cwd as path and the target as dest
TSN2_FN TsnV __tsn2_chdir(TsnV dir) {
  char *d = tsn2_node_cstr(dir); int r = chdir(d); int e = errno; free(d);
  if (r < 0) {
    char buf[PATH_MAX]; TsnV cur = getcwd(buf, sizeof buf) ? tsn2_node_str(buf) : TSN2_UNDEF;
    tsn2_node_throw(e, "chdir", cur, dir);
  }
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_pid(void) { return tsn2_num((double)getpid()); }
TSN2_FN TsnV __tsn2_ppid(void) { return tsn2_num((double)getppid()); }
// which: 0 uid, 1 euid, 2 gid, 3 egid
TSN2_FN TsnV __tsn2_id(TsnV which) {
  switch (tsn2_node_int(which)) {
  case 0: return tsn2_num((double)getuid());
  case 1: return tsn2_num((double)geteuid());
  case 2: return tsn2_num((double)getgid());
  default: return tsn2_num((double)getegid());
  }
}
// uname(2): [sysname, nodename, release, machine, version]
TSN2_FN TsnV __tsn2_uname(void) {
  struct utsname u; char *v[5] = { "", "", "", "", "" };
  if (uname(&u) == 0) { v[0] = u.sysname; v[1] = u.nodename; v[2] = u.release; v[3] = u.machine; v[4] = u.version; }
  return tsn2_node_strs(5, v);
}
// process.reallyExit: flush what the program wrote, exit with ToInt32(code) & 0xff
TSN2_FN TsnV __tsn2_exit(TsnV code) {
#ifdef TSN2_EMBED
  return tsn2_unsup("process.exit in an embedded module");
#endif
  tsn2_flush(); fflush(stderr);
  exit(tsn2_node_int(code) & 0xff);
  return TSN2_UNDEF;
}
// write a string to fd 1 or 2 (stdout shares console.log's buffer, so the order is kept)
TSN2_FN TsnV __tsn2_std_write(TsnV fd, TsnV s) {
  size_t n; char *t = tsn2_node_utf8(s, &n);
  if (tsn2_node_int(fd) == 2) { tsn2_flush(); fwrite(t, 1, n, stderr); fflush(stderr); }
  else tsn2_out(t, n);
  free(t);
  return TSN2_TRUE;
}
TSN2_VAR struct timespec tsn2_node_t0;
TSN2_FN void tsn2_node_t0_init(void) __attribute__((constructor));
TSN2_FN TSN2_RCOLD void tsn2_node_t0_init(void) { clock_gettime(CLOCK_MONOTONIC, &tsn2_node_t0); }
// process.hrtime(): [seconds, nanoseconds] of the monotonic clock
TSN2_FN TsnV __tsn2_hrtime(void) {
  struct timespec t; tsn2_clock_mono(&t);
  TsnV a[2] = { tsn2_num((double)t.tv_sec), tsn2_num((double)t.tv_nsec) };
  return tsn2_new_arr(2, a);
}
// milliseconds since the program started (process.uptime, performance.now)
TSN2_FN TsnV __tsn2_since_start_ms(void) {
  struct timespec t; tsn2_clock_mono(&t);
  return tsn2_num((double)(t.tv_sec - tsn2_node_t0.tv_sec) * 1e3 + (double)(t.tv_nsec - tsn2_node_t0.tv_nsec) / 1e6);
}
#include "tsn2_procmem.h"
TSN2_FN TsnV __tsn2_isatty(TsnV fd) { return tsn2_bool(isatty(tsn2_node_int(fd)) == 1); }
// ---- os ----
#include <pwd.h>
#include <sys/resource.h>
TSN2_FN TsnV __tsn2_hostname(void) { char b[256]; if (gethostname(b, sizeof b) != 0) b[0] = 0; b[255] = 0; return tsn2_node_str(b); }
TSN2_FN TsnV __tsn2_pw_home(void) { struct passwd *pw = getpwuid(geteuid()); return tsn2_node_str(pw && pw->pw_dir ? pw->pw_dir : ""); }
TSN2_FN TsnV __tsn2_ncpu(void) { long n = sysconf(_SC_NPROCESSORS_ONLN); return tsn2_num(n > 0 ? (double)n : 1); }
TSN2_FN TsnV __tsn2_clk_tck(void) { long n = sysconf(_SC_CLK_TCK); return tsn2_num(n > 0 ? (double)n : 100); }
// a whole (small, text) file, or undefined when it cannot be read (no exception: callers fall back like libuv)
TSN2_FN TsnV __tsn2_read_text(TsnV path) {
  char *p = tsn2_node_cstr(path);
#ifdef __APPLE__
  if (!strcmp(p, "/proc/meminfo")) {
    free(p);
    uint64_t total = 0; size_t sz = sizeof total;
    sysctlbyname("hw.memsize", &total, &sz, NULL, 0);
    uint64_t avail = 0;
    vm_size_t pg = 0; host_page_size(mach_host_self(), &pg);
    vm_statistics64_data_t vm; mach_msg_type_number_t cnt = HOST_VM_INFO64_COUNT;
    if (host_statistics64(mach_host_self(), HOST_VM_INFO64, (host_info64_t)&vm, &cnt) == KERN_SUCCESS)
      avail = ((uint64_t)vm.free_count + (uint64_t)vm.inactive_count) * (uint64_t)pg;
    char out[256];
    int n = snprintf(out, sizeof out, "MemTotal: %llu kB\nMemAvailable: %llu kB\n",
                     (unsigned long long)(total / 1024), (unsigned long long)(avail / 1024));
    return tsn2_node_from_utf8(out, (size_t)(n > 0 ? n : 0));
  }
  if (!strcmp(p, "/proc/uptime")) {
    free(p);
    struct timeval bt = { 0, 0 }; size_t sz = sizeof bt; int mib[2] = { CTL_KERN, KERN_BOOTTIME };
    double up = 0;
    if (sysctl(mib, 2, &bt, &sz, NULL, 0) == 0) {
      struct timeval now; gettimeofday(&now, NULL);
      up = (double)(now.tv_sec - bt.tv_sec) + (double)(now.tv_usec - bt.tv_usec) / 1e6;
      if (up < 0) up = 0;
    }
    char out[64]; int n = snprintf(out, sizeof out, "%.2f 0.00\n", up);
    return tsn2_node_from_utf8(out, (size_t)(n > 0 ? n : 0));
  }
  if (!strcmp(p, "/proc/loadavg")) {
    free(p);
    double av[3] = { 0, 0, 0 }; getloadavg(av, 3);
    char out[96]; int n = snprintf(out, sizeof out, "%.2f %.2f %.2f 1/1 1\n", av[0], av[1], av[2]);
    return tsn2_node_from_utf8(out, (size_t)(n > 0 ? n : 0));
  }
  if (!strcmp(p, "/proc/cpuinfo")) {
    free(p);
    char brand[256] = ""; size_t sz = sizeof brand;
    if (sysctlbyname("machdep.cpu.brand_string", brand, &sz, NULL, 0) != 0 || !brand[0]) snprintf(brand, sizeof brand, "Apple Silicon");
    char out[320]; int n = snprintf(out, sizeof out, "model name\t: %s\n", brand);
    return tsn2_node_from_utf8(out, (size_t)(n > 0 ? n : 0));
  }
  if (!strcmp(p, "/proc/stat")) {
    free(p);
    natural_t ncpu = 0; processor_info_array_t info = NULL; mach_msg_type_number_t cnt = 0;
    TsnBuf2 b = {0};
    if (host_processor_info(mach_host_self(), PROCESSOR_CPU_LOAD_INFO, &ncpu, &info, &cnt) == KERN_SUCCESS && info) {
      processor_cpu_load_info_t ci = (processor_cpu_load_info_t)info;
      for (natural_t i = 0; i < ncpu; i++) {
        char line[160];
        int n = snprintf(line, sizeof line, "cpu%u %u %u %u %u 0 0 0\n", (unsigned)i,
                         (unsigned)ci[i].cpu_ticks[CPU_STATE_USER], (unsigned)ci[i].cpu_ticks[CPU_STATE_NICE],
                         (unsigned)ci[i].cpu_ticks[CPU_STATE_SYSTEM], (unsigned)ci[i].cpu_ticks[CPU_STATE_IDLE]);
        if (n > 0) tsn2_bput(&b, line, (size_t)n);
      }
      vm_deallocate(mach_task_self(), (vm_address_t)info, cnt * sizeof(natural_t));
    }
    TsnV s = tsn2_node_from_utf8(b.p ? b.p : "", b.n); free(b.p);
    return s;
  }
  if (!strncmp(p, "/sys/devices/system/cpu/cpu", 27)) {
    free(p);
    uint64_t freq = 0; size_t sz = sizeof freq;
    if (sysctlbyname("hw.cpufrequency", &freq, &sz, NULL, 0) != 0 || !freq) freq = 2400000000ull;
    char out[64]; int n = snprintf(out, sizeof out, "%llu\n", (unsigned long long)(freq / 1000));
    return tsn2_node_from_utf8(out, (size_t)(n > 0 ? n : 0));
  }
  if (!strcmp(p, "/etc/passwd")) {
    free(p);
    struct passwd *pw = getpwuid(getuid());
    if (!pw) return TSN2_UNDEF;
    char out[1024];
    int n = snprintf(out, sizeof out, "%s:x:%u:%u::%s:%s\n",
                     pw->pw_name ? pw->pw_name : "", (unsigned)pw->pw_uid, (unsigned)pw->pw_gid,
                     pw->pw_dir ? pw->pw_dir : "", pw->pw_shell ? pw->pw_shell : "");
    return tsn2_node_from_utf8(out, (size_t)(n > 0 ? n : 0));
  }
#endif
  FILE *f = fopen(p, "rb"); free(p);
  if (!f) return TSN2_UNDEF;
  char *buf = NULL; size_t len = 0, cap = 0;
  for (;;) {
    if (len == cap) { cap = cap ? cap * 2 : 8192; buf = (char *)realloc(buf, cap); }
    size_t r = fread(buf + len, 1, cap - len, f);
    if (r == 0) break;
    len += r;
  }
  fclose(f);
  TsnV s = tsn2_node_from_utf8(buf ? buf : "", len); free(buf);
  return s;
}
// the priority, or -100 - errno on failure
TSN2_FN TsnV __tsn2_getpriority(TsnV pid) { errno = 0; int r = getpriority(PRIO_PROCESS, (id_t)tsn2_node_int(pid)); return tsn2_num(r == -1 && errno ? -100.0 - errno : (double)r); }
// 0, or -errno
TSN2_FN TsnV __tsn2_setpriority(TsnV pid, TsnV prio) { return tsn2_num(setpriority(PRIO_PROCESS, (id_t)tsn2_node_int(pid), tsn2_node_int(prio)) != 0 ? -(double)errno : 0); }
// ---- fs (synchronous; every failure throws Node's uvException with the syscall Node names) ----
#include <fcntl.h>
#include <dirent.h>
#include <sys/stat.h>
#include <sys/types.h>
#ifdef __APPLE__
#include <sys/mount.h>
#else
#include <sys/vfs.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#ifndef STATX_BTIME
#include <linux/stat.h>   // struct statx without _GNU_SOURCE
#endif
#ifndef AT_EMPTY_PATH
#define AT_EMPTY_PATH 0x1000
#endif
#endif
#define TSN2_NUM_OR_THROW(r, sc, p, d) do { if ((r) < 0) { tsn2_node_throw(errno, sc, p, d); return TSN2_UNDEF; } } while (0)
TSN2_FN TsnV __tsn2_fs_open(TsnV path, TsnV flags, TsnV mode) {
  char *p = tsn2_node_cstr(path); int fd = open(p, tsn2_node_int(flags) | O_CLOEXEC, (mode_t)tsn2_node_int(mode)); int e = errno; free(p);
  if (fd < 0) { tsn2_node_throw(e, "open", path, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_num(fd);
}
TSN2_FN TsnV __tsn2_fs_close(TsnV fd) { TSN2_NUM_OR_THROW(close(tsn2_node_int(fd)), "close", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_fsync(TsnV fd) { TSN2_NUM_OR_THROW(fsync(tsn2_node_int(fd)), "fsync", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_fdatasync(TsnV fd) {
#ifdef __APPLE__
  TSN2_NUM_OR_THROW(fsync(tsn2_node_int(fd)), "fdatasync", TSN2_UNDEF, TSN2_UNDEF);
#else
  TSN2_NUM_OR_THROW(fdatasync(tsn2_node_int(fd)), "fdatasync", TSN2_UNDEF, TSN2_UNDEF);
#endif
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_fs_ftruncate(TsnV fd, TsnV len) { TSN2_NUM_OR_THROW(ftruncate(tsn2_node_int(fd), (off_t)tsn2_tonum(len)), "ftruncate", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_fchmod(TsnV fd, TsnV mode) { TSN2_NUM_OR_THROW(fchmod(tsn2_node_int(fd), (mode_t)tsn2_node_int(mode)), "fchmod", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_fchown(TsnV fd, TsnV uid, TsnV gid) { TSN2_NUM_OR_THROW(fchown(tsn2_node_int(fd), (uid_t)tsn2_node_int(uid), (gid_t)tsn2_node_int(gid)), "fchown", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
// the rest of the file from the current position, as a string (UTF-8)
TSN2_FN TsnV __tsn2_fs_read_text(TsnV fd) {
  int f = tsn2_node_int(fd); size_t cap = 65536, len = 0; char *buf = (char *)malloc(cap);
  for (;;) {
    if (len == cap) { cap *= 2; buf = (char *)realloc(buf, cap); }
    ssize_t n = read(f, buf + len, cap - len);
    if (n < 0) { if (errno == EINTR) continue; int e = errno; free(buf); tsn2_node_throw(e, "read", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
    if (n == 0) break;
    len += (size_t)n;
  }
  TsnV s = tsn2_node_from_utf8(buf, len); free(buf);
  return s;
}
// write a whole string (UTF-8) at the current position, or at `pos` when it is a number; returns the bytes written
TSN2_FN TsnV __tsn2_fs_write_str(TsnV fd, TsnV str, TsnV pos) {
  int f = tsn2_node_int(fd); size_t len; char *t = tsn2_node_utf8(str, &len); size_t off = 0;
  bool at = tsn2_isnum(pos); off_t p0 = at ? (off_t)tsn2_tonum(pos) : 0;
  while (off < len) {
    ssize_t n = at ? pwrite(f, t + off, len - off, p0 + (off_t)off) : write(f, t + off, len - off);
    if (n < 0) { if (errno == EINTR) continue; int e = errno; free(t); tsn2_node_throw(e, "write", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
    off += (size_t)n;
  }
  free(t);
  return tsn2_num((double)len);
}
TSN2_FN TsnV __tsn2_fs_mkdir(TsnV path, TsnV mode) { char *p = tsn2_node_cstr(path); int r = mkdir(p, (mode_t)tsn2_node_int(mode)); int e = errno; free(p); if (r < 0) { tsn2_node_throw(e, "mkdir", path, TSN2_UNDEF); } return TSN2_UNDEF; }
// mkdir without throwing: 0 or errno (mkdir -p walks with it)
TSN2_FN TsnV __tsn2_fs_mkdir_try(TsnV path, TsnV mode) { char *p = tsn2_node_cstr(path); int r = mkdir(p, (mode_t)tsn2_node_int(mode)); int e = errno; free(p); return tsn2_num(r < 0 ? e : 0); }
TSN2_FN TsnV __tsn2_fs_rmdir(TsnV path) { char *p = tsn2_node_cstr(path); int r = rmdir(p); int e = errno; free(p); if (r < 0) tsn2_node_throw(e, "rmdir", path, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_unlink(TsnV path) { char *p = tsn2_node_cstr(path); int r = unlink(p); int e = errno; free(p); if (r < 0) tsn2_node_throw(e, "unlink", path, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_rename(TsnV from, TsnV to) { char *a = tsn2_node_cstr(from), *b = tsn2_node_cstr(to); int r = rename(a, b); int e = errno; free(a); free(b); if (r < 0) tsn2_node_throw(e, "rename", from, to); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_access(TsnV path, TsnV mode) { char *p = tsn2_node_cstr(path); int r = access(p, tsn2_node_int(mode)); int e = errno; free(p); if (r < 0) tsn2_node_throw(e, "access", path, TSN2_UNDEF); return TSN2_UNDEF; }
// access without throwing (existsSync): true when it succeeds
TSN2_FN TsnV __tsn2_fs_access_ok(TsnV path, TsnV mode) { char *p = tsn2_node_cstr(path); int r = access(p, tsn2_node_int(mode)); free(p); return tsn2_bool(r == 0); }
TSN2_FN TsnV __tsn2_fs_chmod(TsnV path, TsnV mode) { char *p = tsn2_node_cstr(path); int r = chmod(p, (mode_t)tsn2_node_int(mode)); int e = errno; free(p); if (r < 0) tsn2_node_throw(e, "chmod", path, TSN2_UNDEF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_chown(TsnV path, TsnV uid, TsnV gid, TsnV follow) {
  char *p = tsn2_node_cstr(path); int r = tsn2_truthy(follow) ? chown(p, (uid_t)tsn2_node_int(uid), (gid_t)tsn2_node_int(gid)) : lchown(p, (uid_t)tsn2_node_int(uid), (gid_t)tsn2_node_int(gid)); int e = errno; free(p);
  if (r < 0) tsn2_node_throw(e, tsn2_truthy(follow) ? "chown" : "lchown", path, TSN2_UNDEF);
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_fs_symlink(TsnV target, TsnV path) { char *a = tsn2_node_cstr(target), *b = tsn2_node_cstr(path); int r = symlink(a, b); int e = errno; free(a); free(b); if (r < 0) tsn2_node_throw(e, "symlink", target, path); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_link(TsnV from, TsnV to) { char *a = tsn2_node_cstr(from), *b = tsn2_node_cstr(to); int r = link(a, b); int e = errno; free(a); free(b); if (r < 0) tsn2_node_throw(e, "link", from, to); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_fs_readlink(TsnV path) {
  char *p = tsn2_node_cstr(path); char buf[PATH_MAX]; ssize_t n = readlink(p, buf, sizeof buf); int e = errno; free(p);
  if (n < 0) { tsn2_node_throw(e, "readlink", path, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_node_from_utf8(buf, (size_t)n);
}
TSN2_FN TsnV __tsn2_fs_realpath(TsnV path) {
  char *p = tsn2_node_cstr(path); char *r = realpath(p, NULL); int e = errno; free(p);
  if (!r) { tsn2_node_throw(e, "realpath", path, TSN2_UNDEF); return TSN2_UNDEF; }
  TsnV s = tsn2_node_str(r); free(r); return s;
}
TSN2_FN TsnV __tsn2_fs_mkdtemp(TsnV prefix) {
  size_t len; char *t = tsn2_node_utf8(prefix, &len);
  char *p = (char *)malloc(len + 7); memcpy(p, t, len); memcpy(p + len, "XXXXXX", 7); free(t);
  if (!mkdtemp(p)) { int e = errno; memcpy(p + len, "XXXXXX", 7); TsnV full = tsn2_node_str(p); /* Node reports the template */ free(p); tsn2_node_throw(e, "mkdtemp", full, TSN2_UNDEF); return TSN2_UNDEF; }
  TsnV s = tsn2_node_str(p); free(p); return s;
}
typedef struct { char *name; int type; } TsnDirent2;
TSN2_FN int tsn2_dirent_cmp(const void *a, const void *b) { return strcmp(((const TsnDirent2 *)a)->name, ((const TsnDirent2 *)b)->name); }
TSN2_FN int tsn2_dirent_type(unsigned char t) {
  switch (t) { case DT_REG: return 1; case DT_DIR: return 2; case DT_LNK: return 3; case DT_FIFO: return 4; case DT_SOCK: return 5; case DT_CHR: return 6; case DT_BLK: return 7; default: return 0; }
}
// names in a directory (no . and ..), in byte order like libuv's scandir; types: [name, UV_DIRENT type, name, type, ...]
TSN2_FN TsnV __tsn2_fs_readdir(TsnV path, TsnV types) {
  char *p = tsn2_node_cstr(path); DIR *d = opendir(p); int e = errno; free(p);
  if (!d) { tsn2_node_throw(e, "scandir", path, TSN2_UNDEF); return TSN2_UNDEF; }
  TsnDirent2 *ents = NULL; size_t n = 0, cap = 0; struct dirent *ent;
  while ((ent = readdir(d)) != NULL) {
    if (!strcmp(ent->d_name, ".") || !strcmp(ent->d_name, "..")) continue;
    if (n == cap) { cap = cap ? cap * 2 : 32; ents = (TsnDirent2 *)realloc(ents, cap * sizeof *ents); }
    ents[n].name = strdup(ent->d_name); ents[n].type = tsn2_dirent_type(ent->d_type); n++;
  }
  closedir(d);
  if (n) qsort(ents, n, sizeof *ents, tsn2_dirent_cmp);
  bool ty = tsn2_truthy(types);
  TsnV *a = tsn2_node_vals(2 * n); size_t k = 0;
  TSN2_NODE_ROOT_ARR(a, 2 * n);
  for (size_t i = 0; i < n; i++) { a[k++] = tsn2_node_str(ents[i].name); if (ty) a[k++] = tsn2_num(ents[i].type); free(ents[i].name); }
  free(ents);
  TsnV r = tsn2_new_arr((uint32_t)k, a); free(a);
  return r;
}
TSN2_FN TsnV tsn2_big_of64(uint64_t x, bool sgn);   // rt/tsn2_bytes.h (included after this file)
// fs.opendir's Dir (libuv uv_fs_opendir / readdir / closedir): entries one at a time in the directory's own order. The DIR *
// travels to JS as a number (a user-space address fits a double exactly); fs.ts never uses it after closing.
TSN2_FN TsnV __tsn2_fs_opendir(TsnV path) {
  char *p = tsn2_node_cstr(path); DIR *d = opendir(p); int e = errno; free(p);
  if (!d) { tsn2_node_throw(e, "opendir", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }   // Node: no path in the message
  return tsn2_num((double)(uintptr_t)d);
}
// the next entry as [name, type] (types as __tsn2_fs_readdir), or null at the end
TSN2_FN TsnV __tsn2_fs_dir_read(TsnV h) {
  DIR *d = (DIR *)(uintptr_t)tsn2_tonum(h);
  for (;;) {
    errno = 0; struct dirent *ent = readdir(d);
    if (!ent) { if (errno) tsn2_node_throw(errno, "scandir", TSN2_UNDEF, TSN2_UNDEF); return TSN2_NULL; }
    if (!strcmp(ent->d_name, ".") || !strcmp(ent->d_name, "..")) continue;
    TsnV a[2] = { tsn2_node_str(ent->d_name), tsn2_num(tsn2_dirent_type(ent->d_type)) };
    return tsn2_new_arr(2, a);
  }
}
TSN2_FN TsnV __tsn2_fs_dir_close(TsnV h) { if (closedir((DIR *)(uintptr_t)tsn2_tonum(h)) < 0) tsn2_node_throw(errno, "closedir", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
// statfs: Node 24's StatFs order [type, bsize, frsize, blocks, bfree, bavail, files, ffree]; bigint: the same as bigints
TSN2_FN TsnV __tsn2_fs_statfs(TsnV path, TsnV big) {
  char *p = tsn2_node_cstr(path); struct statfs sf; int r = statfs(p, &sf); int e = errno; free(p);
  if (r < 0) { tsn2_node_throw(e, "statfs", path, TSN2_UNDEF); return TSN2_UNDEF; }
#ifdef __APPLE__
  uint64_t v[8] = { (uint64_t)sf.f_type, (uint64_t)sf.f_bsize, (uint64_t)sf.f_bsize, sf.f_blocks, sf.f_bfree, sf.f_bavail, sf.f_files, sf.f_ffree };
#else
  uint64_t v[8] = { (uint64_t)sf.f_type, (uint64_t)sf.f_bsize, (uint64_t)sf.f_frsize, sf.f_blocks, sf.f_bfree, sf.f_bavail, sf.f_files, sf.f_ffree };
#endif
  TsnV a[8]; for (int i = 0; i < 8; i++) a[i] = TSN2_UNDEF;
  bool b = tsn2_truthy(big);
  for (int i = 0; i < 8; i++) a[i] = b ? tsn2_big_of64(v[i], false) : tsn2_num((double)v[i]);
  return tsn2_new_arr(8, a);
}
#define TSN2_NODE_MS(t) ((double)(t).tv_sec * 1e3 + (double)(t).tv_nsec / 1e6)
#ifdef __APPLE__
TSN2_FN TsnV tsn2_stat_arr(struct stat *st) {
  double v[14] = { (double)st->st_dev, (double)st->st_mode, (double)st->st_nlink, (double)st->st_uid, (double)st->st_gid,
    (double)st->st_rdev, (double)st->st_blksize, (double)st->st_ino, (double)st->st_size, (double)st->st_blocks,
    TSN2_NODE_MS(st->st_atimespec), TSN2_NODE_MS(st->st_mtimespec), TSN2_NODE_MS(st->st_ctimespec), TSN2_NODE_MS(st->st_birthtimespec) };
  TsnV a[14]; for (int i = 0; i < 14; i++) a[i] = tsn2_num(v[i]);
  return tsn2_new_arr(14, a);
}
TSN2_FN TsnV tsn2_stat_big(struct stat *st) {
  uint64_t n[10] = { (uint64_t)st->st_dev, (uint64_t)st->st_mode, (uint64_t)st->st_nlink, (uint64_t)st->st_uid, (uint64_t)st->st_gid,
    (uint64_t)st->st_rdev, (uint64_t)st->st_blksize, (uint64_t)st->st_ino, (uint64_t)st->st_size, (uint64_t)st->st_blocks };
  struct timespec ts[4] = { st->st_atimespec, st->st_mtimespec, st->st_ctimespec, st->st_birthtimespec };
  TsnV a[18]; for (int i = 0; i < 18; i++) a[i] = TSN2_UNDEF;
  for (int i = 0; i < 10; i++) a[i] = tsn2_big_of64(n[i], false);
  for (int i = 0; i < 4; i++) {
    a[10 + i] = tsn2_big_of64((uint64_t)((int64_t)ts[i].tv_sec * 1000LL + (int64_t)ts[i].tv_nsec / 1000000LL), true);
    a[14 + i] = tsn2_big_of64((uint64_t)((int64_t)ts[i].tv_sec * 1000000000LL + (int64_t)ts[i].tv_nsec), true);
  }
  return tsn2_new_arr(18, a);
}
TSN2_FN TsnV __tsn2_fs_stat(TsnV path, TsnV follow, TsnV throw_missing, TsnV big) {
  char *p = tsn2_node_cstr(path); struct stat st; bool fl = tsn2_truthy(follow);
  int r = fl ? stat(p, &st) : lstat(p, &st); int e = errno; free(p);
  if (r < 0) {
    if (!tsn2_truthy(throw_missing) && (e == ENOENT || (e == ENOTDIR && fl))) return TSN2_UNDEF;
    tsn2_node_throw(e, fl ? "stat" : "lstat", path, TSN2_UNDEF); return TSN2_UNDEF;
  }
  return tsn2_truthy(big) ? tsn2_stat_big(&st) : tsn2_stat_arr(&st);
}
TSN2_FN TsnV __tsn2_fs_fstat(TsnV fd, TsnV big) {
  struct stat st; int r = fstat(tsn2_node_int(fd), &st);
  if (r < 0) { tsn2_node_throw(errno, "fstat", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_truthy(big) ? tsn2_stat_big(&st) : tsn2_stat_arr(&st);
}
#else
TSN2_FN TsnV tsn2_statx_arr(struct statx *sx) {
  double birth = (sx->stx_mask & STATX_BTIME) ? TSN2_NODE_MS(sx->stx_btime) : TSN2_NODE_MS(sx->stx_ctime);
  // Node's order: dev, mode, nlink, uid, gid, rdev, blksize, ino, size, blocks, atimeMs, mtimeMs, ctimeMs, birthtimeMs
  double v[14] = { (double)makedev(sx->stx_dev_major, sx->stx_dev_minor), (double)sx->stx_mode, (double)sx->stx_nlink, (double)sx->stx_uid, (double)sx->stx_gid,
    (double)makedev(sx->stx_rdev_major, sx->stx_rdev_minor), (double)sx->stx_blksize, (double)sx->stx_ino, (double)sx->stx_size, (double)sx->stx_blocks,
    TSN2_NODE_MS(sx->stx_atime), TSN2_NODE_MS(sx->stx_mtime), TSN2_NODE_MS(sx->stx_ctime), birth };
  TsnV a[14]; for (int i = 0; i < 14; i++) a[i] = tsn2_num(v[i]);
  return tsn2_new_arr(14, a);
}
// { bigint: true }: the same 10 integers exact, then atime / mtime / ctime / birthtime in ms (sec * 1000 + nsec / 1e6, Node's
// BigIntStats) and in ns, all bigints (18 values)
TSN2_FN TsnV tsn2_statx_big(struct statx *sx) {
  uint64_t n[10] = { makedev(sx->stx_dev_major, sx->stx_dev_minor), sx->stx_mode, sx->stx_nlink, sx->stx_uid, sx->stx_gid,
    makedev(sx->stx_rdev_major, sx->stx_rdev_minor), sx->stx_blksize, sx->stx_ino, sx->stx_size, sx->stx_blocks };
  struct statx_timestamp ts[4] = { sx->stx_atime, sx->stx_mtime, sx->stx_ctime, (sx->stx_mask & STATX_BTIME) ? sx->stx_btime : sx->stx_ctime };
  TsnV a[18]; for (int i = 0; i < 18; i++) a[i] = TSN2_UNDEF;   // on the stack: the conservative scan keeps the bigints
  for (int i = 0; i < 10; i++) a[i] = tsn2_big_of64(n[i], false);
  for (int i = 0; i < 4; i++) {
    a[10 + i] = tsn2_big_of64((uint64_t)(ts[i].tv_sec * 1000 + ts[i].tv_nsec / 1000000), true);
    a[14 + i] = tsn2_big_of64((uint64_t)(ts[i].tv_sec * 1000000000LL + ts[i].tv_nsec), true);
  }
  return tsn2_new_arr(18, a);
}
// stat / lstat; throwIfMissing false: undefined for ENOENT / ENOTDIR (statSync's throwIfNoEntry: false)
TSN2_FN TsnV __tsn2_fs_stat(TsnV path, TsnV follow, TsnV throw_missing, TsnV big) {
  char *p = tsn2_node_cstr(path); struct statx sx; bool fl = tsn2_truthy(follow);
  int r = (int)syscall(SYS_statx, AT_FDCWD, p, fl ? 0 : AT_SYMLINK_NOFOLLOW, STATX_BASIC_STATS | STATX_BTIME, &sx); int e = errno; free(p);
  if (r < 0) {
    // throwIfNoEntry: false — Node's stat tolerates ENOENT and ENOTDIR, its lstat only ENOENT
    if (!tsn2_truthy(throw_missing) && (e == ENOENT || (e == ENOTDIR && fl))) return TSN2_UNDEF;
    tsn2_node_throw(e, fl ? "stat" : "lstat", path, TSN2_UNDEF); return TSN2_UNDEF;
  }
  return tsn2_truthy(big) ? tsn2_statx_big(&sx) : tsn2_statx_arr(&sx);
}
TSN2_FN TsnV __tsn2_fs_fstat(TsnV fd, TsnV big) {
  struct statx sx; int r = (int)syscall(SYS_statx, tsn2_node_int(fd), "", AT_EMPTY_PATH, STATX_BASIC_STATS | STATX_BTIME, &sx);
  if (r < 0) { tsn2_node_throw(errno, "fstat", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_truthy(big) ? tsn2_statx_big(&sx) : tsn2_statx_arr(&sx);
}
#endif
// times in seconds (fractions kept)
// seconds as a timespec like libuv's uv__fs_to_timespec: NaN leaves the time alone, ±Infinity is now, microsecond resolution
TSN2_FN struct timespec tsn2_node_ts(TsnV t) {
  double d = tsn2_tonum(t); struct timespec ts;
  if (isnan(d)) { ts.tv_sec = 0; ts.tv_nsec = UTIME_OMIT; return ts; }
  if (isinf(d)) { ts.tv_sec = 0; ts.tv_nsec = UTIME_NOW; return ts; }
  ts.tv_sec = (time_t)d; ts.tv_nsec = (long)((d - (double)ts.tv_sec) * 1e9);
  ts.tv_nsec -= ts.tv_nsec % 1000;
  if (ts.tv_nsec < 0) { ts.tv_nsec += 1000000000L; ts.tv_sec -= 1; }
  return ts;
}
TSN2_FN TsnV __tsn2_fs_utimes(TsnV path, TsnV at, TsnV mt, TsnV follow) {
  struct timespec ts[2] = { tsn2_node_ts(at), tsn2_node_ts(mt) }; char *p = tsn2_node_cstr(path); bool fl = tsn2_truthy(follow);
  int r = utimensat(AT_FDCWD, p, ts, fl ? 0 : AT_SYMLINK_NOFOLLOW); int e = errno; free(p);
  if (r < 0) tsn2_node_throw(e, fl ? "utime" : "lutime", path, TSN2_UNDEF);
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_fs_futimes(TsnV fd, TsnV at, TsnV mt) {
  struct timespec ts[2] = { tsn2_node_ts(at), tsn2_node_ts(mt) };
  if (futimens(tsn2_node_int(fd), ts) < 0) tsn2_node_throw(errno, "futime", TSN2_UNDEF, TSN2_UNDEF);
  return TSN2_UNDEF;
}
// copyfile (COPYFILE_EXCL = 1): content and mode, like libuv's uv_fs_copyfile fallback
TSN2_FN TsnV __tsn2_fs_copyfile(TsnV src, TsnV dest, TsnV mode) {
  char *a = tsn2_node_cstr(src), *b = tsn2_node_cstr(dest); int e = 0;
  int in = open(a, O_RDONLY | O_CLOEXEC); struct stat st; int out = -1;
  if (in < 0 || fstat(in, &st) < 0) e = errno;
  else {
    // libuv's uv__fs_copyfile: no O_TRUNC at open; copying a file onto itself does nothing; mode, then truncate, then copy
    out = open(b, O_WRONLY | O_CREAT | O_CLOEXEC | ((tsn2_node_int(mode) & 1) ? O_EXCL : 0), st.st_mode & 07777);
    struct stat ost;
    if (out < 0 || fstat(out, &ost) < 0) e = errno;
    else if (ost.st_dev == st.st_dev && ost.st_ino == st.st_ino) { /* the same file */ }
    else if (fchmod(out, st.st_mode & 07777) < 0 || ftruncate(out, 0) < 0) e = errno;
    else {
      char buf[65536]; ssize_t n;
      while ((n = read(in, buf, sizeof buf)) != 0) {
        if (n < 0) { if (errno == EINTR) continue; e = errno; break; }
        for (ssize_t o = 0; o < n;) { ssize_t w = write(out, buf + o, (size_t)(n - o)); if (w < 0) { if (errno == EINTR) continue; e = errno; break; } o += w; }
        if (e) break;
      }
    }
  }
  if (in >= 0) close(in);
  if (out >= 0) { close(out); if (e) unlink(b); }  // libuv removes the destination when the copy fails
  free(a); free(b);
  if (e) tsn2_node_throw(e, "copyfile", src, dest);
  return TSN2_UNDEF;
}
// ---- warnings (process.emitWarning's default output) ----
TSN2_VAR bool tsn2_node_warned;
TSN2_FN TsnV __tsn2_emit_warning_text(TsnV text) {
  char *t = tsn2_node_cstr(text);
  tsn2_flush();
  fprintf(stderr, "(node:%d) %s\n", (int)getpid(), t); free(t);
  if (!tsn2_node_warned) { tsn2_node_warned = true; fputs("(Use `node --trace-warnings ...` to show where the warning was created)\n", stderr); }
  fflush(stderr);
  return TSN2_UNDEF;
}
#ifdef TSN2_INSPECT_H
// util.inspect(v) with default options (w-v2lib's inspect)
TSN2_FN TsnV __tsn2_inspect(TsnV v) { TsnSB2 b = {0}; tsn2_inspect_into(&b, v, 2, false); return tsn2_sv(tsn2_sb_done(&b)); }
// util.inspect(v, { depth, showHidden, breakLength, compact }): depth < 0 is unlimited (depth: null / Infinity);
// compact is a number (< 1: compact false)
// colors: stylized through util.inspect.styles / .colors (__tsn2_inspect_styles / __tsn2_inspect_colors)
TSN2_FN TsnV __tsn2_inspect_opts(TsnV v, TsnV depth, TsnV hidden, TsnV brk, TsnV compact, TsnV colors) {
  double d = tsn2_tonum(depth); int di = d < 0 || d > 1e6 ? 1000000 : (int)d;
  double bl = tsn2_tonum(brk); int bi = bl != bl ? 80 : bl > 1e9 ? 1000000000 : bl < 1 ? 1 : (int)bl;
  double cd = tsn2_tonum(compact); int ci = !(cd >= 1) ? -1 : cd > 1e6 ? 1000000 : (int)cd;
  TsnSB2 b = {0}; tsn2_inspect_into3(&b, v, di, tsn2_truthy(hidden), bi, ci, tsn2_truthy(colors)); return tsn2_sv(tsn2_sb_done(&b));
}
// util.inspect(value, options, depth, colors) (lib/node/util.ts): Node's option handling, custom inspectors included
TSN2_FN TsnV __tsn2_inspect_call(TsnV v, TsnV opts, TsnV depth, TsnV colors) { TsnV a[4] = { v, opts, depth, colors }; return tsn2_inspect_call(4, a); }
// the columns a string without ANSI escapes takes on a terminal (Node's internal getStringWidth)
TSN2_FN TsnV __tsn2_string_width(TsnV s) { TsnSB2 b = {0}; tsn2_sb_str(&b, tsn2_s(s)); size_t w = tsn2_width(&b); free(b.u); return tsn2_num((double)w); }
// util.inspect itself: the third argument of custom inspectors
TSN2_FN TsnV __tsn2_set_inspect_fn(TsnV f) { tsn2_insp_fns_init(); tsn2_insp_user_fn = f; return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_inspect_styles(void) { tsn2_insp_tables(); return tsn2_insp_styles; }
TSN2_FN TsnV __tsn2_inspect_colors(void) { tsn2_insp_tables(); return tsn2_insp_colors; }
// console's colorMode 'auto' for descriptor fd (tsn2_should_colorize), and lib/internal/tty.js getColorDepth() on the
// process environment
TSN2_FN TsnV __tsn2_should_colorize(TsnV fd) { return tsn2_bool(tsn2_should_colorize(tsn2_node_int(fd))); }
// util.formatWithOptions(inspectOptions, ...args) (also accepts boolean colors)
TSN2_FN TsnV __tsn2_format_colors(TsnV arr, TsnV opts) {
  TsnArr2 *p = tsn2_arr(arr); size_t n = p->len;
  TsnV *a = tsn2_node_vals(n); TSN2_NODE_ROOT_ARR(a, n);
  for (size_t i = 0; i < n; i++) a[i] = tsn2_arr_get(p, i);
  TsnStr2 *s = tsn2_format_opts((int)n, a, opts); free(a);
  return tsn2_pend ? TSN2_UNDEF : tsn2_sv(s);
}
// util.format(...args): console.log's formatting (w-v2lib's tsn2_format) over the elements of an array
TSN2_FN TsnV __tsn2_format(TsnV arr) {
  TsnArr2 *p = tsn2_arr(arr); size_t n = p->len;
  TsnV *a = tsn2_node_vals(n); TSN2_NODE_ROOT_ARR(a, n);
  for (size_t i = 0; i < n; i++) a[i] = tsn2_arr_get(p, i);
  TsnStr2 *s = tsn2_format((int)n, a); free(a); return tsn2_sv(s);
}
#endif

// ArrayBuffer / typed arrays / Buffer storage (needs the UTF-16 strings of tsn2_str.h)
#ifdef TSN2_STR_H
#include "tsn2_bytes.h"
#include "tsn2_elem.h"
#include "tsn2_hash.h"
#endif
#include "tsn2_proc.h"
#ifdef TSN2_BYTES_H
#include "tsn2_fdio.h"
#include "tsn2_tty.h"
#include "tsn2_fswatch.h"
#include "tsn2_net.h"
#ifdef TSN2_NET  // the program's link set has "net" (src/lir_opt.rs: it calls a __tsn2_tls_ / __tsn2_net_ native)
#include "tsn2_tls.h"
#include "tsn2_fetchnet.h"   // fetch's transport
#endif
#ifdef TSN2_ZLIB  // the program's link set has "zlib": it calls a __tsn2_zlib_ / __tsn2_brotli_ native (src/lir_opt.rs)
#include "tsn2_zlib.h"
#endif
#ifdef TSN2_HTTP  // the program's link set has "http": it calls a __tsn2_hp_ native (src/lir_opt.rs)
#include "tsn2_http.h"
#endif
#ifdef TSN2_SQLITE  // the program's link set has "sqlite": it calls a __tsn2_sqlite_ native (src/lir_opt.rs)
#include "tsn2_sqlite.h"
#endif
#ifdef TSN2_OSSL  // the program's link set has "ossl": it calls a __tsn2_ossl_ native (src/lir_opt.rs)
#include "tsn2_ossl.h"
#endif
#ifdef TSN2_GPU  // the program's link set has "gpu": it calls a __tsn2_gpu_ native (src/lir_opt.rs)
#include "tsn2_gpu.h"
#endif
#ifdef TSN2_WIN  // the program's link set has "win": it calls a __tsn2_win_ / __tsn2_text_ native (src/lir_opt.rs)
#include "tsn2_win.h"
#endif
#ifdef TSN2_WASM  // the program's link set has "wasm": it calls a __tsn2_wasm_ native (src/lir_opt.rs)
#include "tsn2_wasm.h"
#endif
#endif
#ifdef TSN2_EMBED
#include "tsn2_embed.h"
#endif
#include "tsn2_js.h"  // natives of the JS built-ins written in TypeScript (lib/js, w-v2inl)
#include "tsn2_rtheat.h"  // the shipped profile's cold / warm / hot verdict on the runtime's functions (one-file build; tools/v2-rtheat.sh)
#include "tsn2_rtalign.h"  // every runtime function aligned (one-file build, -DTSN2_RTALIGN only; from the source, tools/v2-rtheat.py --classes all)
#endif

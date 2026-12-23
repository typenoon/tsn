// tsn2_fdio.h — asynchronous child processes and descriptor streams for lib/node (child_process.ts, internal/fdstream.ts):
// natives over the event-loop sources of rt/tsn2_loop.h (tsn2_io_watch / tsn2_child_watch). Included by tsn2_node.h
// after tsn2_proc.h and tsn2_bytes.h.
//
// A JS callback handed to a watcher lives in tsn2_fdcb (malloc'd, traced by tsn2_fdcb_trace: the loop's own tables are not
// GC roots); the watcher's ud is the slot number. Slots are freed when the watcher is removed (io) or has fired (child).
#ifndef TSN2_FDIO_H
#define TSN2_FDIO_H
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>

typedef struct { TsnV fn; int h; bool live, child; } TsnFdCb2;
TSN2_VAR TsnFdCb2 *tsn2_fdcb; TSN2_VAR int tsn2_nfdcb; TSN2_VAR int tsn2_fdcbcap; TSN2_VAR bool tsn2_fdcb_traced;
TSN2_FN void tsn2_fdcb_trace(void *data) {
  (void)data;
  for (int i = 0; i < tsn2_nfdcb; i++) if (tsn2_fdcb[i].live) tsn2_visit_v(&tsn2_fdcb[i].fn);
}
TSN2_FN int tsn2_fdcb_new(TsnV fn, bool child) {
  if (!tsn2_fdcb_traced) { tsn2_fdcb_traced = true; tsn2_gc_tracer(tsn2_fdcb_trace, NULL); }
  int s = -1;
  for (int i = 0; i < tsn2_nfdcb; i++) if (!tsn2_fdcb[i].live) { s = i; break; }
  if (s < 0) {
    if (tsn2_nfdcb == tsn2_fdcbcap) { tsn2_fdcbcap = tsn2_fdcbcap ? tsn2_fdcbcap * 2 : 16; tsn2_fdcb = (TsnFdCb2 *)realloc(tsn2_fdcb, sizeof(TsnFdCb2) * (size_t)tsn2_fdcbcap); }
    s = tsn2_nfdcb++;
  }
  tsn2_fdcb[s].fn = fn; tsn2_fdcb[s].h = -1; tsn2_fdcb[s].live = true; tsn2_fdcb[s].child = child;
  return s;
}

// ---- fd readiness: cb(events) with TSN2_IO_R 1 / TSN2_IO_W 2 / TSN2_IO_ERR 4 ----
TSN2_FN void tsn2_fdio_on_io(void *ud, int fd, int events) {
  (void)fd; int s = (int)(intptr_t)ud;
  if (s >= tsn2_nfdcb || !tsn2_fdcb[s].live) return;
  TsnV a = tsn2_num((double)events), fn = tsn2_fdcb[s].fn;
  tsn2_call(fn, TSN2_UNDEF, 1, &a);
}
// watch fd for events; the handle (>= 0) or -errno
TSN2_FN TsnV __tsn2_io_watch(TsnV fdv, TsnV evv, TsnV fn) {
#ifdef TSN2_EMBED
  return tsn2_num(-(double)ENOTSUP);
#endif
  int s = tsn2_fdcb_new(fn, false);
  int h = tsn2_io_watch(tsn2_node_int(fdv), tsn2_node_int(evv), tsn2_fdio_on_io, (void *)(intptr_t)s, fn);
  if (h < 0) { int e = errno; tsn2_fdcb[s].live = false; return tsn2_num(-(double)e); }
  tsn2_fdcb[s].h = h;
  return tsn2_num((double)(h * 65536 + s));   // the slot travels with the handle
}
TSN2_FN TsnV __tsn2_io_modify(TsnV hv, TsnV evv) { int hs = tsn2_node_int(hv); if (hs >= 0) tsn2_io_modify(hs / 65536, tsn2_node_int(evv)); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_io_unwatch(TsnV hv) {
  int hs = tsn2_node_int(hv); if (hs < 0) return TSN2_UNDEF;
  int h = hs / 65536, s = hs % 65536;
  tsn2_io_unwatch(h);
  if (s < tsn2_nfdcb && tsn2_fdcb[s].h == h) { tsn2_fdcb[s].live = false; tsn2_fdcb[s].fn = TSN2_UNDEF; }
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_io_ref(TsnV hv, TsnV ref) { int hs = tsn2_node_int(hv); if (hs >= 0) tsn2_io_ref(hs / 65536, tsn2_truthy(ref)); return TSN2_UNDEF; }

// ---- child exit: cb(exitCode, signal) — exitCode null when killed by a signal (then signal is its number, else 0) ----
TSN2_FN void tsn2_fdio_on_child(void *ud, pid_t pid, int wstatus) {
  (void)pid; int s = (int)(intptr_t)ud;
  if (s >= tsn2_nfdcb || !tsn2_fdcb[s].live) return;
  TsnV fn = tsn2_fdcb[s].fn;
  tsn2_fdcb[s].live = false; tsn2_fdcb[s].fn = TSN2_UNDEF;
  TsnV a[2];
  if (WIFSIGNALED(wstatus)) { a[0] = TSN2_NULL; a[1] = tsn2_num((double)WTERMSIG(wstatus)); }
  else { a[0] = tsn2_num((double)WEXITSTATUS(wstatus)); a[1] = tsn2_num(0); }
  tsn2_call(fn, TSN2_UNDEF, 2, a);
}
TSN2_FN TsnV __tsn2_child_watch(TsnV pidv, TsnV fn) {
#ifdef TSN2_EMBED
  return tsn2_num(-(double)ENOTSUP);
#endif
  int s = tsn2_fdcb_new(fn, true);
  int h = tsn2_child_watch((pid_t)tsn2_node_int(pidv), tsn2_fdio_on_child, (void *)(intptr_t)s, fn);
  if (h < 0) { int e = errno; tsn2_fdcb[s].live = false; return tsn2_num(-(double)e); }
  tsn2_fdcb[s].h = h;
  return tsn2_num((double)h);
}
TSN2_FN TsnV __tsn2_child_ref(TsnV hv, TsnV ref) { int h = tsn2_node_int(hv); if (h >= 0) tsn2_child_ref(h, tsn2_truthy(ref)); return TSN2_UNDEF; }

// ---- spawn: [pid, stdin fd, stdout fd, stderr fd, the fds of child descriptors 3, 4, ...] (-1 where there is no pipe), or [-errno] ----
// modes per fd: -1 IPC (socket pair), 0 pipe (a socket pair from 3 on: both ways), 1 ignore, 2 inherit, 3 + n the parent's descriptor n. The parent's
// ends are non-blocking (read and written by the loop).
TSN2_FN TsnV __tsn2_spawn(TsnV filev, TsnV args, TsnV env, TsnV cwdv, TsnV modev, TsnV detachedv) {
#ifdef TSN2_EMBED
  TsnV err = tsn2_num(-(double)ENOTSUP); return tsn2_new_arr(1, &err);
#endif
  int modes[3], fds[3];
  for (int i = 0; i < 3; i++) modes[i] = tsn2_isarr(modev) && (uint32_t)i < ((TsnArr2 *)tsn2_o(modev))->len ? (int)tsn2_tonum(tsn2_arr_get(((TsnArr2 *)tsn2_o(modev)), i)) : 0;
  char *file = tsn2_node_cstr(filev), **argv = tsn2_proc_strv(args), **envp = tsn2_proc_strv(env);
  char *dir = tsn2_isstr(cwdv) && tsn2_s(cwdv)->len ? tsn2_node_cstr(cwdv) : NULL;
  int nx = tsn2_isarr(modev) && ((TsnArr2 *)tsn2_o(modev))->len > 3 ? (int)((TsnArr2 *)tsn2_o(modev))->len - 3 : 0, xerr = 0;
  int *src = (int *)malloc(sizeof(int) * (size_t)(nx + 1)), *end = (int *)malloc(sizeof(int) * (size_t)(nx + 1));   // the child's descriptors, our ends
  for (int i = 0; i < nx; i++) {
    int m = (int)tsn2_tonum(tsn2_arr_get(((TsnArr2 *)tsn2_o(modev)), 3 + i)), sp[2];
    src[i] = m == 2 ? 3 + i : m >= 3 ? m - 3 : -1; end[i] = -1;
    if (m == 0 || m == -1) {
      if (xerr || tsn2_socketpair_cloexec(sp) < 0) { if (!xerr) xerr = errno; continue; }
      end[i] = sp[0]; src[i] = sp[1];
    }
  }
  int pid = xerr ? -xerr : tsn2_spawn_core(file, argv, envp, dir, modes, tsn2_truthy(detachedv), fds, src, nx);
  for (int i = 0; i < nx; i++) if (end[i] >= 0) close(src[i]);
  free(file); tsn2_proc_freev(argv); tsn2_proc_freev(envp); free(dir); free(src);
  if (pid < 0) {
    for (int i = 0; i < nx; i++) if (end[i] >= 0) close(end[i]);
    free(end);
    TsnV e = tsn2_num((double)pid); return tsn2_new_arr(1, &e);
  }
  TsnV *r = (TsnV *)malloc(sizeof(TsnV) * (size_t)(4 + nx));   // (numbers only)
  r[0] = tsn2_num((double)pid);
  for (int i = 0; i < 3 + nx; i++) {
    int f = i < 3 ? fds[i] : end[i - 3];
    if (f >= 0) fcntl(f, F_SETFL, fcntl(f, F_GETFL) | O_NONBLOCK);
    r[1 + i] = tsn2_num((double)f);
  }
  TsnV res = tsn2_new_arr(4 + nx, r);
  free(r); free(end);
  return res;
}

// the parent's end of a pipe whose other end is closed (the stdio of a child that could not be started), -1 on failure
TSN2_FN TsnV __tsn2_dead_pipe(TsnV writerv) {
  int p[2], w = tsn2_truthy(writerv);
  if (tsn2_pipe_cloexec(p) < 0) return tsn2_num(-1);
  close(p[!w]);
  if (!w) fcntl(p[0], F_SETFL, fcntl(p[0], F_GETFL) | O_NONBLOCK);
  return tsn2_num((double)p[w]);
}
// ---- descriptor I/O ----
// one read(2) into view bytes [off, off + len): the count (0 = EOF), or -errno (-EAGAIN: nothing yet)
TSN2_FN TsnV __tsn2_fd_read_nb(TsnV fdv, TsnV v, TsnV offv, TsnV lenv) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TsnTA2 *t = tsn2_ta(v); size_t off = (size_t)tsn2_tonum(offv), len = (size_t)tsn2_tonum(lenv);
  if (off + len > tsn2_ta_bytes(t)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "read out of the buffer's bounds");
  ssize_t n;
  do { n = read(tsn2_node_int(fdv), tsn2_ta_ptr(t) + off, len); } while (n < 0 && errno == EINTR);
  return tsn2_num(n < 0 ? -(double)errno : (double)n);
}
// write all of view bytes [off, off + len) (blocking descriptors; EAGAIN on a non-blocking one waits with poll): 0 or -errno.
// SIGPIPE is ignored around the write so a closed reader gives EPIPE, as in Node.
TSN2_FN TsnV __tsn2_fd_write_all(TsnV fdv, TsnV v, TsnV offv, TsnV lenv) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TsnTA2 *t = tsn2_ta(v); size_t off = (size_t)tsn2_tonum(offv), len = (size_t)tsn2_tonum(lenv);
  if (off + len > tsn2_ta_bytes(t)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "write out of the buffer's bounds");
  int f = tsn2_node_int(fdv);
  if (f == 1) tsn2_flush();
  struct sigaction ign = { 0 }, oldpipe; ign.sa_handler = SIG_IGN; sigaction(SIGPIPE, &ign, &oldpipe);
  int err = 0; size_t done = 0;
  while (done < len) {
    ssize_t n = write(f, tsn2_ta_ptr(t) + off + done, len - done);
    if (n >= 0) { done += (size_t)n; continue; }
    if (errno == EINTR) continue;
    if (errno == EAGAIN) { struct pollfd p = { .fd = f, .events = POLLOUT }; poll(&p, 1, -1); continue; }
    err = errno; break;
  }
  sigaction(SIGPIPE, &oldpipe, NULL);
  return tsn2_num(-(double)err);
}
// bytes waiting to be read on fd (FIONREAD), 0 if unknown
TSN2_FN TsnV __tsn2_fd_pending(TsnV fdv) { int n = 0; if (ioctl(tsn2_node_int(fdv), FIONREAD, &n) < 0) n = 0; return tsn2_num((double)n); }
// ---- signals (process.on("SIGINT", ...)): as libuv, a handler writes each delivery's number to a self-pipe watched by the
// loop (unref'd: signal listeners do not keep the process alive); fn(signo) runs for each delivery ----
TSN2_VAR int tsn2_sig_pipe[2] TSN2_I(= { -1, -1 }); TSN2_VAR int tsn2_sig_io TSN2_I(= -1); TSN2_VAR TsnV tsn2_sig_fn;
TSN2_FN void tsn2_sig_handler(int sig) { int e = errno; unsigned char b = (unsigned char)sig; ssize_t r = write(tsn2_sig_pipe[1], &b, 1); (void)r; errno = e; }
TSN2_FN void tsn2_sig_cb(void *ud, int fd, int ev) {
  (void)ud; (void)ev; unsigned char buf[64]; ssize_t n; bool first = true;
  while ((n = read(fd, buf, sizeof buf)) > 0)
    for (ssize_t i = 0; i < n; i++) {
      if (!first) tsn2_after_cb();
      first = false;
      TsnV a[1] = { tsn2_num((double)buf[i]) };
      tsn2_call(tsn2_sig_fn, TSN2_UNDEF, 1, a);
    }
}
// Dying by a signal keeps what the program printed, as in Node (its handler exits through libuv, which drains the pending
// writes): SIGINT / SIGTERM / SIGHUP / SIGQUIT get a handler that flushes the runtime's buffered standard output, then
// re-raises with the default action (v1: rt/tsn_node.h tsn_node_die_flush). For `process.kill(process.pid, sig)` the
// handler normally sees the complete pending prefix. An external signal can interrupt
// fwrite after the kernel accepted the bytes but before either buffer was cleared.
static const int tsn2_die_sigs[] = { SIGINT, SIGTERM, SIGHUP, SIGQUIT };
TSN2_VAR void (*tsn2_die_hook)(void);   // terminal settings to put back (rt/tsn2_tty.h)
TSN2_FN void tsn2_die_flush(int sig) {
  // Never wait on an interrupted writer or re-enter stdio. A write in flight
  // may be partial. If idle, take the published prefix once, until termination.
  if (tsn2_stdout_claim()) {
    size_t n = __atomic_load_n(&tsn2_on, __ATOMIC_ACQUIRE), i = 0;
    struct stat st;
    bool pipe = n && fstat(STDOUT_FILENO, &st) == 0 && (S_ISFIFO(st.st_mode) || S_ISSOCK(st.st_mode));
    if (pipe) signal(SIGPIPE, SIG_IGN);  // a closed reader must not replace the terminating signal
    while (i < n) {
      size_t count = n - i;
      if (pipe) {
        // Give a reader time to drain between chunks, but let a stalled
        // pipe go after 100 ms without progress. O_NONBLOCK would affect
        // the parent's copy of the same open file description.
        struct pollfd fd = { STDOUT_FILENO, POLLOUT, 0 };
        if (poll(&fd, 1, 100) != 1 || !(fd.revents & POLLOUT)) break;
        if (count > PIPE_BUF) count = PIPE_BUF;
      }
      ssize_t wrote = write(STDOUT_FILENO, tsn2_obuf + i, count);
      if (wrote > 0) i += (size_t)wrote;
      else if (wrote >= 0 || errno != EINTR) break;
    }
  }
  tsn2_exit_reports_from(true);   // TSN2_GC_STATS / TSN_V2_FN_COUNT (not async-signal-safe: diagnostics only)
  if (tsn2_die_hook) tsn2_die_hook();
  signal(sig, SIG_DFL);
  raise(sig);
}
TSN2_FN bool tsn2_is_die_sig(int sig) { for (int i = 0; i < 4; i++) if (tsn2_die_sigs[i] == sig) return true; return false; }
#if TSN2_RT_UNIT && !defined(TSN2_EMBED)   // embedded libraries never install process-wide signal handlers
__attribute__((constructor)) TSN2_FN void tsn2_die_init(void) {
  for (int i = 0; i < 4; i++) {
    struct sigaction old; if (sigaction(tsn2_die_sigs[i], NULL, &old) == 0 && old.sa_handler == SIG_IGN) continue;   // nohup keeps SIG_IGN
    struct sigaction sa; memset(&sa, 0, sizeof sa); sa.sa_handler = tsn2_die_flush; sigemptyset(&sa.sa_mask);
    sigaction(tsn2_die_sigs[i], &sa, NULL);
  }
}
#endif
// on: install the handler for signo (fn receives every delivery); off: back to the default action (for the dying signals: the flushing handler above)
TSN2_FN TsnV __tsn2_signal_set(TsnV signov, TsnV on, TsnV fn) {
#ifdef TSN2_EMBED
  return tsn2_num(-(double)ENOTSUP);
#endif
  int sig = tsn2_node_int(signov);
  if (tsn2_sig_pipe[0] < 0) {
    if (pipe(tsn2_sig_pipe) < 0) return tsn2_num(-(double)errno);
    for (int k = 0; k < 2; k++) { fcntl(tsn2_sig_pipe[k], F_SETFL, O_NONBLOCK); fcntl(tsn2_sig_pipe[k], F_SETFD, FD_CLOEXEC); }
    tsn2_gc_root(&tsn2_sig_fn);
  }
  tsn2_sig_fn = fn;
  if (tsn2_sig_io < 0) {
    tsn2_sig_io = tsn2_io_watch(tsn2_sig_pipe[0], TSN2_IO_R, tsn2_sig_cb, NULL, TSN2_UNDEF);
    if (tsn2_sig_io < 0) return tsn2_num(-(double)errno);
    tsn2_io_ref(tsn2_sig_io, false);
  }
  struct sigaction sa; memset(&sa, 0, sizeof sa);
  sa.sa_handler = tsn2_truthy(on) ? tsn2_sig_handler : tsn2_is_die_sig(sig) ? tsn2_die_flush : SIG_DFL; sa.sa_flags = SA_RESTART; sigemptyset(&sa.sa_mask);
  return tsn2_num(sigaction(sig, &sa, NULL) < 0 ? -(double)errno : 0);
}

// ---- the end of the program (tsn2.h tsn2_exit): fn(0, code) for 'beforeExit' while it leaves the loop work to do, then
// fn(1, code) for 'exit', whose number result is the exit code ----
TSN2_VAR TsnV tsn2_node_exit_fn;
TSN2_FN int tsn2_node_exit_hook(int code) {
  for (;;) {
    TsnV a[2] = { tsn2_num(0), tsn2_num((double)code) };
    tsn2_call(tsn2_node_exit_fn, TSN2_UNDEF, 2, a); tsn2_after_cb();
    tsn2_gc_timers();
    if (!tsn2_timers_alive() && !tsn2_loop_ext_alive()) break;   // unref'd timers do not count (tsn2_async.h)
    tsn2_run_loop();
  }
  TsnV a[2] = { tsn2_num(1), tsn2_num((double)code) };
  TsnV r = tsn2_call(tsn2_node_exit_fn, TSN2_UNDEF, 2, a); tsn2_after_cb();
  return tsn2_isnum(r) ? (int)tsn2_tonum(r) & 0xff : code;
}
TSN2_FN TsnV __tsn2_set_exit_hook(TsnV fn) {
  if (!tsn2_node_exit_fn) tsn2_gc_root(&tsn2_node_exit_fn);
  tsn2_node_exit_fn = fn; tsn2_exit_hook = tsn2_node_exit_hook;
  return TSN2_UNDEF;
}

// ---- process 'uncaughtException' / 'unhandledRejection': fn(origin, value, promise) returns true when listeners took it
// (origin 0: an uncaught exception, 1: an unhandled rejection) ----
TSN2_VAR TsnV tsn2_node_uncaught_fn;
TSN2_FN bool tsn2_node_uncaught(TsnV v, TsnV promise, int origin) {
  TsnV a[3] = { tsn2_num((double)origin), v, promise };
  TsnV r = tsn2_call(tsn2_node_uncaught_fn, TSN2_UNDEF, 3, a);
  return tsn2_pend || tsn2_truthy(r);
}
TSN2_FN TsnV __tsn2_set_uncaught_hook(TsnV fn) {
  if (!tsn2_node_uncaught_fn) tsn2_gc_root(&tsn2_node_uncaught_fn);
  tsn2_node_uncaught_fn = fn; tsn2_uncaught_hook = tsn2_node_uncaught;
  return TSN2_UNDEF;
}

// (__tsn2_kill: tsn2_proc.h)
TSN2_FN TsnV __tsn2_fd_close(TsnV fdv) { return tsn2_num(close(tsn2_node_int(fdv)) < 0 ? -(double)errno : 0); }
#endif

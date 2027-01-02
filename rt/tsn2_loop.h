// tsn2_loop.h — external event sources of the v2 event loop (fd readiness, child exit, close callbacks).
//
// CONTRACT (docs/REPORT-v2exc.md "event sources"; the runtime of node:net / node:child_process / fs streams builds on it):
//
//   enum { TSN2_IO_R = 1, TSN2_IO_W = 2, TSN2_IO_ERR = 4 };
//   typedef void (*TsnIoCb2)(void *ud, int fd, int events);
//   int  tsn2_io_watch(int fd, int events, TsnIoCb2 cb, void *ud, TsnV keep);
//        Watch fd for TSN2_IO_R and/or TSN2_IO_W (level-triggered epoll). Returns a handle >= 0, or -1 with errno set
//        (EEXIST: the fd is already watched; one watcher per fd, change its events with tsn2_io_modify).
//        cb gets the ready events; TSN2_IO_ERR means EPOLLERR/EPOLLHUP (it is always reported, even if not asked for).
//        keep: the JS value (or TSN2_UNDEF) that must stay alive while the watcher exists (traced: a GC root).
//        ud is not traced: point it at malloc'd memory or at something keep reaches.
//        The fd is not closed by the loop.
//   void tsn2_io_modify(int h, int events);     new event set (0 = keep the watcher but wait for nothing)
//   void tsn2_io_unwatch(int h);                remove; safe inside any callback, including the watcher's own;
//                                               no callback of h runs after it returns
//   void tsn2_io_ref(int h, bool ref);          an unref'd watcher does not keep the process alive (handle.unref()); default ref'd
//   typedef void (*TsnChildCb2)(void *ud, pid_t pid, int wstatus);
//   int  tsn2_child_watch(pid_t pid, TsnChildCb2 cb, void *ud, TsnV keep);
//        Call cb once when the child exits (wstatus as from waitpid; the loop reaps the child). Returns a handle >= 0 or -1.
//        Uses pidfd_open (Linux >= 5.3); without it, a SIGCHLD self-pipe plus waitpid(pid, WNOHANG). Keeps the process alive
//        until the child exits (or tsn2_child_unwatch).
//   void tsn2_child_unwatch(int h);
//   void tsn2_child_ref(int h, bool ref);       an unref'd child does not keep the process alive; default ref'd
//   void tsn2_on_close(void (*cb)(void *ud), void *ud);
//        Run cb in the close phase of this loop iteration (after check), like libuv's close callbacks ('close' events).
//
//   Phases of one iteration (libuv's uv_run): timers -> poll -> check (setImmediate) -> close.
//   Poll waits in epoll_wait for: 0 ms if immediates or close callbacks are pending, else until the first timer, else forever
//   (when only referenced watchers remain). The loop ends when no timer, immediate, close callback, referenced io watcher
//   or child watcher is left.
//   Callbacks are plain C: one that calls JS (tsn2_call ...) just returns; after EVERY io / child / close callback the loop
//   reports a pending exception as uncaught (tsn2_job_done) and runs process.nextTick callbacks and microtasks
//   (tsn2_ticks_and_rejections), as Node's MakeCallback does. Callbacks may add and remove watchers, timers, immediates.
//   JS callbacks run on one thread. File workers notify this loop via a watched pipe (tsn2_fsasync.h).
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <time.h>
#include <unistd.h>
#ifdef __APPLE__
#include <sys/event.h>
#else
#include <sys/epoll.h>
#include <sys/syscall.h>
#endif
#include <sys/types.h>
#include <sys/wait.h>

enum { TSN2_IO_R = 1, TSN2_IO_W = 2, TSN2_IO_ERR = 4 };
typedef void (*TsnIoCb2)(void *ud, int fd, int events);
typedef void (*TsnChildCb2)(void *ud, pid_t pid, int wstatus);

// The async context (AsyncLocalStorage, lib/node/async_hooks.ts): the value of the code that runs now; undefined
// outside any run(). Whatever runs code later keeps the value it was set up with and puts it back around the call:
// promise reactions and await (then() / await), microtasks, ticks, timers (tsn2_async.h), io and child watchers (here:
// the context that registered them, as Node's handles). A GC root: registered by the first __tsn2_actx_set.
TSN2_VAR TsnV tsn2_actx TSN2_I(= TSN2_UNDEF);
TSN2_FN TsnV __tsn2_actx_get(void) { return tsn2_actx; }
TSN2_FNS TsnV __tsn2_actx_set(TsnV v) {
  static bool root; if (!root) { root = true; tsn2_gc_root(&tsn2_actx); }
  TsnV old = tsn2_actx; tsn2_actx = v; return old;
}

typedef struct { int fd, events; TsnIoCb2 cb; void *ud; TsnV keep, actx; uint32_t gen; bool live, ref; } TsnWatch2;
TSN2_VAR TsnWatch2 *tsn2_w; TSN2_VAR int tsn2_nw; TSN2_VAR int tsn2_wcap;  // handles index tsn2_w; free slots are reused (gen tells them apart)
TSN2_VAR int tsn2_epfd TSN2_I(= -1); TSN2_VAR int tsn2_wref;                      // live referenced io watchers

typedef struct { pid_t pid; TsnChildCb2 cb; void *ud; TsnV keep; int pidfd, io; bool live, ref; } TsnChild2;
TSN2_VAR TsnChild2 *tsn2_ch; TSN2_VAR int tsn2_nch; TSN2_VAR int tsn2_chcap; TSN2_VAR int tsn2_chlive;  // chlive: live referenced children
TSN2_VAR int tsn2_sigpipe[2] TSN2_I(= {-1, -1}); TSN2_VAR int tsn2_sigio TSN2_I(= -1);   // SIGCHLD fallback

typedef struct TsnClose2 { void (*cb)(void *); void *ud; TsnV actx; struct TsnClose2 *next; } TsnClose2;
TSN2_VAR TsnClose2 *tsn2_closes; TSN2_VAR TsnClose2 *tsn2_closes_last;

static void tsn2_job_done(void);
TSN2_FN void tsn2_ticks_and_rejections(void);
TSN2_FN void tsn2_after_cb(void) { tsn2_job_done(); tsn2_ticks_and_rejections(); }

#ifndef __APPLE__
TSN2_FN uint32_t tsn2_ep_events(int ev) { return (ev & TSN2_IO_R ? EPOLLIN | EPOLLRDHUP : 0) | (ev & TSN2_IO_W ? EPOLLOUT : 0); }
#endif

// the watchers' and children's keep values are GC roots
TSN2_FN void tsn2_loop_trace(void *d) {
  (void)d;
  for (int i = 0; i < tsn2_nw; i++) if (tsn2_w[i].live) { tsn2_visit_v(&tsn2_w[i].keep); tsn2_visit_v(&tsn2_w[i].actx); }
  for (int i = 0; i < tsn2_nch; i++) if (tsn2_ch[i].live) tsn2_visit_v(&tsn2_ch[i].keep);
  for (TsnClose2 *c = tsn2_closes; c; c = c->next) tsn2_visit_v(&c->actx);
}
TSN2_FNS void tsn2_loop_roots(void) { static bool on; if (!on) { on = true; tsn2_gc_tracer(tsn2_loop_trace, NULL); } }
#ifdef __APPLE__
TSN2_FN int tsn2_kq_wait(struct kevent *ev, int max, int ms) {
  struct timespec ts, *tsp = NULL;
  if (ms >= 0) { ts.tv_sec = ms / 1000; ts.tv_nsec = (long)(ms % 1000) * 1000000L; tsp = &ts; }
  return kevent(tsn2_epfd, NULL, 0, ev, max, tsp);
}
TSN2_FN int tsn2_io_watch(int fd, int events, TsnIoCb2 cb, void *ud, TsnV keep) {
  if (tsn2_epfd < 0) { if ((tsn2_epfd = kqueue()) < 0) return -1; fcntl(tsn2_epfd, F_SETFD, FD_CLOEXEC); tsn2_loop_roots(); }
  for (int i = 0; i < tsn2_nw; i++) if (tsn2_w[i].live && tsn2_w[i].fd == fd) { errno = EEXIST; return -1; }
  if (fcntl(fd, F_GETFD) < 0) return -1;
  int h = -1;
  for (int i = 0; i < tsn2_nw; i++) if (!tsn2_w[i].live) { h = i; break; }
  if (h < 0) {
    if (tsn2_nw == tsn2_wcap) { tsn2_wcap = tsn2_wcap ? tsn2_wcap * 2 : 8; tsn2_w = (TsnWatch2 *)realloc(tsn2_w, sizeof(TsnWatch2) * (size_t)tsn2_wcap); }
    h = tsn2_nw++; tsn2_w[h].gen = 0;
  }
  TsnWatch2 *w = &tsn2_w[h];
  void *udata = (void *)(uintptr_t)((uint64_t)(w->gen + 1) << 32 | (uint32_t)h);
  struct kevent ch[2]; int nch = 0;
  if (events & TSN2_IO_R) EV_SET(&ch[nch++], (uintptr_t)fd, EVFILT_READ, EV_ADD | EV_ENABLE, 0, 0, udata);
  if (events & TSN2_IO_W) EV_SET(&ch[nch++], (uintptr_t)fd, EVFILT_WRITE, EV_ADD | EV_ENABLE, 0, 0, udata);
  if (nch && kevent(tsn2_epfd, ch, nch, NULL, 0, NULL) < 0) {
    int e = errno;
    if (nch == 2) { EV_SET(&ch[0], (uintptr_t)fd, EVFILT_READ, EV_DELETE, 0, 0, NULL); kevent(tsn2_epfd, ch, 1, NULL, 0, NULL); }
    if (h == tsn2_nw - 1) tsn2_nw--;
    errno = e;
    return -1;
  }
  w->gen++; w->fd = fd; w->events = events; w->cb = cb; w->ud = ud; w->keep = keep; w->actx = tsn2_actx; w->live = true; w->ref = true;
  tsn2_wref++;
  return h;
}
TSN2_FN void tsn2_io_modify(int h, int events) {
  TsnWatch2 *w = &tsn2_w[h]; if (!w->live) return;
  int old = w->events;
  void *udata = (void *)(uintptr_t)((uint64_t)w->gen << 32 | (uint32_t)h);
  struct kevent ch[2]; int nch = 0;
  if ((events & TSN2_IO_R) && !(old & TSN2_IO_R)) EV_SET(&ch[nch++], (uintptr_t)w->fd, EVFILT_READ, EV_ADD | EV_ENABLE, 0, 0, udata);
  else if (!(events & TSN2_IO_R) && (old & TSN2_IO_R)) EV_SET(&ch[nch++], (uintptr_t)w->fd, EVFILT_READ, EV_DELETE, 0, 0, NULL);
  if ((events & TSN2_IO_W) && !(old & TSN2_IO_W)) EV_SET(&ch[nch++], (uintptr_t)w->fd, EVFILT_WRITE, EV_ADD | EV_ENABLE, 0, 0, udata);
  else if (!(events & TSN2_IO_W) && (old & TSN2_IO_W)) EV_SET(&ch[nch++], (uintptr_t)w->fd, EVFILT_WRITE, EV_DELETE, 0, 0, NULL);
  for (int i = 0; i < nch; i++) kevent(tsn2_epfd, &ch[i], 1, NULL, 0, NULL);
  w->events = events;
}
TSN2_FN void tsn2_io_unwatch(int h) {
  TsnWatch2 *w = &tsn2_w[h]; if (!w->live) return;
  struct kevent ch;
  if (w->events & TSN2_IO_R) { EV_SET(&ch, (uintptr_t)w->fd, EVFILT_READ, EV_DELETE, 0, 0, NULL); kevent(tsn2_epfd, &ch, 1, NULL, 0, NULL); }
  if (w->events & TSN2_IO_W) { EV_SET(&ch, (uintptr_t)w->fd, EVFILT_WRITE, EV_DELETE, 0, 0, NULL); kevent(tsn2_epfd, &ch, 1, NULL, 0, NULL); }
  if (w->ref) tsn2_wref--;
  w->live = false; w->keep = w->actx = TSN2_UNDEF;
}
#else
TSN2_FN int tsn2_io_watch(int fd, int events, TsnIoCb2 cb, void *ud, TsnV keep) {
  if (tsn2_epfd < 0) { if ((tsn2_epfd = epoll_create1(EPOLL_CLOEXEC)) < 0) return -1; tsn2_loop_roots(); }
  int h = -1;
  for (int i = 0; i < tsn2_nw; i++) if (!tsn2_w[i].live) { h = i; break; }
  if (h < 0) {
    if (tsn2_nw == tsn2_wcap) { tsn2_wcap = tsn2_wcap ? tsn2_wcap * 2 : 8; tsn2_w = (TsnWatch2 *)realloc(tsn2_w, sizeof(TsnWatch2) * (size_t)tsn2_wcap); }
    h = tsn2_nw++; tsn2_w[h].gen = 0;
  }
  TsnWatch2 *w = &tsn2_w[h];
  struct epoll_event e = { .events = tsn2_ep_events(events), .data.u64 = (uint64_t)(w->gen + 1) << 32 | (uint32_t)h };
  if (epoll_ctl(tsn2_epfd, EPOLL_CTL_ADD, fd, &e) < 0) { if (h == tsn2_nw - 1) tsn2_nw--; return -1; }
  w->gen++; w->fd = fd; w->events = events; w->cb = cb; w->ud = ud; w->keep = keep; w->actx = tsn2_actx; w->live = true; w->ref = true;
  tsn2_wref++;
  return h;
}
TSN2_FN void tsn2_io_modify(int h, int events) {
  TsnWatch2 *w = &tsn2_w[h]; if (!w->live) return;
  struct epoll_event e = { .events = tsn2_ep_events(events), .data.u64 = (uint64_t)w->gen << 32 | (uint32_t)h };
  epoll_ctl(tsn2_epfd, EPOLL_CTL_MOD, w->fd, &e); w->events = events;
}
TSN2_FN void tsn2_io_unwatch(int h) {
  TsnWatch2 *w = &tsn2_w[h]; if (!w->live) return;
  epoll_ctl(tsn2_epfd, EPOLL_CTL_DEL, w->fd, NULL);
  if (w->ref) tsn2_wref--;
  w->live = false; w->keep = w->actx = TSN2_UNDEF;
}
#endif
TSN2_FN void tsn2_io_ref(int h, bool ref) {
  TsnWatch2 *w = &tsn2_w[h]; if (!w->live || w->ref == ref) return;
  w->ref = ref; tsn2_wref += ref ? 1 : -1;
}

TSN2_FN void tsn2_on_close(void (*cb)(void *ud), void *ud) {
  TsnClose2 *c = (TsnClose2 *)calloc(1, sizeof *c); c->cb = cb; c->ud = ud; c->actx = tsn2_actx; tsn2_loop_roots();
  if (tsn2_closes_last) tsn2_closes_last->next = c; else tsn2_closes = c; tsn2_closes_last = c;
}
// the close phase: the callbacks queued before it starts
TSN2_FN void tsn2_run_closes(void) {
  for (TsnClose2 *c = tsn2_closes, *last = tsn2_closes_last; c; ) {
    bool end = c == last;
    tsn2_closes = c->next; if (!tsn2_closes) tsn2_closes_last = NULL;
    tsn2_actx = c->actx; c->cb(c->ud); tsn2_actx = TSN2_UNDEF;
    free(c); tsn2_after_cb();
    c = end ? NULL : tsn2_closes;
  }
}

// ---- children ----
TSN2_FN void tsn2_child_done(int h, int wstatus) {
  TsnChild2 *c = &tsn2_ch[h];
  if (c->io >= 0) tsn2_io_unwatch(c->io);
  if (c->pidfd >= 0) close(c->pidfd);
  c->live = false; if (c->ref) tsn2_chlive--;
  TsnChildCb2 cb = c->cb; void *ud = c->ud; pid_t pid = c->pid; c->keep = TSN2_UNDEF;
  cb(ud, pid, wstatus);
}
TSN2_FN void tsn2_child_try(int h) {
  int st; pid_t r = waitpid(tsn2_ch[h].pid, &st, WNOHANG);
  if (r == tsn2_ch[h].pid) tsn2_child_done(h, st);
  else if (r < 0 && errno == ECHILD) tsn2_child_done(h, 0);  // reaped elsewhere: status unknown
}
// the io callbacks below run inside the poll phase, which calls tsn2_after_cb after them
TSN2_FN void tsn2_child_pidfd_cb(void *ud, int fd, int ev) { (void)fd; (void)ev; tsn2_child_try((int)(intptr_t)ud); }
TSN2_FN void tsn2_sigchld(int sig) { (void)sig; int e = errno; ssize_t r = write(tsn2_sigpipe[1], "c", 1); (void)r; errno = e; }
TSN2_FN void tsn2_sigpipe_cb(void *ud, int fd, int ev) {
  (void)ud; (void)ev; char buf[64];
  while (read(fd, buf, sizeof buf) > 0) {}
  for (int i = 0; i < tsn2_nch; i++) if (tsn2_ch[i].live && tsn2_ch[i].pidfd < 0) tsn2_child_try(i);
}
TSN2_FN int tsn2_child_watch(pid_t pid, TsnChildCb2 cb, void *ud, TsnV keep) {
  int h = -1;
  for (int i = 0; i < tsn2_nch; i++) if (!tsn2_ch[i].live) { h = i; break; }
  if (h < 0) {
    if (tsn2_nch == tsn2_chcap) { tsn2_chcap = tsn2_chcap ? tsn2_chcap * 2 : 4; tsn2_ch = (TsnChild2 *)realloc(tsn2_ch, sizeof(TsnChild2) * (size_t)tsn2_chcap); }
    h = tsn2_nch++;
  }
  TsnChild2 *c = &tsn2_ch[h];
  *c = (TsnChild2){ .pid = pid, .cb = cb, .ud = ud, .keep = keep, .pidfd = -1, .io = -1, .live = true, .ref = true };
#if defined(SYS_pidfd_open) && !defined(TSN2_NO_PIDFD)  // TSN2_NO_PIDFD: test the SIGCHLD fallback
  c->pidfd = (int)syscall(SYS_pidfd_open, pid, 0);
#endif
  if (c->pidfd >= 0) {
    c->io = tsn2_io_watch(c->pidfd, TSN2_IO_R, tsn2_child_pidfd_cb, (void *)(intptr_t)h, TSN2_UNDEF);
    if (c->io >= 0) tsn2_io_ref(c->io, false);  // tsn2_chlive keeps the loop alive
  } else {
    if (tsn2_sigpipe[0] < 0) {
      if (pipe(tsn2_sigpipe) < 0) { c->live = false; return -1; }
      for (int k = 0; k < 2; k++) { fcntl(tsn2_sigpipe[k], F_SETFL, O_NONBLOCK); fcntl(tsn2_sigpipe[k], F_SETFD, FD_CLOEXEC); }
      struct sigaction sa; memset(&sa, 0, sizeof sa); sa.sa_handler = tsn2_sigchld; sa.sa_flags = SA_RESTART | SA_NOCLDSTOP;
      sigaction(SIGCHLD, &sa, NULL);
      tsn2_sigio = tsn2_io_watch(tsn2_sigpipe[0], TSN2_IO_R, tsn2_sigpipe_cb, NULL, TSN2_UNDEF);
      tsn2_io_ref(tsn2_sigio, false);
    }
  }
  tsn2_chlive++;
  if (c->pidfd < 0) tsn2_child_try(h);  // it may have exited before the handler was installed
  return h;
}
TSN2_FN void tsn2_child_unwatch(int h) {
  TsnChild2 *c = &tsn2_ch[h]; if (!c->live) return;
  if (c->io >= 0) tsn2_io_unwatch(c->io);
  if (c->pidfd >= 0) close(c->pidfd);
  c->live = false; c->keep = TSN2_UNDEF; if (c->ref) tsn2_chlive--;
}
TSN2_FN void tsn2_child_ref(int h, bool ref) {
  TsnChild2 *c = &tsn2_ch[h]; if (!c->live || c->ref == ref) return;
  c->ref = ref; tsn2_chlive += ref ? 1 : -1;
}

// ---- the loop's view ----
TSN2_FN bool tsn2_loop_ext_alive(void) { return tsn2_wref > 0 || tsn2_chlive > 0 || tsn2_closes; }
TSN2_FN bool tsn2_loop_ext_pending(void) { return tsn2_closes != NULL; }
TSN2_FN bool tsn2_gc_idle_due(void); TSN2_FN void tsn2_gc_idle(void);   // tsn2_gc_idle.h
TSN2_FN double tsn2_now_fresh(void);                                    // tsn2_async.h
#if defined(__GNUC__) && !defined(__clang__)
#define TSN2_LP_O2 __attribute__((optimize("O2")))
#else
#define TSN2_LP_O2
#endif
TSN2_VAR bool tsn2_in_poll;
TSN2_VAR double tsn2_poll_wall_ms;
TSN2_VAR double tsn2_wall_off_ms;
TSN2_VAR double tsn2_wall_sync_at;
TSN2_FN TSN2_LP_O2 double tsn2_wall_now_ms(void) {
  if (tsn2_in_poll) return tsn2_poll_wall_ms;
  struct timespec ts; clock_gettime(CLOCK_REALTIME, &ts);
  return floor((double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6);
}
TSN2_FN TSN2_LP_O2 TsnV __tsn2_wall_now_ms(void) { return tsn2_num(tsn2_wall_now_ms()); }
#ifndef TSN2_IDLE_MS
#define TSN2_IDLE_MS 250
#endif
// Node's loopStart milestone and libuv-style provider idle time. Subtract in integer
// nanoseconds on the same monotonic clock as performance.now (including under GC stress).
TSN2_VAR uint64_t tsn2_loop_start_ns;
TSN2_VAR uint64_t tsn2_loop_idle_ns;
TSN2_FN uint64_t tsn2_loop_ns(void) {
  struct timespec ts; tsn2_clock_mono(&ts);
  return (uint64_t)ts.tv_sec * 1000000000u + (uint64_t)ts.tv_nsec;
}
TSN2_FN TsnV __tsn2_loop_active_ms(void) {
  if (!tsn2_loop_start_ns) return tsn2_num(-1);
  return tsn2_num((double)(tsn2_loop_ns() - tsn2_loop_start_ns - tsn2_loop_idle_ns) / 1e6);
}
TSN2_FN TsnV __tsn2_loop_idle_ms(void) { return tsn2_num((double)tsn2_loop_idle_ns / 1e6); }

#ifdef __APPLE__
typedef struct kevent TsnPollEvent2;
#else
typedef struct epoll_event TsnPollEvent2;
#endif
TSN2_FN int tsn2_poll_wait(TsnPollEvent2 *ev, int ms) {
#ifdef __APPLE__
  return tsn2_kq_wait(ev, 64, ms);
#else
  return epoll_wait(tsn2_epfd, ev, 64, ms);
#endif
}
// Probe once like libuv with UV_METRICS_IDLE_TIME: already-ready events cost no idle
// time. Measure only a blocking wait, including one cut short by an event or signal.
TSN2_FN int tsn2_poll_ready(TsnPollEvent2 *ev, int ms) {
  int n = tsn2_poll_wait(ev, 0);
  if (n != 0 || ms == 0) return n;
  uint64_t start = tsn2_loop_ns();
  n = tsn2_poll_wait(ev, ms);
  tsn2_loop_idle_ns += tsn2_loop_ns() - start;
  return n;
}
// the poll phase: wait up to timeout_ms (-1 = forever) and run the ready callbacks
TSN2_FN TSN2_LP_O2 void tsn2_io_poll(double timeout_ms) {
  if (tsn2_epfd < 0 || (!tsn2_wref && !tsn2_chlive && timeout_ms < 0)) {  // unref'd watchers (signals) still fire while timers wait
    if (timeout_ms > 0) {
      if (tsn2_on) tsn2_flush();
      struct timespec ts = { (time_t)(timeout_ms / 1000), (long)(fmod(timeout_ms, 1000) * 1e6) };
      uint64_t start = tsn2_loop_ns();
      nanosleep(&ts, NULL);
      tsn2_loop_idle_ns += tsn2_loop_ns() - start;
    }
    return;
  }
  TsnPollEvent2 ev[64];
  int ms = timeout_ms < 0 ? -1 : (int)ceil(timeout_ms);
  if (ms != 0 && tsn2_on) tsn2_flush();   // what console.log buffered is out before the process waits (Node writes at once)
  int n;
  if ((ms < 0 || ms > TSN2_IDLE_MS) && tsn2_gc_idle_due()) {   // a long wait: after a while, memory back to the system
    uint64_t t0 = tsn2_gc_ns();
    n = tsn2_poll_ready(ev, TSN2_IDLE_MS);
    if (n == 0) {
      tsn2_gc_idle();
      if (ms > 0) { int gone = (int)((tsn2_gc_ns() - t0) / 1000000); ms = ms > gone ? ms - gone : 0; }
      n = tsn2_poll_ready(ev, ms);
    }
  } else n = tsn2_poll_ready(ev, ms);
  if (n > 0) {
    double mono = tsn2_now_fresh();
    if (mono >= tsn2_wall_sync_at || tsn2_wall_sync_at == 0) {
      struct timespec wts; clock_gettime(CLOCK_REALTIME, &wts);
      double wall = floor((double)wts.tv_sec * 1000.0 + (double)wts.tv_nsec / 1e6);
      tsn2_wall_off_ms = wall - mono;
      tsn2_wall_sync_at = mono + 50.0;
    }
    tsn2_poll_wall_ms = mono + tsn2_wall_off_ms;
    tsn2_in_poll = true;
  }
#ifdef __APPLE__
  for (int i = 0; i < n; i++) {
    uint64_t u = (uint64_t)(uintptr_t)ev[i].udata;
    int h = (int)(uint32_t)u; uint32_t gen = (uint32_t)(u >> 32);
    if (h >= tsn2_nw || !tsn2_w[h].live || tsn2_w[h].gen != gen) continue;  // removed (or reused) by an earlier callback
    int r = 0;
    if (ev[i].filter == EVFILT_READ) { r |= TSN2_IO_R; if (ev[i].fflags || ((ev[i].flags & EV_EOF) && ev[i].data == 0)) r |= TSN2_IO_ERR; }
    else if (ev[i].filter == EVFILT_WRITE) { r |= TSN2_IO_W; if ((ev[i].flags & EV_EOF) || ev[i].fflags) r |= TSN2_IO_ERR; }
    if (ev[i].flags & EV_ERROR) r |= TSN2_IO_ERR;
    r &= tsn2_w[h].events | TSN2_IO_ERR;
    if (!r) continue;
    tsn2_actx = tsn2_w[h].actx;
    tsn2_w[h].cb(tsn2_w[h].ud, tsn2_w[h].fd, r);
    tsn2_actx = TSN2_UNDEF;
    tsn2_after_cb();
  }
#else
  for (int i = 0; i < n; i++) {
    int h = (int)(uint32_t)ev[i].data.u64; uint32_t gen = (uint32_t)(ev[i].data.u64 >> 32);
    if (h >= tsn2_nw || !tsn2_w[h].live || tsn2_w[h].gen != gen) continue;  // removed (or reused) by an earlier callback
    uint32_t e = ev[i].events;
    int r = (e & (EPOLLIN | EPOLLRDHUP) ? TSN2_IO_R : 0) | (e & EPOLLOUT ? TSN2_IO_W : 0) | (e & (EPOLLERR | EPOLLHUP) ? TSN2_IO_ERR : 0);
    r &= tsn2_w[h].events | TSN2_IO_ERR;
    if (!r) continue;
    tsn2_actx = tsn2_w[h].actx;
    tsn2_w[h].cb(tsn2_w[h].ud, tsn2_w[h].fd, r);
    tsn2_actx = TSN2_UNDEF;
    tsn2_after_cb();
  }
#endif
  tsn2_in_poll = false;
}

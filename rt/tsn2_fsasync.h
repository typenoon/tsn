// Whole-file I/O for node:fs and node:fs/promises. Workers see only owned
// bytes, descriptors and errno. The event-loop thread owns the GC roots,
// creates the result/error and enters JS in the submitting async context.
#ifndef TSN2_FSASYNC_H
#define TSN2_FSASYNC_H

#ifdef TSN2_EMBED
// An embedded host pumps timers and microtasks only (no descriptor polling).
// Keep the previous host behavior. Zero asks fs.ts to use the sync primitive.
TSN2_FN TsnV __tsn2_fs_async(TsnV file, TsnV flags, TsnV mode, TsnV bytes, TsnV flush, TsnV cb) {
  (void)file; (void)flags; (void)mode; (void)bytes; (void)flush; (void)cb;
  return tsn2_num(0);
}
TSN2_FN TsnV __tsn2_fs_cancel(TsnV id) { (void)id; return TSN2_UNDEF; }
#else

#include <pthread.h>
#include <poll.h>

typedef struct TsnFsJob2 {
  struct TsnFsJob2 *next;
  char *path;
  int flags, mode, fd, error;
  const char *syscall;
  uint8_t *bytes;
  size_t len, cap, pos, size;
  bool writing, flush, started, pipe, cancel;
} TsnFsJob2;

// The job is the first member. Only the main thread may access this suffix.
// prev is a pointer to the incoming link for O(1) removal on completion.
typedef struct TsnFsReq2 {
  TsnFsJob2 job;
  struct TsnFsReq2 *next, **prev;
  TsnV callback, context, path;
  uint64_t id;
  bool text;
} TsnFsReq2;

typedef struct { TsnFsJob2 *head, *tail; } TsnFsQueue2;
typedef struct {
  pthread_mutex_t lock;
  pthread_cond_t available;
  TsnFsQueue2 work, done;
  int wake[2], watch;
  unsigned workers, pending;
  uint64_t serial;
  TsnFsReq2 *requests;
} TsnFsPool2;

// Keep the synchronization objects out of the conservative static root scan.
TSN2_VAR TsnFsPool2 *tsn2_fs_pool;
TSN2_FN void tsn2_fs_trace(void *data) {
  TsnFsPool2 *pool = (TsnFsPool2 *)data;
  for (TsnFsReq2 *r = pool->requests; r; r = r->next) {
    tsn2_visit_v(&r->callback);
    tsn2_visit_v(&r->context);
    tsn2_visit_v(&r->path);
  }
}
TSN2_FN void tsn2_fs_push(TsnFsQueue2 *q, TsnFsJob2 *j) {
  j->next = NULL;
  if (q->tail) q->tail->next = j;
  else q->head = j;
  q->tail = j;
}
TSN2_FN TsnFsJob2 *tsn2_fs_pop(TsnFsQueue2 *q) {
  TsnFsJob2 *j = q->head;
  q->head = j->next;
  if (!q->head) q->tail = NULL;
  return j;
}

// One bounded step. A blocked FIFO rotates to the tail, including when
// more FIFO readers than workers were submitted before any writers. The
// caller's own O_NONBLOCK, in contrast, asks us to report EAGAIN directly.
TSN2_FN bool tsn2_fs_step(TsnFsJob2 *j) {
  if (__atomic_load_n(&j->cancel, __ATOMIC_RELAXED)) return true;
  if (!j->started) {
    if (j->path) {
      // A blocking FIFO open could occupy the entire pool and cannot be
      // cancelled. Only emulate blocking when the caller didn't request NB.
      j->fd = open(j->path, j->flags | O_CLOEXEC | O_NONBLOCK, (mode_t)j->mode);
      if (j->fd < 0) {
        int e = errno;
        if (e == EINTR) return false;
        if (e == ENXIO && !(j->flags & O_NONBLOCK) && (j->flags & O_ACCMODE) == O_WRONLY) {
          struct stat st;
          if (!stat(j->path, &st) && S_ISFIFO(st.st_mode)) {
            struct timespec retry = { 0, 5000000L };
            nanosleep(&retry, NULL);
            return false;
          }
        }
        j->error = e; j->syscall = "open"; return true;
      }
    }
    struct stat st;
    if (fstat(j->fd, &st) < 0) { j->error = errno; j->syscall = "fstat"; return true; }
    // Bound a regular read to the observed size, before allocating any
    // payload. Zero-size procfs entries and pipes still need reads to EOF.
    if (!j->writing && S_ISREG(st.st_mode) && st.st_size > 0) {
      j->size = (size_t)st.st_size;
      if (j->size > INT32_MAX) return true;
    }
    j->pipe = S_ISFIFO(st.st_mode) || S_ISSOCK(st.st_mode);
    if (!j->pipe && !S_ISREG(st.st_mode) && j->path && !(j->flags & O_NONBLOCK)) {
      // Devices may honor nonblocking mode too. Restore blocking transfers
      // for them after the open; never change a descriptor shared with JS.
      int flags = fcntl(j->fd, F_GETFL);
      if (flags < 0 || fcntl(j->fd, F_SETFL, flags & ~O_NONBLOCK) < 0) {
        j->error = errno; j->syscall = "fcntl"; return true;
      }
    }
    j->started = true;
  }

  j->syscall = j->writing ? "write" : "read";
  if (j->pipe && !(j->flags & O_NONBLOCK) && (!j->writing || j->pos < j->len)) {
    if ((j->flags & O_ACCMODE) == (j->writing ? O_RDONLY : O_WRONLY)) {
      j->error = EBADF; return true;
    }
    // An empty FIFO with no writer yet would return EOF from read(). Wait
    // for bytes or HUP (which also covers a writer closing an empty file).
    struct pollfd fd = { j->fd, j->writing ? POLLOUT : POLLIN, 0 };
    int ready = poll(&fd, 1, 5);
    if (!ready || (ready < 0 && errno == EINTR)) return false;
    if (ready < 0) { j->error = errno; return true; }
  }

  ssize_t n;
  if (j->writing) {
    if (j->pos == j->len) return true;
    size_t count = j->len - j->pos;
    // A dup shares O_NONBLOCK with its owner; never change that flag.
    size_t limit = j->pipe && !j->path ? PIPE_BUF : 512 * 1024;
    if (count > limit) count = limit;
    n = write(j->fd, j->bytes + j->pos, count);
    if (n > 0) { j->pos += (size_t)n; return j->pos == j->len; }
    if (!n) { j->error = EIO; return true; }
  } else {
    if (j->len == j->cap) {
      size_t cap = j->cap ? j->cap * 2 : 65536;
      // Unknown sizes need one extra byte to distinguish EOF at the limit.
      size_t limit = j->size ? j->size : (size_t)INT32_MAX + 1;
      if (cap > limit) cap = limit;
      if (cap <= j->cap) { j->error = EFBIG; return true; }
      uint8_t *b = (uint8_t *)realloc(j->bytes, cap);
      if (!b) { j->error = ENOMEM; return true; }
      j->bytes = b; j->cap = cap;
    }
    size_t count = j->cap - j->len;
    if (count > 512 * 1024) count = 512 * 1024;
    n = read(j->fd, j->bytes + j->len, count);
    if (n > 0) {
      j->len += (size_t)n;
      if (j->len > INT32_MAX) { j->size = j->len; return true; }
      return j->len == j->size;
    }
    if (!n) return true;
  }
  if (errno == EINTR || (errno == EAGAIN && j->pipe && j->path && !(j->flags & O_NONBLOCK))) return false;
  j->error = errno;
  return true;
}

TSN2_FN void *tsn2_fs_worker(void *arg) {
  TsnFsPool2 *p = (TsnFsPool2 *)arg;
  pthread_mutex_lock(&p->lock);
  for (;;) {
    while (!p->work.head) pthread_cond_wait(&p->available, &p->lock);
    TsnFsJob2 *j = tsn2_fs_pop(&p->work);
    pthread_mutex_unlock(&p->lock);
    // Finish ordinary files before taking another request. Rotating after
    // every chunk would open every queued file at once, exhausting the fd
    // limit on bursts of even tiny reads. Check cancellation between chunks.
    bool done;
    do { done = tsn2_fs_step(j); } while (!done && j->started && !j->pipe);
    if (done && j->fd >= 0) {
      if (j->flush && !j->error && !__atomic_load_n(&j->cancel, __ATOMIC_RELAXED)) {
        int r;
        do { r = fsync(j->fd); } while (r < 0 && errno == EINTR);
        if (r < 0) { j->error = errno; j->syscall = "fsync"; }
      }
      if (close(j->fd) && !j->error) { j->error = errno; j->syscall = "close"; }
    }
    pthread_mutex_lock(&p->lock);
    if (!done) {
      tsn2_fs_push(&p->work, j);
      continue;
    }
    bool wake = !p->done.head;
    tsn2_fs_push(&p->done, j);
    // One byte exactly while the completion queue is nonempty. The pipe
    // cannot fill. A wake and a drain are both under this lock.
    if (wake) {
      ssize_t n;
      do { n = write(p->wake[1], "!", 1); } while (n < 0 && errno == EINTR);
    }
  }
  return NULL;
}

TSN2_FN void tsn2_fs_unwatch(TsnFsPool2 *p) {
  tsn2_io_unwatch(p->watch);
  close(p->wake[0]); close(p->wake[1]);
}

// Deliver just one job per readiness dispatch: the normal loop processes
// ticks, microtasks and uncaught errors between each pair of callbacks.
TSN2_FN void tsn2_fs_complete(void *data, int fd, int events) {
  (void)events;
  TsnFsPool2 *p = (TsnFsPool2 *)data;
  pthread_mutex_lock(&p->lock);
  TsnFsJob2 *j = tsn2_fs_pop(&p->done);
  if (!p->done.head) {
    char b; ssize_t n;
    do { n = read(fd, &b, 1); } while (n < 0 && errno == EINTR);
  }
  pthread_mutex_unlock(&p->lock);
  if (!--p->pending) tsn2_fs_unwatch(p);
  TsnFsReq2 *r = (TsnFsReq2 *)j;
  tsn2_actx = r->context;
  TsnV args[2] = { TSN2_NULL, TSN2_UNDEF };
  if (!__atomic_load_n(&j->cancel, __ATOMIC_RELAXED)) {
    if (j->error) {
      tsn2_node_throw(j->error, j->syscall, !strcmp(j->syscall, "open") ? r->path : TSN2_UNDEF, TSN2_UNDEF);
    } else if (!j->writing) {
      // A numeric result is reserved for ERR_FS_FILE_TOO_LARGE in fs.ts.
      if (j->size > INT32_MAX) args[1] = tsn2_num((double)j->size);
      else if (r->text) args[1] = tsn2_sv(tsn2_utf8_decode(j->bytes, j->len, false));
      else {
        args[1] = tsn2_abuf_new(NULL, j->len);
        if (j->len && tsn2_is_abuf(args[1])) memcpy(tsn2_abuf(args[1])->p, j->bytes, j->len);
      }
    }
    if (tsn2_pend) args[0] = tsn2_catch();
  }
  TsnV callback = r->callback;
  *r->prev = r->next;
  if (r->next) r->next->prev = r->prev;
  free(j->path); free(j->bytes); free(r);
  tsn2_call(callback, TSN2_UNDEF, 2, args);
}

TSN2_FN int tsn2_fs_start_pool(void) {
  TsnFsPool2 *p = tsn2_fs_pool;
  if (!p) {
    p = (TsnFsPool2 *)calloc(1, sizeof *p);
    if (!p) return ENOMEM;
    int e = pthread_mutex_init(&p->lock, NULL);
    if (e) { free(p); return e; }
    e = pthread_cond_init(&p->available, NULL);
    if (e) { pthread_mutex_destroy(&p->lock); free(p); return e; }
    tsn2_gc_tracer(tsn2_fs_trace, p);
    tsn2_fs_pool = p;
  }
  if (!p->pending) {
    if (tsn2_pipe_cloexec(p->wake)) return errno;
    p->watch = tsn2_io_watch(p->wake[0], TSN2_IO_R, tsn2_fs_complete, p, TSN2_UNDEF);
    if (p->watch < 0) { int e = errno; close(p->wake[0]); close(p->wake[1]); return e; }
    // Per-request contexts live in the traced list, not on the shared pipe.
    tsn2_w[p->watch].actx = TSN2_UNDEF;
  }
  // Grow on demand to at most four process-lifetime workers. Only active
  // jobs keep the loop alive. All user signals are handled by the JS thread.
  if (p->workers < 4 && p->workers <= p->pending) {
    sigset_t all, old;
    sigfillset(&all);
    int e = pthread_sigmask(SIG_BLOCK, &all, &old);
    if (!e) {
      pthread_t thread;
      e = pthread_create(&thread, NULL, tsn2_fs_worker, p);
      pthread_sigmask(SIG_SETMASK, &old, NULL);
      if (!e) { pthread_detach(thread); p->workers++; }
    }
    if (e && !p->workers) { tsn2_fs_unwatch(p); return e; }
  }
  return 0;
}

// A read supplies null (text) or undefined (bytes); writes supply a byte
// view whose contents are copied now. A caller-owned fd is duplicated before
// returning, preserving the shared file offset across close/reuse by JS.
TSN2_FN TsnV __tsn2_fs_async(TsnV file, TsnV flags, TsnV mode, TsnV bytes, TsnV flush, TsnV callback) {
  TsnFsReq2 *r = (TsnFsReq2 *)calloc(1, sizeof *r);
  if (!r) { tsn2_node_throw(ENOMEM, "open", file, TSN2_UNDEF); return TSN2_UNDEF; }
  TsnFsJob2 *j = &r->job;
  j->fd = -1;
  j->flags = tsn2_node_int(flags);
  j->mode = tsn2_node_int(mode);
  j->writing = tsn2_is_bytes(bytes);
  j->flush = j->writing && tsn2_truthy(flush);
  r->text = bytes == TSN2_NULL;
  int e;
  if (tsn2_isnum(file)) {
    int fd = tsn2_node_int(file);
    if (fd == 1 && j->writing) tsn2_flush();
    j->fd = fcntl(fd, F_DUPFD_CLOEXEC, 3);
    if (j->fd < 0) { e = errno; goto failed; }
    j->flags = fcntl(j->fd, F_GETFL);
    if (j->flags < 0) { e = errno; goto failed; }
  } else {
    j->path = tsn2_node_cstr(file);
  }
  if (j->writing) {
    TsnTA2 *t = tsn2_ta(bytes);
    j->len = tsn2_ta_bytes(t);
    if (j->len) {
      j->bytes = (uint8_t *)malloc(j->len);
      if (!j->bytes) { e = ENOMEM; goto failed; }
      memcpy(j->bytes, tsn2_ta_ptr(t), j->len);
    }
  }
  e = tsn2_fs_start_pool();
  if (e) goto failed;
  TsnFsPool2 *p = tsn2_fs_pool;
  r->callback = callback;
  r->context = tsn2_actx;
  r->path = file;
  r->id = ++p->serial;
  r->next = p->requests;
  if (r->next) r->next->prev = &r->next;
  r->prev = &p->requests;
  p->requests = r;
  p->pending++;
  pthread_mutex_lock(&p->lock);
  tsn2_fs_push(&p->work, j);
  pthread_cond_signal(&p->available);
  pthread_mutex_unlock(&p->lock);
  return tsn2_num((double)r->id);
failed:
  if (j->fd >= 0) close(j->fd);
  free(j->bytes); free(j->path); free(r);
  tsn2_node_throw(e, tsn2_isnum(file) ? (tsn2_is_bytes(bytes) ? "write" : "read") : "open", file, TSN2_UNDEF);
  return TSN2_UNDEF;
}

// Cancellation stops further chunks. As in Node, an OS request already
// running can finish; only the JS thread disposes listeners and settles.
TSN2_FN TsnV __tsn2_fs_cancel(TsnV id) {
  uint64_t token = (uint64_t)tsn2_tonum(id);
  if (tsn2_fs_pool) for (TsnFsReq2 *r = tsn2_fs_pool->requests; r; r = r->next) {
    if (r->id == token) { __atomic_store_n(&r->job.cancel, true, __ATOMIC_RELAXED); break; }
  }
  return TSN2_UNDEF;
}
#endif
#endif

// tsn2_tty.h — terminals and the standard streams for lib/node (tty.ts, internal/stdio.ts): Node's TTYWrap
// (uv_tty_get_winsize / uv_tty_set_mode / uv_stream_set_blocking), guessHandleType (uv_guess_handle) and the synchronous
// writes of process.stdout / stderr. Included by tsn2_node.h after tsn2_fdio.h.
//
// Terminal modes as libuv: the first switch away from the normal mode remembers that descriptor's settings; the normal
// mode puts them back. At exit (atexit) and when a signal kills the process with its default action (tsn2_die_flush,
// through tsn2_die_hook) every descriptor still in raw mode gets its settings back and descriptors made blocking get
// their old flags back, as Node's ResetStdio / uv_tty_reset_mode do.
#ifndef TSN2_TTY_H
#define TSN2_TTY_H
#include <poll.h>
#include <termios.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>

// Node's PlatformInit: descriptors 0..2 closed at startup are opened on /dev/null, so the program's own files never get
// them (and process.stdin of a closed descriptor reads /dev/null, as in Node)
#if TSN2_RT_UNIT && !defined(TSN2_EMBED)   // leave the host process descriptors alone
__attribute__((constructor)) TSN2_FN void tsn2_stdio_init(void) {
  for (int fd = 0; fd < 3; fd++) {
    struct stat st;
    if (fstat(fd, &st) == 0 || errno != EBADF) continue;
    if (open("/dev/null", O_RDWR) != fd) break;
  }
}
#endif

// uv_guess_handle: 0 TTY, 1 FILE, 2 PIPE (FIFO or Unix socket), 3 TCP, 4 UDP, 5 UNKNOWN
TSN2_FN TsnV __tsn2_guess_handle(TsnV fdv) {
  int fd = tsn2_node_int(fdv); struct stat s;
  if (fd < 0) return tsn2_num(5);
  if (isatty(fd)) return tsn2_num(0);
  if (fstat(fd, &s) < 0) return tsn2_num(5);
  if (S_ISREG(s.st_mode) || S_ISCHR(s.st_mode)) return tsn2_num(1);
  if (S_ISFIFO(s.st_mode)) return tsn2_num(2);
  if (!S_ISSOCK(s.st_mode)) return tsn2_num(5);
  struct sockaddr_storage ss; socklen_t len = sizeof ss; int type; socklen_t tl = sizeof type;
  if (getsockname(fd, (struct sockaddr *)&ss, &len) < 0 || getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &tl) < 0) return tsn2_num(5);
  if (ss.ss_family == AF_UNIX) return tsn2_num(2);
  if (ss.ss_family == AF_INET || ss.ss_family == AF_INET6) return tsn2_num(type == SOCK_STREAM ? 3 : type == SOCK_DGRAM ? 4 : 5);
  return tsn2_num(5);
}

// uv_tty_get_winsize: [columns, rows], or -errno
TSN2_FN TsnV __tsn2_tty_winsize(TsnV fdv) {
  struct winsize ws; int r;
  do r = ioctl(tsn2_node_int(fdv), TIOCGWINSZ, &ws); while (r < 0 && errno == EINTR);
  if (r < 0) return tsn2_num(-(double)errno);
  TsnV a[2] = { tsn2_num((double)ws.ws_col), tsn2_num((double)ws.ws_row) };
  return tsn2_new_arr(2, a);
}

// descriptors whose terminal settings or blocking flag were changed: what to put back
typedef struct { int fd; bool saved_tio, saved_fl; struct termios tio; int fl; } TsnTtySave2;
TSN2_VAR TsnTtySave2 tsn2_tty_saves[16]; TSN2_VAR int tsn2_tty_nsaves; TSN2_VAR bool tsn2_tty_atexit;
TSN2_FN void tsn2_tty_reset(void) {
  for (int i = 0; i < tsn2_tty_nsaves; i++) {
    TsnTtySave2 *s = &tsn2_tty_saves[i];
    if (s->saved_tio) { int r; do r = tcsetattr(s->fd, TCSANOW, &s->tio); while (r < 0 && errno == EINTR); }
    if (s->saved_fl) fcntl(s->fd, F_SETFL, s->fl);
  }
}
TSN2_FN TsnTtySave2 *tsn2_tty_save(int fd) {
  if (!tsn2_tty_atexit) { tsn2_tty_atexit = true; atexit(tsn2_tty_reset); tsn2_die_hook = tsn2_tty_reset; }
  for (int i = 0; i < tsn2_tty_nsaves; i++) if (tsn2_tty_saves[i].fd == fd) return &tsn2_tty_saves[i];
  if (tsn2_tty_nsaves == 16) return NULL;
  TsnTtySave2 *s = &tsn2_tty_saves[tsn2_tty_nsaves++];
  memset(s, 0, sizeof *s); s->fd = fd;
  return s;
}
// uv_tty_set_mode: mode 0 normal, 1 raw (libuv's UV_TTY_MODE_RAW settings), applied after draining; 0 or -errno
TSN2_FN TsnV __tsn2_tty_set_mode(TsnV fdv, TsnV modev) {
#ifdef TSN2_EMBED
  return tsn2_num(-(double)ENOTSUP);
#endif
  int fd = tsn2_node_int(fdv), mode = tsn2_node_int(modev), r;
  TsnTtySave2 *s = tsn2_tty_save(fd);
  if (!s) return tsn2_num(-(double)ENOMEM);
  if (mode != 0 && !s->saved_tio) {
    do r = tcgetattr(fd, &s->tio); while (r < 0 && errno == EINTR);
    if (r < 0) return tsn2_num(-(double)errno);
    s->saved_tio = true;
  }
  struct termios t;
  if (s->saved_tio) t = s->tio;
  else { do r = tcgetattr(fd, &t); while (r < 0 && errno == EINTR); if (r < 0) return tsn2_num(-(double)errno); }
  if (mode == 1) {
    t.c_iflag &= ~(tcflag_t)(BRKINT | ICRNL | INPCK | ISTRIP | IXON);
    t.c_oflag |= (tcflag_t)ONLCR;
    t.c_cflag |= (tcflag_t)CS8;
    t.c_lflag &= ~(tcflag_t)(ECHO | ICANON | IEXTEN | ISIG);
    t.c_cc[VMIN] = 1; t.c_cc[VTIME] = 0;
  }
  do r = tcsetattr(fd, TCSADRAIN, &t); while (r < 0 && errno == EINTR);
  if (r < 0) return tsn2_num(-(double)errno);
  if (mode == 0) s->saved_tio = false;
  return tsn2_num(0);
}
// uv_stream_set_blocking: clear (on) or set O_NONBLOCK; 0 or -errno. The first change remembers the old flags (exit restores them).
TSN2_FN TsnV __tsn2_set_blocking(TsnV fdv, TsnV on) {
#ifdef TSN2_EMBED
  return tsn2_num(-(double)ENOTSUP);
#endif
  int fd = tsn2_node_int(fdv), fl = fcntl(fd, F_GETFL);
  if (fl < 0) return tsn2_num(-(double)errno);
  int nf = tsn2_truthy(on) ? fl & ~O_NONBLOCK : fl | O_NONBLOCK;
  if (nf == fl) return tsn2_num(0);
  TsnTtySave2 *s = tsn2_tty_save(fd);
  if (s && !s->saved_fl) { s->saved_fl = true; s->fl = fl; }
  return tsn2_num(fcntl(fd, F_SETFL, nf) < 0 ? -(double)errno : 0);
}

// process.stdout / stderr writes (and a terminal's): all of the view's bytes, synchronously, after what console.log /
// console.error buffered (the order of the program's output is kept); a non-blocking descriptor waits with poll.
// 0 or -errno (EPIPE rather than SIGPIPE, as in Node, which ignores SIGPIPE).
TSN2_FN TsnV __tsn2_stdio_write(TsnV fdv, TsnV v) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TsnTA2 *t = tsn2_ta(v); const uint8_t *p = tsn2_ta_ptr(t); size_t len = tsn2_ta_bytes(t), done = 0;
  int f = tsn2_node_int(fdv);
  tsn2_flush(); fflush(stderr);
  struct sigaction ign = { 0 }, oldpipe; ign.sa_handler = SIG_IGN; sigaction(SIGPIPE, &ign, &oldpipe);
  int err = 0;
  while (done < len) {
    ssize_t n = write(f, p + done, len - done);
    if (n >= 0) { done += (size_t)n; continue; }
    if (errno == EINTR) continue;
    if (errno == EAGAIN) { struct pollfd q = { .fd = f, .events = POLLOUT }; poll(&q, 1, -1); continue; }
    err = errno; break;
  }
  sigaction(SIGPIPE, &oldpipe, NULL);
  return tsn2_num(-(double)err);
}
#endif

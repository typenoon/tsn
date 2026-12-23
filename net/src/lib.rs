//! tsn's network layer: the native half of fetch. Built as the static library libtsn_net.a; the C-side interface is in rt/tsn_net.h.
//!
//! Division of labor:
//! - Here (a background thread, tokio's runtime): establish connections, TLS, send requests, follow redirects, decompress, and read the response body chunk by chunk.
//! - The C side (the main thread, tsn's event loop): Promises, callbacks, TypeScript objects. None of those are touched here; we only know the request id.
//!
//! There is only one path between the two sides: here, events (response head arrived / a chunk of data / end / error) are put into a locked queue, and then an eventfd is written to;
//! when the main thread's event loop has nothing else to do it waits on that fd, and upon waking drains the events one by one with tsn_net_poll. So callbacks back into TypeScript
//! always run on the main thread.
//!
//! C interface (all prefixed with tsn_net_):
//!   tsn_net_fd()            starts the background thread on first call; returns the eventfd
//!   tsn_net_start(req)      starts a request, returning its id (starting at 1)
//!   tsn_net_poll(ev)        takes one event; returns 0 if there are none. The data returned must be freed with tsn_net_free
//!   tsn_net_consumed(id, n) the upper layer has consumed n bytes of the response body (when the backlog is too large this side stops reading and waits for this notification)
//!   tsn_net_cancel(id)      aborts a request: there will be no more events for it
//!   tsn_net_url(...)        parses an address per the WHATWG URL standard (used for fetch's argument checking)
//!   tsn_net_idna(...)       converts a domain between Unicode and ASCII without starting a network thread
//!
//! Behavior follows Node's fetch (undici): default request headers, redirect rules (at most 20, POST on 301/302 and 303 become GET,
//! authorization is dropped on cross-origin), content-encoding decompression (gzip / deflate / br, response headers kept as-is), and on error the cause's
//! name, text, and code.
extern crate libsqlite3_sys;   // (nothing here calls it: the C side does)
mod connect;
mod decode;
mod tls;
mod x509;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{HeaderName, HeaderValue};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use url::Url;

/// What is handed to the upper layer on error: the message of the TypeError thrown by fetch, and its cause (name, text, code).
/// An empty cause_name means there is no cause.
#[derive(Debug, Clone)]
pub struct NetErr {
    pub message: &'static str,
    pub cause_name: &'static str,
    pub cause_message: String,
    pub cause_code: String,
}
impl NetErr {
    /// TypeError: fetch failed, with an ordinary Error as the cause.
    pub fn failed(cause_message: impl Into<String>, code: impl Into<String>) -> Self {
        NetErr { message: "fetch failed", cause_name: "Error", cause_message: cause_message.into(), cause_code: code.into() }
    }
    /// The connection was closed by the peer: undici's SocketError.
    pub fn socket(message: &'static str) -> Self {
        NetErr { message, cause_name: "SocketError", cause_message: "other side closed".into(), cause_code: "UND_ERR_SOCKET".into() }
    }
}
impl std::fmt::Display for NetErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.message, self.cause_message)
    }
}
impl std::error::Error for NetErr {}

/// Event kinds (consistent with rt/tsn_net.h).
const EV_HEAD: i32 = 1;
const EV_CHUNK: i32 = 2;
const EV_END: i32 = 3;
const EV_ERROR: i32 = 4;

/// One event handed to C.
/// - HEAD: status is the status code, redirected is whether redirects were followed, data is several lines (separated by \n): the status text, the final URL,
///   then two lines per response header (name, value). The bytes in values are converted from Latin-1 to UTF-8.
/// - CHUNK: data is one chunk of the response body (already decompressed).
/// - END: no data.
/// - ERROR: data is four lines: message, cause name, cause message, cause code.
#[repr(C)]
pub struct TsnNetEvent {
    pub id: u64,
    pub kind: i32,
    pub status: i32,
    pub redirected: i32,
    pub data: *mut u8,
    pub len: usize,
}

struct Event {
    id: u64,
    kind: i32,
    status: i32,
    redirected: bool,
    data: Vec<u8>,
}

/// A request passed in from C. Strings are UTF-8 and not null-terminated. headers is several lines: name \n value \n.
#[repr(C)]
pub struct TsnNetRequest {
    pub method: *const u8,
    pub method_len: usize,
    pub url: *const u8,
    pub url_len: usize,
    pub headers: *const u8,
    pub headers_len: usize,
    pub body: *const u8,
    pub body_len: usize,
    pub has_body: i32,
    /// 0 = follow redirects, 1 = treat a redirect as an error, 2 = don't follow, hand the 3xx response out as-is
    pub redirect: i32,
}

struct Req {
    method: String,
    url: String,
    headers: Vec<(String, Vec<u8>)>,
    body: Option<Bytes>,
    redirect: i32,
}

/// Response body backlog: the number of bytes read but not yet consumed by the upper layer. When too large, the reading side stops and waits.
struct Flow {
    buffered: AtomicUsize,
    notify: tokio::sync::Notify,
}
const HIGH_WATER: usize = 8 << 20;
const HEADERS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
const BODY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

struct Net {
    rt: tokio::runtime::Runtime,
    client: Client<connect::Connector, Full<Bytes>>,
    fd: i32,
    #[cfg(not(target_os = "linux"))]
    wake_fd: i32,
    events: Mutex<VecDeque<Event>>,
    tasks: Mutex<HashMap<u64, (tokio::task::AbortHandle, Arc<Flow>)>>,
    next_id: AtomicU64,
}

static NET: OnceLock<Net> = OnceLock::new();

fn net() -> &'static Net {
    NET.get_or_init(|| {
        // One worker thread is enough: requests are concurrent (all waiting on the network), not parallel. DNS resolution happens on tokio's blocking thread pool.
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("tsn-net").enable_all().build().expect("tsn: 起不了网络线程");
        let client = Client::builder(TokioExecutor::new()).pool_idle_timeout(std::time::Duration::from_secs(4)).build(connect::Connector::new());
        #[cfg(target_os = "linux")]
        {
            let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
            Net { rt, client, fd, events: Mutex::new(VecDeque::new()), tasks: Mutex::new(HashMap::new()), next_id: AtomicU64::new(1) }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut fds = [-1i32; 2];
            unsafe {
                if libc::pipe(fds.as_mut_ptr()) == 0 {
                    for &f in &fds {
                        libc::fcntl(f, libc::F_SETFL, libc::O_NONBLOCK);
                        libc::fcntl(f, libc::F_SETFD, libc::FD_CLOEXEC);
                    }
                }
            }
            Net { rt, client, fd: fds[0], wake_fd: fds[1], events: Mutex::new(VecDeque::new()), tasks: Mutex::new(HashMap::new()), next_id: AtomicU64::new(1) }
        }
    })
}

impl Net {
    fn push(&self, ev: Event) {
        self.events.lock().unwrap().push_back(ev);
        #[cfg(target_os = "linux")]
        {
            let one: u64 = 1;
            unsafe { libc::write(self.fd, &one as *const u64 as *const libc::c_void, 8) };
        }
        #[cfg(not(target_os = "linux"))]
        {
            let one: u8 = 1;
            unsafe { libc::write(self.wake_fd, &one as *const u8 as *const libc::c_void, 1) };
        }
    }
    fn push_error(&self, id: u64, e: &NetErr) {
        let data = format!("{}\n{}\n{}\n{}", e.message, e.cause_name, e.cause_message.replace('\n', " "), e.cause_code);
        self.push(Event { id, kind: EV_ERROR, status: 0, redirected: false, data: data.into_bytes() });
    }
}

unsafe fn bytes_of<'a>(p: *const u8, n: usize) -> &'a [u8] {
    if p.is_null() || n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(p, n) } }
}

/// Convert bytes to a string via Latin-1 (response header values, status text: what JavaScript sees is one character per byte).
fn latin1_to_string(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}
/// The reverse: one byte per character in a request header value (the upper layer guarantees they don't exceed U+00FF).
fn string_to_latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }).collect()
}

#[unsafe(no_mangle)]
pub extern "C" fn tsn_net_fd() -> i32 {
    net().fd
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tsn_net_start(r: *const TsnNetRequest) -> u64 {
    let r = unsafe { &*r };
    let text = |p, n| String::from_utf8_lossy(unsafe { bytes_of(p, n) }).into_owned();
    let mut headers = Vec::new();
    let raw = text(r.headers, r.headers_len);
    let mut lines = raw.split('\n');
    while let (Some(name), Some(value)) = (lines.next(), lines.next()) {
        headers.push((name.to_ascii_lowercase(), string_to_latin1(value)));
    }
    let req = Req {
        method: text(r.method, r.method_len),
        url: text(r.url, r.url_len),
        headers,
        body: (r.has_body != 0).then(|| Bytes::copy_from_slice(unsafe { bytes_of(r.body, r.body_len) })),
        redirect: r.redirect,
    };
    let net = net();
    let id = net.next_id.fetch_add(1, Ordering::Relaxed);
    let flow = Arc::new(Flow { buffered: AtomicUsize::new(0), notify: tokio::sync::Notify::new() });
    let flow2 = Arc::clone(&flow);
    // Grab the table entry before spawning the task: when the task ends it removes itself from the table
    let mut tasks = net.tasks.lock().unwrap();
    let handle = net.rt.spawn(async move {
        if let Err(e) = fetch(net, id, req, &flow2).await {
            net.push_error(id, &e);
        }
        net.tasks.lock().unwrap().remove(&id);
    });
    tasks.insert(id, (handle.abort_handle(), flow));
    id
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tsn_net_poll(out: *mut TsnNetEvent) -> i32 {
    let Some(net) = NET.get() else { return 0 };
    let Some(ev) = net.events.lock().unwrap().pop_front() else { return 0 };
    let len = ev.data.len();
    let data = if len == 0 { std::ptr::null_mut() } else { Box::into_raw(ev.data.into_boxed_slice()) as *mut u8 };
    unsafe { *out = TsnNetEvent { id: ev.id, kind: ev.kind, status: ev.status, redirected: ev.redirected as i32, data, len } };
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tsn_net_free(data: *mut u8, len: usize) {
    if !data.is_null() && len != 0 {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(data, len)) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tsn_net_consumed(id: u64, n: usize) {
    let Some(net) = NET.get() else { return };
    if let Some((_, flow)) = net.tasks.lock().unwrap().get(&id) {
        let _ = flow.buffered.try_update(Ordering::SeqCst, Ordering::SeqCst, |b| Some(b.saturating_sub(n)));
        flow.notify.notify_one();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tsn_net_cancel(id: u64) {
    let Some(net) = NET.get() else { return };
    if let Some((handle, _)) = net.tasks.lock().unwrap().remove(&id) {
        handle.abort();
    }
}

/// Parse an address (relative addresses won't work: fetch has no base). Returns 1 on success; out holds three lines: the canonicalized address, the scheme (without the colon),
/// and whether the address has a username or password ("1" / "0"); free it with tsn_net_free when done. Returns 0 if it can't be parsed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tsn_net_url(s: *const u8, n: usize, out: *mut *mut u8, out_len: *mut usize) -> i32 {
    let Ok(text) = std::str::from_utf8(unsafe { bytes_of(s, n) }) else { return 0 };
    let Ok(u) = Url::parse(text) else { return 0 };
    let creds = !u.username().is_empty() || u.password().is_some();
    let packed = format!("{}\n{}\n{}", u.as_str(), u.scheme(), if creds { "1" } else { "0" }).into_bytes();
    unsafe {
        *out_len = packed.len();
        *out = Box::into_raw(packed.into_boxed_slice()) as *mut u8;
    }
    1
}

// Node checks each label independently. Applying UTS #46 to the entire domain would
// incorrectly reject e.g. "123.אב" by applying the bidirectional rules to the first label.
// Split on the three other separators that UTS #46 maps to a dot as well.
fn convert_domain(host: &str, unicode: bool) -> Option<String> {
    let mut result = String::with_capacity(host.len());
    for (i, label) in host.split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}']).enumerate() {
        if i != 0 {
            result.push('.');
        }
        if !unicode {
            result.push_str(&idna::domain_to_ascii(label).ok()?);
            continue;
        }
        // Node accepts all-ASCII hosts with malformed xn-- labels. Keep those labels for display.
        if label.starts_with("xn--") {
            let (decoded, status) = idna::domain_to_unicode(label);
            if status.is_ok() && !decoded.is_ascii() {
                result.push_str(&decoded);
                continue;
            }
        }
        result.push_str(label);
    }
    Some(result)
}

/// UTS #46, using the same tables as url::Url. The caller handles percent escapes, forbidden host
/// characters and IP addresses. Returns null on invalid or empty input. Free the result with tsn_net_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tsn_net_idna(s: *const u8, n: usize, unicode: i32, out_len: *mut usize) -> *mut u8 {
    let Ok(host) = std::str::from_utf8(unsafe { bytes_of(s, n) }) else { return std::ptr::null_mut() };
    let Some(result) = convert_domain(host, unicode != 0) else { return std::ptr::null_mut() };
    if result.is_empty() {
        return std::ptr::null_mut();
    }
    unsafe { *out_len = result.len() };
    Box::into_raw(result.into_bytes().into_boxed_slice()) as *mut u8
}

/// Ports the fetch standard forbids connecting to (ports commonly used by other protocols).
const BAD_PORTS: &[u16] = &[
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512, 513, 514, 515, 526,
    530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
];

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme() && a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default()
}

/// One fetch: send the request, follow redirects, and turn the response head and body into events.
async fn fetch(net: &'static Net, id: u64, req: Req, flow: &Flow) -> Result<(), NetErr> {
    let mut url = Url::parse(&req.url).map_err(|_| NetErr::failed("invalid url", ""))?;
    let mut method = req.method;
    let mut headers = req.headers;
    let mut body = req.body;
    let mut redirects = 0;
    loop {
        if !matches!(url.scheme(), "http" | "https") {
            // Wording follows undici: the first hop is split into several by scheme, redirected ones use a single one
            let why = match (redirects, url.scheme()) {
                (0, "file") => "not implemented... yet...",
                (0, "about") => "about scheme is not supported",
                (0, _) => "unknown scheme",
                _ => "URL scheme must be a HTTP(S) scheme",
            };
            return Err(NetErr::failed(why, ""));
        }
        if url.port().is_some_and(|p| BAD_PORTS.contains(&p)) {
            return Err(NetErr::failed("bad port", ""));
        }
        let mut target = url.clone();
        target.set_fragment(None);
        let mut b = hyper::Request::builder().method(method.as_str()).uri(target.as_str());
        let has = |name: &str| headers.iter().any(|(n, _)| n == name);
        // Request headers undici fills in itself: only added when the user didn't provide them
        let mut defaults: Vec<(&str, String)> = Vec::new();
        defaults.push(("connection", "keep-alive".into()));
        if let Some(body) = &body {
            defaults.push(("content-length", body.len().to_string()));
        } else if matches!(method.as_str(), "POST" | "PUT") {
            defaults.push(("content-length", "0".into()));
        }
        defaults.push(("accept", "*/*".into()));
        defaults.push(("accept-language", "*".into()));
        defaults.push(("sec-fetch-mode", "cors".into()));
        defaults.push(("user-agent", "node".into()));
        defaults.push(("accept-encoding", if url.scheme() == "https" { "br, gzip, deflate" } else { "gzip, deflate" }.into()));
        for (name, value) in &headers {
            if name == "content-length" || name == "connection" {
                continue; // these two are decided by this layer
            }
            let n = HeaderName::from_bytes(name.as_bytes()).map_err(|_| NetErr::failed("invalid header name", ""))?;
            let v = HeaderValue::from_bytes(value).map_err(|_| NetErr::failed("invalid header value", ""))?;
            b = b.header(n, v);
        }
        for (name, value) in defaults {
            if !has(name) || name == "content-length" || name == "connection" {
                b = b.header(name, value);
            }
        }
        let request = b.body(Full::new(body.clone().unwrap_or_default())).map_err(|e| NetErr::failed(e.to_string(), ""))?;
        // Wait at most 5 minutes for the response head (undici's default); timing out is an error
        let resp = match tokio::time::timeout(HEADERS_TIMEOUT, net.client.request(request)).await {
            Ok(r) => r.map_err(|e| connect::explain(&e))?,
            Err(_) => return Err(NetErr { message: "fetch failed", cause_name: "HeadersTimeoutError", cause_message: "Headers Timeout Error".into(), cause_code: "UND_ERR_HEADERS_TIMEOUT".into() }),
        };
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) && req.redirect != 2 {
            if req.redirect == 1 {
                return Err(NetErr::failed("unexpected redirect", ""));
            }
            if let Some(loc) = resp.headers().get(hyper::header::LOCATION) {
                let loc = latin1_to_string(loc.as_bytes());
                let mut next = url.join(&loc).map_err(|_| NetErr::failed("invalid location", ""))?;
                if next.fragment().is_none() {
                    next.set_fragment(url.fragment());
                }
                if !matches!(next.scheme(), "http" | "https") {
                    return Err(NetErr::failed("URL scheme must be a HTTP(S) scheme", ""));
                }
                if redirects == 20 {
                    return Err(NetErr::failed("redirect count exceeded", ""));
                }
                redirects += 1;
                if (matches!(status, 301 | 302) && method == "POST") || (status == 303 && method != "GET" && method != "HEAD") {
                    method = "GET".into();
                    body = None;
                    headers.retain(|(n, _)| !matches!(n.as_str(), "content-encoding" | "content-language" | "content-location" | "content-type"));
                }
                if !same_origin(&url, &next) {
                    headers.retain(|(n, _)| !matches!(n.as_str(), "authorization" | "proxy-authorization" | "cookie" | "host"));
                }
                url = next;
                // The body of this 3xx response isn't wanted: read it away (the connection can still be reused if it's small), and just drop it if it's too large
                let mut old = resp.into_body();
                let mut seen = 0usize;
                while let Some(Ok(frame)) = old.frame().await {
                    seen += frame.data_ref().map(|d| d.len()).unwrap_or(0);
                    if seen > 1 << 20 {
                        break;
                    }
                }
                continue;
            }
        }

        // Response head
        let reason = match resp.extensions().get::<hyper::ext::ReasonPhrase>() {
            Some(r) => latin1_to_string(r.as_bytes()),
            None => resp.status().canonical_reason().unwrap_or("").to_string(),
        };
        let mut head = format!("{reason}\n{}", target.as_str());
        for (name, value) in resp.headers() {
            head.push('\n');
            head.push_str(name.as_str());
            head.push('\n');
            head.push_str(&latin1_to_string(value.as_bytes()).replace('\n', " "));
        }
        // Whether to decompress: HEAD requests and status codes with no body don't
        let null_body = method == "HEAD" || matches!(status, 101 | 103 | 204 | 205 | 304);
        let mut decoder = if null_body { decode::Chain::none() } else { decode::Chain::for_headers(resp.headers()).map_err(|m| NetErr { message: "fetch failed", cause_name: "Error", cause_message: m, cause_code: String::new() })? };
        net.push(Event { id, kind: EV_HEAD, status: status as i32, redirected: redirects > 0, data: head.into_bytes() });

        // Response body
        let mut incoming = resp.into_body();
        loop {
            // Wait at most 5 minutes between two chunks of data (also undici's default)
            let next = match tokio::time::timeout(BODY_TIMEOUT, incoming.frame()).await {
                Ok(f) => f,
                Err(_) => return Err(NetErr { message: "terminated", cause_name: "BodyTimeoutError", cause_message: "Body Timeout Error".into(), cause_code: "UND_ERR_BODY_TIMEOUT".into() }),
            };
            match next {
                None => break,
                Some(Ok(frame)) => {
                    let Ok(data) = frame.into_data() else { continue };
                    let out = decoder.feed(&data).map_err(|m| NetErr { message: "terminated", cause_name: "Error", cause_message: m, cause_code: "Z_DATA_ERROR".into() })?;
                    if !out.is_empty() {
                        let n = out.len();
                        net.push(Event { id, kind: EV_CHUNK, status: 0, redirected: false, data: out });
                        if flow.buffered.fetch_add(n, Ordering::SeqCst) + n > HIGH_WATER {
                            while flow.buffered.load(Ordering::SeqCst) > HIGH_WATER {
                                flow.notify.notified().await;
                            }
                        }
                    }
                }
                Some(Err(e)) => return Err(connect::explain_body(&e)),
            }
        }
        let rest = decoder.finish();
        if !rest.is_empty() {
            net.push(Event { id, kind: EV_CHUNK, status: 0, redirected: false, data: rest });
        }
        net.push(Event { id, kind: EV_END, status: 0, redirected: false, data: Vec::new() });
        return Ok(());
    }
}

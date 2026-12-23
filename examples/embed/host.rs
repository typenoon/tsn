// A dependency-free Rust host. The ABI declarations mirror libframe.h.
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};

const WIDTH: usize = 160;
const HEIGHT: usize = 96;
const SURFACE: u32 = 1;

#[repr(C)]
struct Host {
    userdata: *mut c_void,
    draw_sprite: unsafe extern "C" fn(*mut c_void, u32, *const f32, usize, u8) -> c_int,
}

extern "C" {
    fn tsn_embed_init(host: *const Host) -> c_int;
    fn tsn_export_frame(surface: u32, w: u8, a: u8, s: u8, d: u8) -> c_int;
    fn tsn_embed_step(pending: *mut c_int) -> c_int;
    fn tsn_embed_close() -> c_int;
    fn tsn_embed_last_error() -> *const c_char;
}

struct Canvas {
    rgb: Vec<u8>,
    center: (usize, usize),
    moved: bool,
    frames: usize,
}

impl Canvas {
    fn draw(&mut self, cx: usize, cy: usize, moved: bool) {
        let accent = if moved { [47, 225, 199] } else { [255, 171, 69] };
        for (i, pixel) in self.rgb.chunks_exact_mut(3).enumerate() {
            let (x, y) = (i % WIDTH, i / WIDTH);
            let color = match x.abs_diff(cx) + y.abs_diff(cy) {
                0..=2 => [246, 254, 255],
                3..=6 => accent,
                _ if x % 16 == 0 || y % 16 == 0 => [29, 52, 77],
                _ => [13, 27, 47],
            };
            pixel.copy_from_slice(&color);
        }
        self.center = (cx, cy);
        self.moved = moved;
        self.frames += 1;
    }
}

// The runtime lends xy only for this callback. Copy the two coordinates and
// report any failure to TypeScript without unwinding through the C boundary.
unsafe extern "C" fn draw_sprite(
    userdata: *mut c_void,
    surface: u32,
    xy: *const f32,
    count: usize,
    moved: u8,
) -> c_int {
    if userdata.is_null() || surface != SURFACE || xy.is_null() || count != 2 || moved > 1 {
        return 1;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let (x, y) = unsafe { (*xy, *xy.add(1)) };
        if !(0.0..WIDTH as f32).contains(&x) || !(0.0..HEIGHT as f32).contains(&y) {
            return 1;
        }
        // Only the host thread calls this function. The canvas lives until
        // close and the host holds no reference to it while calling TS.
        let canvas = unsafe { &mut *userdata.cast::<Canvas>() };
        canvas.draw(x as usize, y as usize, moved == 1);
        0
    }))
    .unwrap_or(1)
}

fn check(status: c_int) -> Result<(), String> {
    if status == 0 {
        return Ok(());
    }
    let message = unsafe { CStr::from_ptr(tsn_embed_last_error()) }.to_string_lossy();
    Err(format!("tsn status {status}: {message}"))
}

fn run(keys: &[u8]) -> Result<Canvas, String> {
    let mut canvas = Canvas {
        rgb: vec![0; WIDTH * HEIGHT * 3],
        center: (0, 0),
        moved: false,
        frames: 0,
    };
    let ptr = std::ptr::addr_of_mut!(canvas);
    let host = Host {
        userdata: ptr.cast(),
        draw_sprite,
    };
    check(unsafe { tsn_embed_init(&host) })?;
    // Rust drives one frame per key. A game could poll its input device here.
    let result = keys.iter().enumerate().try_for_each(|(i, &key)| {
        let [w, a, s, d] = (*b"WASD").map(|k| u8::from(k == key));
        check(unsafe { tsn_export_frame(SURFACE, w, a, s, d) })?;
        let mut pending = 0;
        check(unsafe { tsn_embed_step(&mut pending) })?;
        if unsafe { (*ptr).frames } != i + 1 || pending != 0 {
            return Err("expected one synchronous draw per frame".to_owned());
        }
        Ok(())
    });
    let closed = check(unsafe { tsn_embed_close() });
    result?;
    closed?;
    Ok(canvas)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let keys = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "DDWWDAS".to_owned())
        .to_ascii_uppercase();
    if keys.is_empty() || !keys.bytes().all(|k| b"WASD".contains(&k)) {
        return Err("provide a nonempty string of WASD keys".into());
    }
    let canvas = run(keys.as_bytes())?;
    let mut out = File::create("frame.ppm")?;
    write!(out, "P6\n{WIDTH} {HEIGHT}\n255\n")?;
    out.write_all(&canvas.rgb)?;
    println!(
        "frame.ppm: {WIDTH}x{HEIGHT}, {} frames, center={:?}, moved={}",
        canvas.frames, canvas.center, canvas.moved
    );
    Ok(())
}

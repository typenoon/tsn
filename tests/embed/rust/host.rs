mod ffi {
    include!(env!("TSN_BINDINGS"));
}

use ffi::*;
use std::ffi::{CStr, c_int, c_void};
use std::ptr::null;

const LABEL: &str = "水\0🌿";

unsafe extern "C" fn emit(
    userdata: *mut c_void,
    label: *const u8,
    bytes: usize,
    xy: *const f32,
    count: usize,
    id: u32,
    active: u8,
    out: *mut f64,
) -> c_int {
    if userdata.is_null() || label.is_null() || xy.is_null() || out.is_null()
        || bytes != LABEL.len() || count != 2 || id != u32::MAX || active != 1
    {
        return 1;
    }
    unsafe {
        if std::slice::from_raw_parts(label, bytes) != LABEL.as_bytes()
            || std::slice::from_raw_parts(xy, count) != [0.5, -2.0]
        {
            return 1;
        }
        *out = count as f64;
    }
    0
}

unsafe extern "C" fn tick(userdata: *mut c_void) -> c_int {
    if userdata.is_null() {
        return 1;
    }
    unsafe { *userdata.cast::<u32>() = 42 };
    0
}

fn main() {
    let mut ticks = 0u32;
    let host = tsn_host {
        userdata: std::ptr::addr_of_mut!(ticks).cast(),
        host_emitPoints: Some(emit),
        host_recordTick: Some(tick),
    };
    unsafe {
        assert_eq!(tsn_embed_init(&tsn_host::default()), TSN_ERR_ARGUMENT);
        assert_eq!(tsn_embed_init(&host), TSN_OK);
        let mut handle = 0;
        assert_eq!(tsn_export_asHandle(-1.0, &mut handle), TSN_ERR_RESULT);
        assert_eq!(tsn_export_asHandle(9.0, &mut handle), TSN_OK);
        assert_eq!(handle, 9);
        let mut total = -1.0;
        assert_eq!(tsn_export_lengths(
            null::<u8>(), 0, null::<u8>(), 0, null::<i8>(), 0,
            null::<u16>(), 0, null::<i16>(), 0, null::<u32>(), 0,
            null::<i32>(), 0, null::<f64>(), 0, &mut total,
        ), TSN_OK);
        assert_eq!(total, 0.0);

        let xy = [99.0f32, 0.5, -2.0, 98.0];
        let mut ok = 0;
        let draw = |active, out| tsn_export_tryDraw(
            LABEL.as_ptr(), LABEL.len(), xy.as_ptr(), xy.len(), u32::MAX, active, out,
        );
        assert_eq!(draw(0, &mut ok), TSN_ERR_EXCEPTION);
        assert!(!CStr::from_ptr(tsn_embed_last_error()).to_bytes().is_empty());
        assert_eq!(ticks, 0);
        assert_eq!(draw(1, &mut ok), TSN_OK);
        assert_eq!((ok, ticks), (1, 42));
        let mut pending = -1;
        assert_eq!(tsn_embed_step(&mut pending), TSN_OK);
        assert_eq!(pending, 0);
        assert_eq!(tsn_embed_close(), TSN_OK);
        assert_eq!(tsn_export_resetFrame(), TSN_ERR_STATE);
    }
}

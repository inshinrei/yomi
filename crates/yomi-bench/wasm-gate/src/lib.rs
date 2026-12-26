fn fill(bytes: usize, retain: bool) {
    let mut buf = Vec::new();
    let mut left = bytes;
    let mut value = 0u8;
    while left > 0 {
        buf.push(value);
        value = value.wrapping_add(1);
        left -= 1;
    }
    if retain {
        std::mem::forget(buf);
    } else {
        std::hint::black_box(buf.len());
    }
}

fn steady() {
    fill(64, cfg!(feature = "leak"));
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn warmup() {
    fill(65_536, true);
    steady();
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn soak(events: u32, scrolls: u32) {
    let mut left = u64::from(events) + u64::from(scrolls);
    while left > 0 {
        steady();
        left -= 1;
    }
}

//! Python buffers shared with native code: array.array, bytearray and memoryview are
//! borrowed, not copied; lists, tuples and other sequences are still copied.

pub fn scale_all(xs: &mut [f64], k: f64) {
    for x in xs.iter_mut() {
        *x *= k;
    }
}

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

pub fn sum_i32(xs: &[i32]) -> i64 {
    xs.iter().map(|x| *x as i64).sum()
}

pub fn sum_f32(xs: &[f32]) -> f64 {
    xs.iter().map(|x| *x as f64).sum()
}

pub fn inc_u8(xs: &mut [u8]) {
    for x in xs.iter_mut() {
        *x = x.wrapping_add(1);
    }
}

pub fn checksum(data: &[u8]) -> u32 {
    data.iter().map(|b| *b as u32).sum()
}

pub fn doubled(xs: Vec<i64>) -> Vec<i64> {
    xs.into_iter().map(|x| x * 2).collect()
}

pub fn fill(xs: &mut Vec<f64>, v: f64) {
    for x in xs.iter_mut() {
        *x = v;
    }
}

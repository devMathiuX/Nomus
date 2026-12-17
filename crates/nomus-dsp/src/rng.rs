/// A tiny xorshift32 white-noise generator (deterministic, allocation-free).
#[derive(Debug, Clone, Copy)]
pub struct Noise(u32);

impl Default for Noise {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}

impl Noise {
    /// Creates a generator from a non-zero seed (zero is replaced).
    pub fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x9E37_79B9 } else { seed })
    }

    /// Next sample in `-1.0..1.0`.
    #[inline]
    pub fn sample(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x.cast_signed() as f32) * (1.0 / 2_147_483_648.0)
    }
}

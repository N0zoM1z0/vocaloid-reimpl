//! Clean-room radix-2 FFT / IFFT, zero-phase Hann analysis, and cepstral minimum-phase helpers.
//!
//! Replaces `DSE3_DFT.dll` (Intel MKL DFTI) with zero external dependencies while supporting
//! exact 1024-pt zero-phase analysis, 512-pt 50%-overlap IFFT OLA, and Hilbert/cepstral
//! minimum-phase harmonic phase reconstruction.

use std::f64::consts::{LN_10, PI, TAU};

#[derive(Debug, Clone, Copy, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    #[inline]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    #[inline]
    pub fn from_polar(mag: f64, phase: f64) -> Self {
        let (s, c) = phase.sin_cos();
        Self {
            re: mag * c,
            im: mag * s,
        }
    }

    #[inline]
    pub fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    #[inline]
    pub fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    #[inline]
    pub fn norm(self) -> f64 {
        self.norm_sq().sqrt()
    }

    #[inline]
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }

    #[inline]
    pub fn c_add(self, rhs: Self) -> Self {
        Self {
            re: self.re + rhs.re,
            im: self.im + rhs.im,
        }
    }

    #[inline]
    pub fn c_sub(self, rhs: Self) -> Self {
        Self {
            re: self.re - rhs.re,
            im: self.im - rhs.im,
        }
    }

    #[inline]
    pub fn c_mul(self, rhs: Self) -> Self {
        Self {
            re: self.re * rhs.re - self.im * rhs.im,
            im: self.re * rhs.im + self.im * rhs.re,
        }
    }

    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self {
            re: self.re * s,
            im: self.im * s,
        }
    }
}

/// Iterative in-place radix-2 Cooley-Tukey FFT (`inverse = false`) or IFFT (`inverse = true`).
///
/// `buf.len()` must be a power of two.
pub fn fft_in_place(buf: &mut [Complex], inverse: bool) {
    let n = buf.len();
    debug_assert!(n.is_power_of_two());
    if n <= 1 {
        return;
    }

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }

    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = sign * TAU / (len as f64);
        let wlen = Complex::new(angle.cos(), angle.sin());
        let mut i = 0usize;
        while i < n {
            let mut w = Complex::new(1.0, 0.0);
            for k in 0..half {
                let u = buf[i + k];
                let v = buf[i + k + half].c_mul(w);
                buf[i + k] = u.c_add(v);
                buf[i + k + half] = u.c_sub(v);
                w = w.c_mul(wlen);
            }
            i += len;
        }
        len <<= 1;
    }

    if inverse {
        let inv_n = 1.0 / (n as f64);
        for c in buf.iter_mut() {
            c.re *= inv_n;
            c.im *= inv_n;
        }
    }
}

/// Zero-phase 512-sample Hann-windowed 1024-pt FFT centered at `center_sample` in `pcm`.
///
/// Places `t = 0..+255` at indices `0..256` and `t = -256..-1` at indices `768..1024`
/// so bin phases are referenced directly to `t = 0` (frame center).
pub fn analyze_snd_frame_1024(
    pcm: &[f32],
    center_sample: usize,
    hann_512: &[f64; 512],
    out_fft: &mut [Complex; 1024],
) {
    out_fft.fill(Complex::ZERO);
    let center = center_sample as isize;
    let len = pcm.len() as isize;
    for (i, &w) in hann_512.iter().enumerate() {
        let idx = center - 256 + (i as isize);
        let sample = if idx >= 0 && idx < len {
            f64::from(pcm[idx as usize])
        } else {
            0.0
        };
        let dst = if i >= 256 { i - 256 } else { 1024 - 256 + i };
        out_fft[dst].re = sample * w;
    }
    fft_in_place(out_fft, false);
}

/// Inverse real 512-pt FFT of a zero-phase half-spectrum `[0..=256]`, unshifted into
/// `out_time[0..512]` where `out_time[0..256]` is `t = -256..-1` and `out_time[256..512]`
/// is `t = 0..+255` (exact 50%-overlap COLA layout matching `DSE3.dll` `sub_1006B7E0`).
pub fn synthesize_frame_512(
    half_spec: &[Complex; 257],
    work: &mut [Complex; 512],
    out_time: &mut [f64; 512],
) {
    work[0] = Complex::new(half_spec[0].re, 0.0);
    work[256] = Complex::new(half_spec[256].re, 0.0);
    for k in 1..256 {
        work[k] = half_spec[k];
        work[512 - k] = half_spec[k].conj();
    }
    fft_in_place(work, true);
    for k in 0..256 {
        out_time[k] = work[256 + k].re;
        out_time[256 + k] = work[k].re;
    }
}

/// Precompute the 512-sample periodic Hann window centered at index 256 (`w[256] == 1.0`).
/// Satisfies `w[k] + w[k + 256] == 1.0` identically for exact 50% OLA reconstruction.
pub fn make_hann_512() -> [f64; 512] {
    let mut w = [0.0_f64; 512];
    for (i, dst) in w.iter_mut().enumerate() {
        *dst = 0.5 * (1.0 - (TAU * (i as f64) / 512.0).cos());
    }
    w
}

/// Continuous Fourier transform of the 512-sample periodic Hann window evaluated at
/// frequency offset `u` measured in 512-pt FFT bins (`u = df_hz / (sr / 512.0)`).
///
/// Peak at `u = 0` is `256.0` (so a real sinusoid of amplitude `A` has positive-frequency
/// complex spectrum `0.5 * A * hann_512_mainlobe(u) * exp(j * phase)`).
#[inline]
pub fn hann_512_mainlobe(u: f64) -> f64 {
    if u.abs() >= 3.0 {
        return 0.0;
    }
    let sinc = |x: f64| -> f64 {
        if x.abs() < 1e-8 {
            1.0
        } else {
            let px = PI * x;
            px.sin() / px
        }
    };
    512.0 * (0.5 * sinc(u) + 0.25 * sinc(u - 1.0) + 0.25 * sinc(u + 1.0))
}

/// Linearly interpolate a complex spectrum at fractional bin `bin_f` (`0 <= bin_f <= n/2`).
#[inline]
pub fn interp_complex_spectrum(spec: &[Complex], bin_f: f64, max_bin: usize) -> Complex {
    if bin_f < 0.0 || bin_f > (max_bin as f64) {
        return Complex::ZERO;
    }
    let i0 = (bin_f.floor() as usize).min(max_bin);
    let i1 = (i0 + 1).min(max_bin);
    let frac = bin_f - (i0 as f64);
    let a = spec[i0];
    let b = spec[i1];
    Complex {
        re: a.re + (b.re - a.re) * frac,
        im: a.im + (b.im - a.im) * frac,
    }
}

/// Compute minimum-phase harmonic phases (in radians) from harmonic amplitudes in dB via
/// real cepstrum folding (exact Hilbert-transform algorithm from `DSE3.dll` `sub_10012D90`).
pub fn compute_min_phase_cepstrum(amps_db: &[f64], count: usize, out_phases: &mut [f64]) {
    if count == 0 {
        return;
    }
    let min_n = (count + 2).saturating_mul(2).next_power_of_two().clamp(64, 512);
    let mut buf = vec![Complex::ZERO; min_n];
    let db_to_ln = LN_10 / 20.0;

    let dc_db = (amps_db[0] + 13.0).max(-100.0);
    buf[0].re = dc_db * db_to_ln;
    let half = min_n / 2;
    for k in 1..half {
        let db = if k <= count {
            amps_db[k - 1].max(-100.0)
        } else {
            -100.0
        };
        let v = db * db_to_ln;
        buf[k].re = v;
        buf[min_n - k].re = v;
    }
    buf[half].re = -100.0 * db_to_ln;

    fft_in_place(&mut buf, true);
    buf[0].im = 0.0;
    buf[half].im = 0.0;
    for k in 1..half {
        buf[k].re += buf[min_n - k].re;
        buf[k].im = 0.0;
        buf[min_n - k] = Complex::ZERO;
    }
    fft_in_place(&mut buf, false);

    let limit = count.min(out_phases.len()).min(half - 1);
    for k in 0..limit {
        out_phases[k] = buf[k + 1].im;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_roundtrip_and_cola_identity() {
        let hann = make_hann_512();
        for i in 0..256 {
            assert!((hann[i] + hann[i + 256] - 1.0).abs() < 1e-12);
        }

        // Verify exact reconstruction of an arbitrary PCM signal via analyze_1024 -> even bins -> irfft_512 OLA.
        let sr = 44_100.0;
        let pcm: Vec<f32> = (0..2048)
            .map(|n| {
                let t = (n as f64) / sr;
                (0.4 * (TAU * 440.0 * t).sin() + 0.25 * (TAU * 1317.0 * t).cos()) as f32
            })
            .collect();

        let mut fft_buf = [Complex::ZERO; 1024];
        let mut work = [Complex::ZERO; 512];
        let mut half_spec = [Complex::ZERO; 257];
        let mut frame_time = [0.0_f64; 512];
        let mut ola = vec![0.0_f64; 2048];

        for frame in 1..6 {
            let center = frame * 256;
            analyze_snd_frame_1024(&pcm, center, &hann, &mut fft_buf);
            for b in 0..=256 {
                half_spec[b] = fft_buf[b * 2];
            }
            synthesize_frame_512(&half_spec, &mut work, &mut frame_time);
            for k in 0..512 {
                ola[center - 256 + k] += frame_time[k];
            }
        }

        let mut max_err = 0.0_f64;
        for i in 512..1024 {
            max_err = max_err.max((ola[i] - f64::from(pcm[i])).abs());
        }
        assert!(
            max_err < 1e-5,
            "expected near-exact COLA reconstruction, got max_err={max_err}"
        );
    }

    #[test]
    fn min_phase_cepstrum_produces_finite_phases() {
        let amps = [-12.0, -6.0, -10.0, -18.0, -24.0, -30.0, -35.0, -40.0];
        let mut phases = [0.0_f64; 8];
        compute_min_phase_cepstrum(&amps, amps.len(), &mut phases);
        assert!(phases.iter().all(|p| p.is_finite()));
        assert!(phases.iter().any(|p| p.abs() > 1e-3));
    }
}

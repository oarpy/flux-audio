use std::f64::consts::PI;

/// A sample type the FFT can work in. Twiddles and butterflies are computed in double precision and each
/// result is rounded back to the sample type.
pub trait Sample: Copy {
    fn to_f64(self) -> f64;
    fn from_f64(v: f64) -> Self;
}

impl Sample for f32 {
    #[inline]
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
    #[inline]
    fn from_f64(v: f64) -> Self {
        v as f32
    }
}

impl Sample for f64 {
    #[inline]
    fn to_f64(self) -> f64 {
        self
    }
    #[inline]
    fn from_f64(v: f64) -> Self {
        v
    }
}

/// In-place radix-2 complex FFT of a power-of-two size.
#[derive(Clone, Debug)]
pub struct BasicFft<T> {
    n: usize,
    cos: Vec<f64>,
    sin: Vec<f64>,
    rev: Vec<usize>,
    _sample: std::marker::PhantomData<T>,
}

pub type Fft = BasicFft<f32>;

impl<T: Sample> BasicFft<T> {
    pub fn new(n: usize) -> Self {
        let mut cos = vec![0.0; n / 2];
        let mut sin = vec![0.0; n / 2];
        for i in 0..n / 2 {
            cos[i] = (2.0 * PI * i as f64 / n as f64).cos();
            sin[i] = -(2.0 * PI * i as f64 / n as f64).sin();
        }
        let mut bits = 0;
        while (1usize << bits) < n {
            bits += 1;
        }
        let rev = (0..n)
            .map(|i| {
                let mut r = 0;
                for b in 0..bits {
                    if i & (1 << b) != 0 {
                        r |= 1 << (bits - 1 - b);
                    }
                }
                r
            })
            .collect();
        Self { n, cos, sin, rev, _sample: std::marker::PhantomData }
    }

    pub fn size(&self) -> usize {
        self.n
    }

    pub fn forward(&self, re: &mut [T], im: &mut [T]) {
        let n = self.n;
        assert!(re.len() >= n && im.len() >= n, "fft buffers shorter than {n}");
        for (i, &j) in self.rev.iter().enumerate() {
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let wr = self.cos[k * step];
                    let wi = self.sin[k * step];
                    let a = start + k;
                    let b = a + half;
                    let (rb, ib) = (re[b].to_f64(), im[b].to_f64());
                    let tr = wr * rb - wi * ib;
                    let ti = wr * ib + wi * rb;
                    let (ra, ia) = (re[a].to_f64(), im[a].to_f64());
                    re[b] = T::from_f64(ra - tr);
                    im[b] = T::from_f64(ia - ti);
                    re[a] = T::from_f64(ra + tr);
                    im[a] = T::from_f64(ia + ti);
                }
            }
            len <<= 1;
        }
    }
}

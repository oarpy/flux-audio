pub const EQ_BANDS: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dynamics {
    #[default]
    Off,
    Balanced,
    Night,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Params {
    pub gains: [f32; EQ_BANDS],
    pub balance: f32,
    pub mono: bool,
    pub swap: bool,
    pub dynamics: Dynamics,
    pub bypass: bool,
    pub dynamic_eq: bool,
}

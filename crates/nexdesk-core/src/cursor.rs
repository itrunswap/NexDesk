/// Stable wire values. Unknown system and future shapes use the local arrow.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum CursorKind {
    #[default]
    Arrow = 0,
    IBeam,
    Hand,
    Wait,
    Cross,
    SizeNS,
    SizeWE,
    SizeNWSE,
    SizeNESW,
    SizeAll,
    No,
    Hidden,
}

impl CursorKind {
    pub fn from_wire(value: u32) -> Self {
        use CursorKind::*;
        [
            Arrow, IBeam, Hand, Wait, Cross, SizeNS, SizeWE, SizeNWSE, SizeNESW, SizeAll, No,
            Hidden,
        ]
        .get(value as usize)
        .copied()
        .unwrap_or_default()
    }
}

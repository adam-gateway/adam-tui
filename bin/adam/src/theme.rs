use ratatui::style::Color;
/// Adam's Datasheet colours (docs/.vitepress/theme/datasheet.css), plus the few a diff and an apple need.
#[derive(Clone)]
pub struct Theme {
    pub bg: Color,
    pub surf: Color,
    pub line: Color,
    pub line2: Color,
    pub ink: Color,
    pub ink2: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub warn: Color,
    pub add: Color,
    pub del: Color,
    pub del_ink: Color,
    pub stem: Color,
    pub leaf: Color,
}
const fn c(h: u32) -> Color {
    Color::Rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}
impl Theme {
    pub fn dark() -> Self {
        Self {
            bg: c(0x0b0c0e),
            surf: c(0x16191d),
            line: c(0x2c3037),
            line2: c(0x5a616c),
            ink: c(0xecedef),
            ink2: c(0x9aa0aa),
            accent: c(0xc6f21a),
            on_accent: c(0x0b0c0e),
            warn: c(0xff8f7a),
            add: c(0x1c2608),
            del: c(0x2e1613),
            del_ink: c(0xff8f7a),
            stem: c(0xa97b50),
            leaf: c(0x4fa83d),
        }
    }
    pub fn light() -> Self {
        Self {
            bg: c(0xf3f4f5),
            surf: c(0xe3e5e8),
            line: c(0xb4b8bd),
            line2: c(0x83888f),
            ink: c(0x0b0c0e),
            ink2: c(0x555a63),
            accent: c(0x3b5200),
            on_accent: c(0xffffff),
            warn: c(0xa8321c),
            add: c(0xdcefb0),
            del: c(0xf8d5cd),
            del_ink: c(0xa8321c),
            stem: c(0x7a5230),
            leaf: c(0x3a8a2c),
        }
    }
}

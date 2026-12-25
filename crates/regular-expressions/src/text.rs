//! Moving through UTF-8 text by characters. Positions are byte offsets that
//! always lie between characters.

/// The character at `pos`, and where the next one starts. `pos` is before
/// the end.
#[inline(always)]
pub(crate) fn decode(text: &[u8], pos: usize) -> (u32, usize) {
    let lead = text[pos];
    if lead < 0x80 { (u32::from(lead), pos + 1) } else { decode_long(text, pos, u32::from(lead)) }
}

fn decode_long(text: &[u8], pos: usize, lead: u32) -> (u32, usize) {
    let rest = |ahead: usize| u32::from(text[pos + ahead]) & 0x3F;
    if lead < 0xE0 {
        ((lead & 0x1F) << 6 | rest(1), pos + 2)
    } else if lead < 0xF0 {
        ((lead & 0xF) << 12 | rest(1) << 6 | rest(2), pos + 3)
    } else {
        ((lead & 0x7) << 18 | rest(1) << 12 | rest(2) << 6 | rest(3), pos + 4)
    }
}

/// Where the character after `pos` starts. `pos` is before the end.
#[inline(always)]
pub(crate) fn next_position(text: &[u8], pos: usize) -> usize {
    match text[pos] {
        0..=0x7F => pos + 1,
        0x80..=0xDF => pos + 2,
        0xE0..=0xEF => pos + 3,
        _ => pos + 4,
    }
}

/// Where the character before `pos` starts. `pos` is after the beginning.
#[inline(always)]
pub(crate) fn previous_position(text: &[u8], mut pos: usize) -> usize {
    pos -= 1;
    while text[pos] & 0xC0 == 0x80 {
        pos -= 1;
    }
    pos
}

/// The UTF-8 form of `chars`. `None` if one is a surrogate, which no text
/// contains.
pub(crate) fn encode(chars: &[u32]) -> Option<Vec<u8>> {
    let text: Option<String> = chars.iter().map(|&c| char::from_u32(c)).collect();
    text.map(String::into_bytes)
}

//! The fields of a protobuf message: the Map tiles and the Glyphs use a small part of the format.

#[derive(Clone, Copy)]
pub enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    F32(f32),
    F64(f64),
}

impl<'a> Field<'a> {
    pub fn number(self) -> u64 {
        if let Field::Number(n) = self { n } else { 0 }
    }

    pub fn bytes(self) -> &'a [u8] {
        if let Field::Bytes(b) = self { b } else { &[] }
    }

    pub fn text(self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }
}

/// Gives each field with its number. Incorrect data stops it.
pub struct Message<'a>(pub &'a [u8]);

pub fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (b, rest) = bytes.split_first()?;
        *bytes = rest;
        n |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

pub fn signed(n: u64) -> i64 {
    (n >> 1) as i64 ^ -((n & 1) as i64)
}

impl<'a> Iterator for Message<'a> {
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = varint(&mut self.0)?;
        let mut take = |n: usize| {
            let (a, b) = self.0.split_at_checked(n)?;
            self.0 = b;
            Some(a)
        };
        let field = match key & 7 {
            0 => Field::Number(varint(&mut self.0)?),
            1 => Field::F64(f64::from_le_bytes(take(8)?.try_into().ok()?)),
            5 => Field::F32(f32::from_le_bytes(take(4)?.try_into().ok()?)),
            2 => {
                let n = varint(&mut self.0)?;
                let (a, b) = self.0.split_at_checked(usize::try_from(n).ok()?)?;
                self.0 = b;
                Field::Bytes(a)
            }
            _ => return None,
        };
        Some((key >> 3, field))
    }
}

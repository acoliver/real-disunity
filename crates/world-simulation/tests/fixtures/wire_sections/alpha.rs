use crate::read_column_u32;

pub const TAG: [u8; 4] = *b"ALPH";

pub fn decode(frame: &[u8]) -> u32 {
    read_column_u32(frame, TAG).expect("alpha column")
}

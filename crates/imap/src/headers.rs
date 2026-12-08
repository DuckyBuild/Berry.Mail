use super::{Failure, Result};
use std::io::Read;

pub fn read(source: impl Read) -> Result<Vec<u8>> {
    rmail_core::read_header_block(source)?.ok_or(Failure::No("Message header exceeds parse limit"))
}

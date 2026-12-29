//! Messages about the network itself. We only know `ping`.

use super::{Reader, checksum};

#[derive(Clone, PartialEq, Debug)]
pub struct Echo<'a> {
    pub reply: bool,
    pub id: u16,
    pub number: u16,
    pub data: &'a [u8],
}

impl<'a> Echo<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<Echo<'a>> {
        let mut r = Reader::new(bytes);
        let reply = match (r.u8()?, r.u8()?) {
            (8, 0) => false,
            (0, 0) => true,
            _ => return None,
        };
        let _checksum = r.u16()?;
        let echo = Echo { reply, id: r.u16()?, number: r.u16()?, data: r.rest() };
        (checksum(&[bytes]) == 0).then_some(echo)
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let mut header = [if self.reply { 0 } else { 8 }, 0, 0, 0, 0, 0, 0, 0];
        header[4..6].copy_from_slice(&self.id.to_be_bytes());
        header[6..8].copy_from_slice(&self.number.to_be_bytes());
        let sum = checksum(&[&header, self.data]);
        header[2..4].copy_from_slice(&sum.to_be_bytes());
        out.extend(header);
        out.extend(self.data);
    }
}

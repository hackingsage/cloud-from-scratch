//! CRC-32C: 4 bytes that change if anything in the data changes. Made for accidents, not against people who mean harm.

// ANCHOR: table
/// `TABLES[n][b]`: what the byte `b` does to the checksum if `n` more bytes follow.
static TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0; 256]; 8];
    let mut byte = 0;
    while byte < 256 {
        let mut crc = byte as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 { crc >> 1 ^ 0x82F6_3B78 } else { crc >> 1 };
            bit += 1;
        }
        tables[0][byte] = crc;
        byte += 1;
    }
    // Only now: each of the others needs all of the first one.
    let mut at = 256;
    while at < 8 * 256 {
        let before = tables[at / 256 - 1][at % 256];
        tables[at / 256][at % 256] = before >> 8 ^ tables[0][(before & 0xFF) as usize];
        at += 1;
    }
    tables
};
// ANCHOR_END: table

/// Goes on from `before`, which is 0 at the beginning. So data may come in pieces.
pub fn crc32c(before: u32, data: &[u8]) -> u32 {
    let mut crc = !before;
    let (eights, rest) = data.as_chunks::<8>();
    for eight in eights {
        let both = u64::from_le_bytes(*eight) ^ crc as u64;
        crc =
            both.to_le_bytes().iter().rev().zip(&TABLES).fold(0, |crc, (b, table)| crc ^ table[*b as usize]);
    }
    for b in rest {
        crc = crc >> 8 ^ TABLES[0][(crc as u8 ^ b) as usize];
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::crc32c;

    #[test]
    fn crc_of_the_rfc() {
        // RFC 3720, B.4
        let up: Vec<u8> = (0..32).collect();
        let down: Vec<u8> = (0..32).rev().collect();
        assert_eq!(crc32c(0, &[0; 32]), 0x8A91_36AA);
        assert_eq!(crc32c(0, &[0xFF; 32]), 0x62A8_AB43);
        assert_eq!(crc32c(0, &up), 0x46DD_794E);
        assert_eq!(crc32c(0, &down), 0x113F_DB5C);
        for cut in 0..32 {
            assert_eq!(crc32c(crc32c(0, &up[..cut]), &up[cut..]), 0x46DD_794E, "in two pieces, {cut}");
        }
    }
}

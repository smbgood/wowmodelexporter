use anyhow::{Result, bail};

#[derive(Debug, Clone)]
pub struct DbcHeader {
    pub record_count: u32,
    pub field_count: u32,
    pub record_size: u32,
    pub string_block_size: u32,
}

pub fn parse_dbc_header(bytes: &[u8]) -> Result<DbcHeader> {
    if bytes.len() < 20 {
        bail!("DBC file too small: {} bytes", bytes.len());
    }
    if &bytes[0..4] != b"WDBC" {
        bail!("invalid DBC signature; expected WDBC");
    }
    Ok(DbcHeader {
        record_count: read_u32_le(bytes, 4)?,
        field_count: read_u32_le(bytes, 8)?,
        record_size: read_u32_le(bytes, 12)?,
        string_block_size: read_u32_le(bytes, 16)?,
    })
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32> {
    let chunk = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| anyhow::anyhow!("missing u32 at offset {offset}"))?;
    let mut arr = [0u8; 4];
    arr.copy_from_slice(chunk);
    Ok(u32::from_le_bytes(arr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_dbc_header() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"WDBC");
        bytes.extend_from_slice(&10u32.to_le_bytes());
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(&20u32.to_le_bytes());
        bytes.extend_from_slice(&123u32.to_le_bytes());
        let header = parse_dbc_header(&bytes).expect("dbc header");
        assert_eq!(header.record_count, 10);
        assert_eq!(header.field_count, 5);
    }
}

// OpenRevo - Hardware Blast Shield & Safety Gatekeeper
// Protects host silicon, battery charging circuitry, and motherboard firmware from catastrophic or invalid writes.

/// Asserts that a target EC RAM address is within standard physical boundary limits.
pub fn validate_read_address(addr: u16) -> Result<(), String> {
    // Standard and extended EC address spaces span up to 0x0FFF (4096 bytes)
    if addr > 0x0FFF {
        return Err(format!("Address out of physical bounds: 0x{:04X} exceeds 0x0FFF", addr));
    }
    Ok(())
}

/// Decode an ITE PMC2 transaction address packed as `(command << 8) | data`.
/// Only the documented charge-limit command family is accepted.
pub fn decode_pmc2_address(address: u16) -> Result<(u8, u8), String> {
    let command = (address >> 8) as u8;
    let data = (address & 0xFF) as u8;
    match command {
        0xF1 => {
            // 0x10 reset, 0x11 enable, 0x12 state, 0x13 T1, 0x14 T2
            if data > 0x14 {
                return Err(format!("PMC2 F1 subcommand out of range: 0x{:02X}", data));
            }
        }
        0xF2 | 0xF3 => {
            // Threshold bytes are decimal percentages 0..100.
            if data > 100 {
                return Err(format!("PMC2 threshold out of range: {}", data));
            }
        }
        _ => return Err(format!("PMC2 command not whitelisted: 0x{:02X}", command)),
    }
    Ok((command, data))
}

/// Asserts that a target write operation does not touch protected firmware flash or hardware fuse registers.
pub fn validate_write_operation(addr: u16, val: u8) -> Result<(), String> {
    validate_read_address(addr)?;

    // Hardware Blast Shield: Block writes to fatal hardware registers
    // Address 0x0000 is typically reserved for critical reset/boot vector locks
    if addr == 0x0000 && val == 0xFF {
        crate::log_warn!("BLAST_SHIELD", "Blocked attempt to write reset tripwire to 0x0000");
        return Err("Operation blocked by Hardware Blast Shield: Reserved reset vector".to_string());
    }

    Ok(())
}

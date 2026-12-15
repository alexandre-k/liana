//! Ledger's APDU framing over USB: each APDU is cut into fixed-size packets, each starting with
//! a channel id, a tag and a sequence number. The first packet also carries the APDU length.
//! The device answers with the same framing, the last two bytes being the status word.
//!
//! This is the framing used by Ledger's own transports (`ledger-transport-hidapi` on desktop,
//! `@ledgerhq/hw-transport-webusb` in browsers).

pub const PACKET_SIZE: usize = 64;
const TAG_APDU: u8 = 0x05;

#[derive(Debug, PartialEq, Eq)]
pub enum FramingError {
    /// A packet's channel, tag or sequence number is not the expected one.
    UnexpectedPacket,
    /// The APDU is longer than the framing can describe.
    TooLong,
    /// The response is shorter than a status word.
    TooShort,
}

/// Cut an encoded APDU into packets.
pub fn wrap(channel: u16, apdu: &[u8]) -> Result<Vec<[u8; PACKET_SIZE]>, FramingError> {
    let len = u16::try_from(apdu.len()).map_err(|_| FramingError::TooLong)?;
    let mut packets = Vec::new();
    let mut offset = 0;
    let mut seq: u16 = 0;
    loop {
        let mut packet = [0u8; PACKET_SIZE];
        packet[..2].copy_from_slice(&channel.to_be_bytes());
        packet[2] = TAG_APDU;
        packet[3..5].copy_from_slice(&seq.to_be_bytes());
        let mut pos = 5;
        if seq == 0 {
            packet[5..7].copy_from_slice(&len.to_be_bytes());
            pos = 7;
        }
        let chunk = (PACKET_SIZE - pos).min(apdu.len() - offset);
        packet[pos..pos + chunk].copy_from_slice(&apdu[offset..offset + chunk]);
        offset += chunk;
        packets.push(packet);
        if offset >= apdu.len() {
            return Ok(packets);
        }
        seq = seq.checked_add(1).ok_or(FramingError::TooLong)?;
    }
}

/// Reassemble a response from the packets read from the device.
pub struct Unwrapper {
    channel: u16,
    expected_len: Option<usize>,
    data: Vec<u8>,
    seq: u16,
}

impl Unwrapper {
    pub fn new(channel: u16) -> Self {
        Unwrapper {
            channel,
            expected_len: None,
            data: Vec::new(),
            seq: 0,
        }
    }

    /// Feed one packet. Returns the response (data and status word) once complete.
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<(Vec<u8>, u16)>, FramingError> {
        if packet.len() < 5
            || u16::from_be_bytes([packet[0], packet[1]]) != self.channel
            || packet[2] != TAG_APDU
            || u16::from_be_bytes([packet[3], packet[4]]) != self.seq
        {
            return Err(FramingError::UnexpectedPacket);
        }
        let mut pos = 5;
        if self.seq == 0 {
            if packet.len() < 7 {
                return Err(FramingError::UnexpectedPacket);
            }
            self.expected_len = Some(u16::from_be_bytes([packet[5], packet[6]]) as usize);
            pos = 7;
        }
        let expected = self.expected_len.expect("set on the first packet");
        let chunk = (packet.len() - pos).min(expected - self.data.len());
        self.data.extend_from_slice(&packet[pos..pos + chunk]);
        self.seq = self.seq.wrapping_add(1);
        if self.data.len() < expected {
            return Ok(None);
        }
        if self.data.len() < 2 {
            return Err(FramingError::TooShort);
        }
        let sw_pos = self.data.len() - 2;
        let sw = u16::from_be_bytes([self.data[sw_pos], self.data[sw_pos + 1]]);
        self.data.truncate(sw_pos);
        Ok(Some((std::mem::take(&mut self.data), sw)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_apdu_fits_one_packet() {
        // GET_MASTER_FINGERPRINT for the Ledger Bitcoin app.
        let apdu = [0xe1, 0x05, 0x00, 0x00, 0x00];
        let packets = wrap(0x0101, &apdu).unwrap();
        assert_eq!(packets.len(), 1);
        assert_eq!(
            &packets[0][..12],
            &[0x01, 0x01, 0x05, 0x00, 0x00, 0x00, 0x05, 0xe1, 0x05, 0x00, 0x00, 0x00]
        );
        assert!(packets[0][12..].iter().all(|b| *b == 0));
    }

    #[test]
    fn long_apdu_roundtrip() {
        let apdu: Vec<u8> = (0..=255u8).cycle().take(300).collect();
        let packets = wrap(0x0101, &apdu).unwrap();
        // 57 bytes in the first packet, 59 in the next ones.
        assert_eq!(packets.len(), 1 + (300 - 57 + 58) / 59);
        // Feed it back as if it were a response ending with status word 0x9000.
        let mut response = apdu.clone();
        response.extend_from_slice(&[0x90, 0x00]);
        let mut unwrapper = Unwrapper::new(0x0101);
        let mut result = None;
        for p in wrap(0x0101, &response).unwrap() {
            result = unwrapper.push(&p).unwrap();
        }
        let (data, sw) = result.unwrap();
        assert_eq!(data, apdu);
        assert_eq!(sw, 0x9000);
    }

    #[test]
    fn rejects_wrong_channel_or_sequence() {
        let packets = wrap(0x0101, &[1, 2, 3, 0x90, 0x00]).unwrap();
        assert_eq!(
            Unwrapper::new(0x0202).push(&packets[0]),
            Err(FramingError::UnexpectedPacket)
        );
        let mut p = packets[0];
        p[4] = 1;
        assert_eq!(
            Unwrapper::new(0x0101).push(&p),
            Err(FramingError::UnexpectedPacket)
        );
    }
}

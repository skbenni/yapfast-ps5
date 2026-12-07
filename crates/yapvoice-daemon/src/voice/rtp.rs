//! RTP for a call's sound, and Discord's "rtpsize" transport encryption.
//! After Yapfast's `crates/yapfast-discord/src/rtp/` (transport.rs,
//! receive.rs, audio.rs), audio only.

use aes_gcm::{aead::AeadInPlace, Aes256Gcm, KeyInit};

/// Opus's payload type in Discord calls.
pub const OPUS: u8 = 120;
/// The fixed RTP header.
pub const HEADER: usize = 12;
const TAG: usize = 16;

/// The only mode this engine speaks; Discord offers it to every client.
pub const MODE: &str = "aead_aes256_gcm_rtpsize";

pub fn is_rtcp(packet: &[u8]) -> bool {
    packet.get(1).is_some_and(|kind| (192..=223).contains(kind))
}

/// The bytes authenticated but not encrypted at the start of an RTP packet:
/// the fixed header, CSRCs, and the extension preamble but not its body.
pub fn rtp_clear_len(packet: &[u8]) -> Option<usize> {
    let first = *packet.first()?;
    let csrcs = usize::from(first & 0x0f) * 4;
    let extension = if first & 0x10 != 0 { 4 } else { 0 };
    let clear = HEADER + csrcs + extension;
    (packet.len() >= clear).then_some(clear)
}

pub struct Transport {
    cipher: Box<Aes256Gcm>,
    counter: u32,
}

impl Transport {
    pub fn new(key: &[u8]) -> Result<Self, String> {
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "the voice key isn't 32 bytes".to_owned())?;
        Ok(Self { cipher: Box::new(cipher), counter: rand::random() })
    }

    /// Encrypts `packet` after its first `clear` bytes, then appends the tag
    /// and the 32-bit counter that starts the nonce.
    pub fn seal(&mut self, packet: &mut Vec<u8>, clear: usize) -> Result<(), String> {
        let counter = self.counter.to_be_bytes();
        self.counter = self.counter.wrapping_add(1);
        let mut nonce = aes_gcm::Nonce::default();
        nonce[..4].copy_from_slice(&counter);
        let (header, body) = packet.split_at_mut(clear);
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce, header, body)
            .map_err(|_| "could not encrypt a voice packet".to_owned())?;
        packet.extend_from_slice(&tag);
        packet.extend_from_slice(&counter);
        Ok(())
    }

    /// Decrypts a sealed packet in place; its clear part and plaintext.
    pub fn open<'a>(&self, packet: &'a mut [u8], clear: usize) -> Option<&'a [u8]> {
        if packet.len() < clear + TAG + 4 {
            return None;
        }
        let sealed = packet.len() - TAG - 4;
        let (header, rest) = packet.split_at_mut(clear);
        let (body, tail) = rest.split_at_mut(sealed - clear);
        let (tag, counter) = tail.split_at(TAG);
        let mut nonce = aes_gcm::Nonce::default();
        nonce[..4].copy_from_slice(counter);
        let tag = aes_gcm::Tag::clone_from_slice(tag);
        self.cipher.decrypt_in_place_detached(&nonce, header, body, &tag).ok()?;
        Some(&packet[..sealed])
    }
}

/// A decrypted RTP packet.
pub struct Packet<'a> {
    pub payload_type: u8,
    pub sequence: u16,
    pub ssrc: u32,
    pub payload: &'a [u8],
}

/// Reads a decrypted RTP packet, skipping CSRCs, extensions and padding.
pub fn parse(packet: &[u8]) -> Option<Packet<'_>> {
    let first = *packet.first()?;
    if first >> 6 != 2 || packet.len() < HEADER {
        return None;
    }
    let mut start = HEADER + usize::from(first & 0x0f) * 4;
    if first & 0x10 != 0 {
        let words = u16::from_be_bytes([*packet.get(start + 2)?, *packet.get(start + 3)?]);
        start += 4 + usize::from(words) * 4;
    }
    let padding = if first & 0x20 != 0 { usize::from(*packet.last()?) } else { 0 };
    let end = packet.len().checked_sub(padding)?;
    Some(Packet {
        payload_type: packet[1] & 0x7f,
        sequence: u16::from_be_bytes([packet[2], packet[3]]),
        ssrc: u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]),
        payload: packet.get(start..end)?,
    })
}

/// One Opus frame's RTP packet, before sealing.
pub fn opus_packet(packet: &mut Vec<u8>, ssrc: u32, sequence: u16, timestamp: u32, marker: bool, opus: &[u8]) {
    packet.clear();
    packet.extend_from_slice(&[0x80, u8::from(marker) << 7 | OPUS]);
    packet.extend_from_slice(&sequence.to_be_bytes());
    packet.extend_from_slice(&timestamp.to_be_bytes());
    packet.extend_from_slice(&ssrc.to_be_bytes());
    packet.extend_from_slice(opus);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_packet_opens() {
        let key = [7u8; 32];
        let mut sender = Transport::new(&key).unwrap();
        let receiver = Transport::new(&key).unwrap();
        let mut packet = Vec::new();
        opus_packet(&mut packet, 42, 9, 960, true, &[1, 2, 3, 4]);
        sender.seal(&mut packet, HEADER).unwrap();
        let clear = rtp_clear_len(&packet).unwrap();
        let plain = receiver.open(&mut packet, clear).unwrap().to_vec();
        let parsed = parse(&plain).unwrap();
        assert_eq!((parsed.ssrc, parsed.sequence), (42, 9));
        assert_eq!(parsed.payload, &[1, 2, 3, 4]);
        assert_eq!(parsed.payload_type, OPUS);
    }

    #[test]
    fn a_tampered_packet_doesnt() {
        let key = [7u8; 32];
        let mut sender = Transport::new(&key).unwrap();
        let mut packet = Vec::new();
        opus_packet(&mut packet, 42, 9, 960, false, &[1, 2, 3]);
        sender.seal(&mut packet, HEADER).unwrap();
        packet[HEADER] ^= 1;
        assert!(sender.open(&mut packet, HEADER).is_none());
    }
}

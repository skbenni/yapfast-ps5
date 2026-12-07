//! libopus, as a call needs it: an encoder for the microphone and a decoder
//! per speaker, at 48 kHz.

use std::ffi::c_int;

#[repr(C)]
struct RawEncoder {
    _private: [u8; 0],
}

#[repr(C)]
struct RawDecoder {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn opus_encoder_create(rate: i32, channels: c_int, application: c_int, error: *mut c_int) -> *mut RawEncoder;
    fn opus_encoder_destroy(encoder: *mut RawEncoder);
    fn opus_encode(encoder: *mut RawEncoder, pcm: *const i16, frame: c_int, data: *mut u8, max: i32) -> i32;
    fn opus_encoder_ctl(encoder: *mut RawEncoder, request: c_int, ...) -> c_int;
    fn opus_decoder_create(rate: i32, channels: c_int, error: *mut c_int) -> *mut RawDecoder;
    fn opus_decoder_destroy(decoder: *mut RawDecoder);
    fn opus_decode(
        decoder: *mut RawDecoder,
        data: *const u8,
        len: i32,
        pcm: *mut i16,
        frame: c_int,
        fec: c_int,
    ) -> c_int;
}

pub const RATE: i32 = 48_000;
/// 20 ms at 48 kHz, the frame a call sends.
pub const FRAME: usize = 960;
/// The longest frame a packet can hold: 120 ms.
pub const MAX_FRAME: usize = 5760;

const APPLICATION_VOIP: c_int = 2048;
const SET_BITRATE: c_int = 4002;
const SET_INBAND_FEC: c_int = 4012;
const SET_PACKET_LOSS_PERC: c_int = 4014;

fn error(code: c_int) -> String {
    format!("opus error {code}")
}

pub struct Encoder {
    raw: *mut RawEncoder,
    channels: usize,
}

unsafe impl Send for Encoder {}

impl Encoder {
    /// A voice encoder for `channels` channels at 48 kHz, `bitrate` bits a second.
    pub fn new(channels: usize, bitrate: i32) -> Result<Self, String> {
        let mut code = 0;
        let raw = unsafe { opus_encoder_create(RATE, channels as c_int, APPLICATION_VOIP, &mut code) };
        if raw.is_null() || code != 0 {
            return Err(error(code));
        }
        unsafe {
            opus_encoder_ctl(raw, SET_BITRATE, bitrate as c_int);
            opus_encoder_ctl(raw, SET_INBAND_FEC, 1 as c_int);
            opus_encoder_ctl(raw, SET_PACKET_LOSS_PERC, 5 as c_int);
        }
        Ok(Self { raw, channels })
    }

    /// Encodes one 20 ms frame (`FRAME` samples a channel, interleaved).
    pub fn encode(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<usize, String> {
        assert_eq!(pcm.len(), FRAME * self.channels);
        let length =
            unsafe { opus_encode(self.raw, pcm.as_ptr(), FRAME as c_int, out.as_mut_ptr(), out.len() as i32) };
        if length < 0 { Err(error(length)) } else { Ok(length as usize) }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { opus_encoder_destroy(self.raw) }
    }
}

pub struct Decoder {
    raw: *mut RawDecoder,
}

unsafe impl Send for Decoder {}

impl Decoder {
    /// A stereo decoder at 48 kHz.
    pub fn new() -> Result<Self, String> {
        let mut code = 0;
        let raw = unsafe { opus_decoder_create(RATE, 2, &mut code) };
        if raw.is_null() || code != 0 {
            return Err(error(code));
        }
        Ok(Self { raw })
    }

    /// Decodes `packet` into `pcm` (stereo, interleaved, room for
    /// `MAX_FRAME` samples a channel); an empty packet conceals a lost one.
    /// Returns the samples a channel.
    pub fn decode(&mut self, packet: &[u8], pcm: &mut [i16]) -> Result<usize, String> {
        let (data, len, frame) = if packet.is_empty() {
            // Concealment fills exactly one 20 ms frame.
            (std::ptr::null(), 0, FRAME.min(pcm.len() / 2))
        } else {
            (packet.as_ptr(), packet.len() as i32, (pcm.len() / 2).min(MAX_FRAME))
        };
        let samples = unsafe { opus_decode(self.raw, data, len, pcm.as_mut_ptr(), frame as c_int, 0) };
        if samples < 0 { Err(error(samples)) } else { Ok(samples as usize) }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { opus_decoder_destroy(self.raw) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_survives_encoding() {
        let mut encoder = Encoder::new(2, 64_000).unwrap();
        let mut decoder = Decoder::new().unwrap();
        let mut packet = [0u8; 1500];
        let mut out = vec![0i16; MAX_FRAME * 2];
        let mut energy = 0f64;
        for frame in 0..20 {
            let pcm: Vec<i16> = (0..FRAME)
                .flat_map(|i| {
                    let t = (frame * FRAME + i) as f32 / RATE as f32;
                    let v = ((t * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
                    [v, v]
                })
                .collect();
            let length = encoder.encode(&pcm, &mut packet).unwrap();
            let samples = decoder.decode(&packet[..length], &mut out).unwrap();
            assert_eq!(samples, FRAME);
            if frame > 5 {
                energy += out[..samples * 2].iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
            }
        }
        assert!(energy > 1e9, "decoded energy {energy}");
    }
}

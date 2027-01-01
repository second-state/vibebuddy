//! Whatever a user's own speech server answers (ADR-0029), as the MP3 the box plays: MPEG-2 Layer III at 24 kHz
//! (docs/protocol.md). A WAV, which is what the server is asked for, is encoded as it arrives, resampled and mixed
//! down to mono by LAME; the sizes in its header are not trusted, since a streaming server doesn't know them. Some
//! servers only make MP3 whatever they are asked for; one that is already 24 kHz goes through as it is.

use std::io::Read;

use mp3lame_encoder::{Bitrate, Builder, Encoder, FlushGap, Mode, MonoPcm, Quality};

/// What the box's speaker runs at.
const RATE: u32 = 24_000;
/// No reply needs more than ten minutes, as in [`crate::synthesis`].
const MAX_SECONDS: u64 = 600;
/// As much of a WAV's chunks before its samples as is read past.
const MAX_HEADER: u32 = 1024 * 1024;

/// Hands on the audio in `reader` as MP3, piece by piece; false when `on_audio` stopped it. `name` is what errors
/// call the server.
pub fn forward(mut reader: impl Read, name: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<bool, String> {
    let mut head = [0; 12];
    let read = fill(&mut reader, &mut head).map_err(|error| cut(name, &error))?;
    let head = &head[..read];
    if head.starts_with(b"RIFF") && head[4..].ends_with(b"WAVE") {
        return forward_wav(reader, name, on_audio);
    }
    if head.starts_with(b"ID3") || matches!(head, [0xff, second, ..] if second & 0xe0 == 0xe0) {
        return forward_mp3(head.chain(reader), name, on_audio);
    }
    Err(format!("{name} answered audio that is neither WAV nor MP3"))
}

fn cut(name: &str, error: &std::io::Error) -> String {
    format!("reading audio from {name}: {error}")
}

/// Reads until `buffer` is full or the stream ends; how much it read.
fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

#[derive(Clone, Copy)]
struct Format {
    float: bool,
    channels: usize,
    rate: u32,
}

impl Format {
    /// A `fmt ` chunk: 16-bit integers or 32-bit floats, the two that speech servers write.
    fn parse(chunk: &[u8]) -> Result<Self, String> {
        let short = |at: usize| chunk.get(at..at + 2).map_or(0, |bytes| u16::from_le_bytes([bytes[0], bytes[1]]));
        let rate = chunk.get(4..8).map_or(0, |bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        // WAVE_FORMAT_EXTENSIBLE carries the real tag at the start of its GUID.
        let tag = if short(0) == 0xfffe { short(24) } else { short(0) };
        let float = match (tag, short(14)) {
            (1, 16) => false,
            (3, 32) => true,
            (tag, bits) => return Err(format!("WAV in a format the daemon can't read (tag {tag}, {bits} bits)")),
        };
        let channels = usize::from(short(2));
        if !(1..=8).contains(&channels) || !(8_000..=192_000).contains(&rate) {
            return Err(format!("WAV with {channels} channels at {rate} Hz"));
        }
        Ok(Self { float, channels, rate })
    }

    fn frame(self) -> usize {
        self.channels * if self.float { 4 } else { 2 }
    }

    /// Whole frames, mixed down to mono.
    fn mono(self, bytes: &[u8]) -> Vec<i16> {
        let sample = |bytes: &[u8]| match *bytes {
            [a, b, c, d] => f32::from_le_bytes([a, b, c, d]).clamp(-1.0, 1.0) * 32767.0,
            [a, b] => f32::from(i16::from_le_bytes([a, b])),
            _ => 0.0,
        };
        let width = self.frame() / self.channels;
        bytes.chunks_exact(self.frame()).map(|frame| (frame.chunks_exact(width).map(sample).sum::<f32>() / self.channels as f32) as i16).collect()
    }
}

/// The rest of a WAV, after `RIFF….WAVE`.
fn forward_wav(mut reader: impl Read, name: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<bool, String> {
    let mut format = None;
    let mut before = 0;
    let (format, size) = loop {
        let mut header = [0; 8];
        if fill(&mut reader, &mut header).map_err(|error| cut(name, &error))? < header.len() {
            return Err(format!("{name} answered a WAV with no audio"));
        }
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if header.starts_with(b"data") {
            break (format.ok_or_else(|| format!("{name} answered a WAV that doesn't say its format"))?, size);
        }
        // Chunks are padded to an even size.
        before += size.min(MAX_HEADER) + size % 2;
        if before > MAX_HEADER {
            return Err(format!("{name} answered a WAV with no audio"));
        }
        let mut chunk = vec![0; (size + size % 2) as usize];
        fill(&mut reader, &mut chunk).map_err(|error| cut(name, &error))?;
        if header.starts_with(b"fmt ") {
            format = Some(Format::parse(&chunk).map_err(|why| format!("{name} answered a {why}"))?);
        }
    };
    // A server that streams writes 0 or a huge size: the audio then runs to the end of the answer.
    let known = (1..0x7fff_0000).contains(&size).then_some(u64::from(size));
    let mut reader = reader.take(known.unwrap_or(u64::MAX));
    let mut encoder = encoder(format.rate).map_err(|error| format!("starting the MP3 encoder: {error}"))?;
    let mut left = MAX_SECONDS * u64::from(format.rate);
    let mut buffer = vec![0; format.frame() * 2048];
    let mut pending = 0;
    let mut mp3 = Vec::new();
    let failed = |error| format!("encoding MP3: {error}");
    loop {
        // One read at a time, so the first audio goes out as soon as it is here.
        let read = reader.read(&mut buffer[pending..]).map_err(|error| cut(name, &error))?;
        if read == 0 {
            break;
        }
        pending += read;
        let whole = pending - pending % format.frame();
        let samples = format.mono(&buffer[..whole]);
        buffer.copy_within(whole..pending, 0);
        pending -= whole;
        left = left.checked_sub(samples.len() as u64).ok_or_else(|| format!("{name} sent more audio than any reply needs"))?;
        mp3.clear();
        // LAME's own bound, and room for what resampling up from 8 kHz adds.
        mp3.reserve(mp3lame_encoder::max_required_buffer_size(samples.len() * 3));
        encoder.encode_to_vec(MonoPcm(&samples), &mut mp3).map_err(failed)?;
        if !mp3.is_empty() && !on_audio(&mp3) {
            return Ok(false);
        }
    }
    mp3.clear();
    mp3.reserve(mp3lame_encoder::max_required_buffer_size(0));
    encoder.flush_to_vec::<FlushGap>(&mut mp3).map_err(failed)?;
    Ok(mp3.is_empty() || on_audio(&mp3))
}

/// 24 kHz mono at 48 kbps, what the box's buffers are sized for.
fn encoder(rate: u32) -> Result<Encoder, mp3lame_encoder::BuildError> {
    Builder::new()
        .ok_or(mp3lame_encoder::BuildError::NoMem)?
        .with_num_channels(1)?
        .with_sample_rate(rate)?
        .with_output_sample_rate(std::num::NonZeroU32::new(RATE))?
        .with_mode(Mode::Mono)?
        .with_brate(Bitrate::Kbps48)?
        .with_quality(Quality::Good)?
        .with_to_write_vbr_tag(false)?
        .build()
}

fn forward_mp3(mut reader: impl Read, name: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<bool, String> {
    let mut tag = crate::synthesis::Id3::default();
    let mut start = Vec::new();
    let mut checked = false;
    crate::synthesis::forward(&mut reader, name, &mut |piece| {
        let audio = tag.strip(piece);
        if checked {
            return audio.is_empty() || on_audio(&audio);
        }
        start.extend_from_slice(&audio);
        if start.len() < 4 {
            return true;
        }
        // The box drops a reply in any other rate, without a word.
        checked = plays(&start);
        checked && on_audio(&start)
    })
    .and_then(|finished| if checked { Ok(finished) } else { Err(format!("{name} answered MP3 that isn't at 24 kHz, and no WAV")) })
}

/// An MPEG-2 Layer III frame header at 24 kHz.
fn plays(header: &[u8]) -> bool {
    header[0] == 0xff && header[1] & 0xfe == 0xf2 && header[2] & 0x0c == 0x04
}

#[cfg(test)]
pub(crate) mod tests {
    use vibebuddy_firmware_core::spoken_reply::{ReplyAudio, ReplyPlayer};

    use super::*;

    /// One second of a 440 Hz tone as a WAV, with `size` in its headers in place of the real one.
    pub(crate) fn tone(rate: u32, channels: u16, float: bool, size: Option<u32>) -> Vec<u8> {
        let mut data = Vec::new();
        for at in 0..rate {
            let value = (f64::from(at) * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 0.5;
            for _ in 0..channels {
                if float { data.extend((value as f32).to_le_bytes()) } else { data.extend(((value * 32767.0) as i16).to_le_bytes()) }
            }
        }
        let bytes: u16 = if float { 4 } else { 2 };
        let size = size.unwrap_or(data.len() as u32);
        let mut wav = b"RIFF".to_vec();
        wav.extend(size.saturating_add(36).to_le_bytes());
        // A chunk of an odd size before the format, which is padded.
        wav.extend(b"WAVELIST\x03\x00\x00\x00abc\x00fmt \x10\x00\x00\x00");
        wav.extend(if float { 3u16 } else { 1 }.to_le_bytes());
        wav.extend(channels.to_le_bytes());
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * u32::from(channels * bytes)).to_le_bytes());
        wav.extend((channels * bytes).to_le_bytes());
        wav.extend((bytes * 8).to_le_bytes());
        wav.extend(b"data");
        wav.extend(size.to_le_bytes());
        wav.extend(data);
        wav
    }

    /// Gives out a few bytes at a time, never a whole frame.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let limit = buffer.len().min(333);
            self.0.read(&mut buffer[..limit])
        }
    }

    fn converted(audio: &[u8]) -> Result<Vec<u8>, String> {
        let mut mp3 = Vec::new();
        forward(Trickle(audio), "the server", &mut |piece| {
            mp3.extend_from_slice(piece);
            true
        })
        .map(|finished| assert!(finished))
        .map(|()| mp3)
    }

    /// What the box's own player makes of it: one channel of 24 kHz samples.
    fn played(mp3: &[u8]) -> Vec<i16> {
        let mut player = ReplyPlayer::new();
        let mut seq = 0;
        for data in mp3.chunks(576) {
            player.apply(ReplyAudio::Chunk { reply: 0, seq, data: data.to_vec() });
            seq += 1;
        }
        player.apply(ReplyAudio::End { reply: 0, seq });
        let mut heard = Vec::new();
        while player.pending() {
            let mut stereo = [0; 4096];
            let filled = player.fill(&mut stereo);
            heard.extend(stereo[..filled].as_chunks::<4>().0.iter().map(|pair| i16::from_le_bytes([pair[0], pair[1]])));
        }
        heard
    }

    #[test]
    fn the_box_plays_any_wav_a_server_answers_at_its_own_pitch_and_length() {
        let streamed = Some(u32::MAX);
        for (rate, channels, float, size) in [(24_000, 1, false, streamed), (24_000, 1, false, Some(0)), (48_000, 2, false, None), (44_100, 1, true, None), (22_050, 1, false, None), (8_000, 1, false, None)] {
            let heard = played(&converted(&tone(rate, channels, float, size)).unwrap());
            let what = format!("{rate} Hz, {channels} channels, float {float}");
            // The encoder pads the ends by a few frames of 24 ms.
            assert!((24_000..27_500).contains(&heard.len()), "{what}: {} samples", heard.len());
            let middle = &heard[6_000..18_000];
            let rising = middle.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count();
            assert!((218..=222).contains(&rising), "{what}: {rising} cycles in half a second of 440 Hz");
            let peak = middle.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
            assert!((13_000..20_000).contains(&peak), "{what}: peak {peak}");
        }
    }

    #[test]
    fn what_follows_the_samples_in_a_wav_is_not_played() {
        let mut wav = tone(24_000, 1, false, None);
        wav.extend(b"LIST\x00\x40\x00\x00");
        wav.extend([0x7f; 0x4000]);
        assert!(played(&converted(&wav).unwrap()).len() < 27_500);
    }

    #[test]
    fn mp3_goes_through_only_at_24_khz_and_anything_else_is_named() {
        let mp3 = converted(&tone(24_000, 1, false, None)).unwrap();
        assert!(plays(&mp3), "{:02x?}", &mp3[..4]);
        assert_eq!(converted(&mp3).unwrap(), mp3);
        let tagged = [b"ID3\x04\x00\x00\x00\x00\x00\x05TAGGG".as_slice(), &mp3].concat();
        assert_eq!(converted(&tagged).unwrap(), mp3, "without its tag");
        // MPEG-1 at 44.1 kHz.
        let other = [[0xff, 0xfb, 0x90, 0x00].as_slice(), &[0; 400]].concat();
        assert_eq!(converted(&other).unwrap_err(), "the server answered MP3 that isn't at 24 kHz, and no WAV");
        assert_eq!(converted(b"{\"ok\":true, \"url\":\"x\"}").unwrap_err(), "the server answered audio that is neither WAV nor MP3");
        assert!(converted(b"").is_err());
        assert!(converted(&tone(24_000, 1, false, None)[..30]).is_err(), "no samples");
        let mut eight = tone(24_000, 1, false, None);
        let bits = eight.windows(4).position(|four| four == b"data").unwrap() - 2;
        eight[bits] = 8;
        assert!(converted(&eight).unwrap_err().contains("8 bits"));
    }

    #[test]
    fn it_stops_when_told_to() {
        let mut pieces = 0;
        let stopped = forward(tone(24_000, 1, false, None).as_slice(), "the server", &mut |_| {
            pieces += 1;
            false
        });
        assert_eq!((stopped, pieces), (Ok(false), 1));
    }
}

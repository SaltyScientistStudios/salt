//! Reading a slice of a compressed audio file through macOS's AudioToolbox
//! (ExtAudioFile): open, seek to a frame, decode only the frames asked for.
//!
//! Logic's newer instruments keep their samples in "consolidated" CAF files, hours
//! of ALAC in one file, with each zone a frame range inside it. Decoding the whole
//! file for a zone (as `afconvert` does) costs gigabytes and minutes; this costs a
//! seek and a few hundred milliseconds of decoding.

#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::path::Path;

type OSStatus = i32;
type ExtAudioFileRef = *mut c_void;
type CFURLRef = *const c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AudioStreamBasicDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    channels: u32,
    data_byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    count: u32,
    buffers: [AudioBuffer; 1],
}

const fn four_cc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

const FILE_DATA_FORMAT: u32 = four_cc(b"ffmt");
const CLIENT_DATA_FORMAT: u32 = four_cc(b"cfmt");
const FILE_LENGTH_FRAMES: u32 = four_cc(b"#frm");
const LINEAR_PCM: u32 = four_cc(b"lpcm");
const FLAG_FLOAT: u32 = 1;
const FLAG_PACKED: u32 = 8;

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn ExtAudioFileOpenURL(url: CFURLRef, file: *mut ExtAudioFileRef) -> OSStatus;
    fn ExtAudioFileDispose(file: ExtAudioFileRef) -> OSStatus;
    fn ExtAudioFileGetProperty(file: ExtAudioFileRef, id: u32, size: *mut u32, data: *mut c_void) -> OSStatus;
    fn ExtAudioFileSetProperty(file: ExtAudioFileRef, id: u32, size: u32, data: *const c_void) -> OSStatus;
    fn ExtAudioFileSeek(file: ExtAudioFileRef, frame: i64) -> OSStatus;
    fn ExtAudioFileRead(file: ExtAudioFileRef, frames: *mut u32, data: *mut AudioBufferList) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(allocator: *const c_void, path: *const u8, length: isize, is_directory: u8) -> CFURLRef;
    fn CFRelease(object: *const c_void);
}

/// An open file, closed when dropped.
struct File(ExtAudioFileRef);

impl Drop for File {
    fn drop(&mut self) {
        unsafe {
            ExtAudioFileDispose(self.0);
        }
    }
}

fn open(path: &Path) -> Result<File, String> {
    use std::os::unix::ffi::OsStrExt;
    // ExtAudioFile opens the path itself: hand it only a regular file.
    crate::sampler::check_regular_file(path)?;
    let bytes = path.as_os_str().as_bytes();
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, 0);
        if url.is_null() {
            return Err(format!("cannot open '{}'", path.display()));
        }
        let mut file: ExtAudioFileRef = std::ptr::null_mut();
        let status = ExtAudioFileOpenURL(url, &mut file);
        CFRelease(url);
        if status != 0 || file.is_null() {
            return Err(format!("macOS cannot open '{}' as audio (error {})", path.display(), status));
        }
        Ok(File(file))
    }
}

/// Frames `start..end` (or to the end of the file) of `path`, at most `max_seconds`
/// of them, as floats per channel, and the file's sample rate.
/// Decoding stops at [`crate::sampler::MAX_DECODED_SAMPLES`] samples (all channels together), as
/// salt's own FLAC and Ogg decoders do: a few kilobytes of compressed silence can decode to hours.
pub fn read_slice(path: &Path, start: u64, end: Option<u64>, max_seconds: Option<f64>) -> Result<(Vec<Vec<f32>>, u32), String> {
    read_slice_capped(path, start, end, max_seconds, crate::sampler::MAX_DECODED_SAMPLES as u64)
}

fn read_slice_capped(
    path: &Path,
    start: u64,
    end: Option<u64>,
    max_seconds: Option<f64>,
    most_samples: u64,
) -> Result<(Vec<Vec<f32>>, u32), String> {
    let file = open(path)?;
    let fail = |what: &str, status: OSStatus| format!("macOS could not {} '{}' (error {})", what, path.display(), status);
    unsafe {
        let mut format = AudioStreamBasicDescription::default();
        let mut size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
        let status = ExtAudioFileGetProperty(file.0, FILE_DATA_FORMAT, &mut size, &mut format as *mut _ as *mut c_void);
        if status != 0 {
            return Err(fail("read the format of", status));
        }
        let mut length: i64 = 0;
        let mut size = std::mem::size_of::<i64>() as u32;
        let status = ExtAudioFileGetProperty(file.0, FILE_LENGTH_FRAMES, &mut size, &mut length as *mut _ as *mut c_void);
        if status != 0 {
            return Err(fail("read the length of", status));
        }
        let channels = format.channels_per_frame.max(1);
        if channels > 64 {
            return Err(format!("'{}' claims {} channels", path.display(), channels));
        }
        // Decode to interleaved 32-bit floats at the file's own rate.
        let client = AudioStreamBasicDescription {
            sample_rate: format.sample_rate,
            format_id: LINEAR_PCM,
            format_flags: FLAG_FLOAT | FLAG_PACKED,
            bytes_per_packet: 4 * channels,
            frames_per_packet: 1,
            bytes_per_frame: 4 * channels,
            channels_per_frame: channels,
            bits_per_channel: 32,
            reserved: 0,
        };
        let status = ExtAudioFileSetProperty(
            file.0,
            CLIENT_DATA_FORMAT,
            std::mem::size_of::<AudioStreamBasicDescription>() as u32,
            &client as *const _ as *const c_void,
        );
        if status != 0 {
            return Err(fail("decode", status));
        }
        let length = length.max(0) as u64;
        let end = end.unwrap_or(length).min(length);
        let mut wanted = end.saturating_sub(start);
        if let Some(seconds) = max_seconds {
            wanted = wanted.min((seconds * format.sample_rate).ceil() as u64 + 1);
        }
        wanted = wanted.min(most_samples / channels as u64);
        // The header's length is a claim, not a promise: grow with what really decodes.
        let mut out = vec![Vec::with_capacity(wanted.min(1 << 22) as usize); channels as usize];
        if wanted == 0 {
            return Ok((out, format.sample_rate as u32));
        }
        let status = ExtAudioFileSeek(file.0, start as i64);
        if status != 0 {
            return Err(fail("seek in", status));
        }
        let chunk = 16_384u64;
        let mut buffer = vec![0f32; (chunk * channels as u64) as usize];
        let mut done = 0u64;
        while done < wanted {
            let mut frames = (wanted - done).min(chunk) as u32;
            let mut list = AudioBufferList {
                count: 1,
                buffers: [AudioBuffer { channels, data_byte_size: frames * 4 * channels, data: buffer.as_mut_ptr() as *mut c_void }],
            };
            let status = ExtAudioFileRead(file.0, &mut frames, &mut list);
            if status != 0 {
                return Err(fail("decode", status));
            }
            if frames == 0 {
                break;
            }
            for frame in buffer.chunks_exact(channels as usize).take(frames as usize) {
                for (c, v) in frame.iter().enumerate() {
                    out[c].push(*v);
                }
            }
            done += frames as u64;
        }
        Ok((out, format.sample_rate as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decoding_stops_at_the_sample_cap() {
        let dir = std::env::temp_dir().join(format!("salt_ext_audio_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two-seconds.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: 8_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..32_000 {
            writer.write_sample((i % 100) as i16).unwrap();
        }
        writer.finalize().unwrap();
        // With no seconds limit, a file is read up to the cap (both channels counted).
        let (channels, rate) = read_slice_capped(&path, 0, None, None, 10_000).unwrap();
        assert_eq!((channels.len(), rate), (2, 8_000));
        assert_eq!(channels[0].len(), 5_000);
        let (channels, _) = read_slice(&path, 0, None, None).unwrap();
        assert_eq!(channels[0].len(), 16_000, "an ordinary file is read whole");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

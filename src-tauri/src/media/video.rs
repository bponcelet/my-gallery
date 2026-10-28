//! Video metadata from ISO-BMFF containers (MP4, MOV, M4V, 3GP): creation
//! date and duration from the `moov/mvhd` box, and the recording location
//! from the ISO 6709 string stored in `udta/©xyz` or the QuickTime
//! `com.apple.quicktime.location.ISO6709` metadata item.

use chrono::{DateTime, Local, Utc};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// Seconds between 1904-01-01 (QuickTime epoch) and 1970-01-01.
const QUICKTIME_EPOCH_OFFSET: i64 = 2_082_844_800;
/// Larger `moov` boxes are not read (metadata is normally a few MB at most).
const MAX_MOOV_SIZE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default, PartialEq)]
pub struct VideoInfo {
    /// RFC 3339 in local time.
    pub created_at: Option<String>,
    /// Seconds.
    pub duration: Option<f64>,
    /// Latitude and longitude in decimal degrees.
    pub location: Option<(f64, f64)>,
}

fn be_u32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(offset..offset + 4)?.try_into().ok()?))
}

fn be_u64(data: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(offset..offset + 8)?.try_into().ok()?))
}

/// Reads the top-level boxes of the file and returns the `moov` payload.
fn read_moov(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut offset = 0u64;
    while offset + 8 <= file_len {
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8]).ok()?;
        let mut size = u64::from(be_u32(&header, 0)?);
        let mut header_len = 8;
        if size == 1 {
            file.read_exact(&mut header[8..16]).ok()?;
            size = be_u64(&header, 8)?;
            header_len = 16;
        } else if size == 0 {
            size = file_len - offset;
        }
        if size < header_len {
            return None;
        }
        if &header[4..8] == b"moov" {
            let payload_len = size - header_len;
            if payload_len > MAX_MOOV_SIZE {
                return None;
            }
            let mut payload = vec![0u8; payload_len as usize];
            file.read_exact(&mut payload).ok()?;
            return Some(payload);
        }
        offset += size;
    }
    None
}

/// Parses an `mvhd` payload (after the box header).
fn parse_mvhd(mvhd: &[u8]) -> VideoInfo {
    let version = mvhd.first().copied().unwrap_or(0);
    let (created, timescale, duration) = if version == 1 {
        (be_u64(mvhd, 4), be_u32(mvhd, 20), be_u64(mvhd, 24))
    } else {
        (
            be_u32(mvhd, 4).map(u64::from),
            be_u32(mvhd, 12),
            be_u32(mvhd, 16).map(u64::from),
        )
    };
    let created_at = created
        .filter(|seconds| *seconds > 0)
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds as i64 - QUICKTIME_EPOCH_OFFSET, 0))
        .map(|utc| utc.with_timezone(&Local).to_rfc3339());
    let duration = match (timescale, duration) {
        (Some(scale), Some(units)) if scale > 0 => Some(units as f64 / f64::from(scale)),
        _ => None,
    };
    VideoInfo { created_at, duration, location: None }
}

/// Parses `±DD.DDDD±DDD.DDDD` at the start of `text` (ISO 6709, decimal degrees).
fn parse_iso6709(text: &[u8]) -> Option<(f64, f64)> {
    fn number(text: &[u8], max_int_digits: usize) -> Option<(f64, usize)> {
        let sign = match text.first()? {
            b'+' => 1.0,
            b'-' => -1.0,
            _ => return None,
        };
        let int_digits = text[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        if int_digits == 0 || int_digits > max_int_digits || text.get(1 + int_digits) != Some(&b'.') {
            return None;
        }
        let frac_digits = text[2 + int_digits..].iter().take_while(|b| b.is_ascii_digit()).count();
        if frac_digits == 0 {
            return None;
        }
        let end = 2 + int_digits + frac_digits;
        let value: f64 = std::str::from_utf8(&text[1..end]).ok()?.parse().ok()?;
        Some((sign * value, end))
    }
    let (latitude, used) = number(text, 2)?;
    let (longitude, _) = number(&text[used..], 3)?;
    let valid = latitude.abs() <= 90.0 && longitude.abs() <= 180.0 && !(latitude == 0.0 && longitude == 0.0);
    valid.then_some((latitude, longitude))
}

/// First ISO 6709 location string inside the `moov` metadata.
fn find_location(moov: &[u8]) -> Option<(f64, f64)> {
    moov.iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'+' || **byte == b'-')
        .find_map(|(index, _)| parse_iso6709(&moov[index..]))
}

pub fn read_video_info(path: &Path) -> Option<VideoInfo> {
    let moov = read_moov(path)?;
    let mut info = None;
    let mut offset = 0;
    while offset + 8 <= moov.len() {
        let size = be_u32(&moov, offset)? as usize;
        if size < 8 || offset + size > moov.len() {
            break;
        }
        if &moov[offset + 4..offset + 8] == b"mvhd" {
            info = Some(parse_mvhd(&moov[offset + 8..offset + size]));
            break;
        }
        offset += size;
    }
    let mut info = info?;
    info.location = find_location(&moov);
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn reads_creation_date_and_duration() -> Result<(), String> {
        let created = (QUICKTIME_EPOCH_OFFSET + 1_714_557_600) as u32; // 2024-05-01T10:00:00Z
        let mut mvhd = vec![0u8; 4]; // version 0, flags
        mvhd.extend_from_slice(&created.to_be_bytes());
        mvhd.extend_from_slice(&created.to_be_bytes());
        mvhd.extend_from_slice(&600u32.to_be_bytes());
        mvhd.extend_from_slice(&6000u32.to_be_bytes());
        mvhd.extend_from_slice(&[0u8; 80]);

        let mut file = mp4_box(b"ftyp", b"isom\0\0\0\0");
        file.extend(mp4_box(b"mdat", &[1u8; 100]));
        // udta/©xyz: 2-byte length, 2-byte language, then the ISO 6709 string.
        let mut xyz = vec![0u8, 18, 0x15, 0xC7];
        xyz.extend_from_slice(b"+50.8476+004.3520/");
        let mut moov = mp4_box(b"mvhd", &mvhd);
        moov.extend(mp4_box(b"udta", &mp4_box(b"\xA9xyz", &xyz)));
        file.extend(mp4_box(b"moov", &moov));

        let temp = tempdir().map_err(|e| e.to_string())?;
        let path = temp.path().join("clip.mp4");
        fs::write(&path, file).map_err(|e| e.to_string())?;
        let info = read_video_info(&path).ok_or("no info")?;
        assert_eq!(info.duration, Some(10.0));
        let created_at = DateTime::parse_from_rfc3339(info.created_at.as_deref().unwrap())
            .map_err(|e| e.to_string())?;
        assert_eq!(created_at.timestamp(), 1_714_557_600);
        let (lat, lon) = info.location.ok_or("no location")?;
        assert!((lat - 50.8476).abs() < 1e-9 && (lon - 4.352).abs() < 1e-9);

        fs::write(&path, b"not a video").map_err(|e| e.to_string())?;
        assert_eq!(read_video_info(&path), None);
        Ok(())
    }
}

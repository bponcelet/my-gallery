//! EXIF metadata from JPEG (APP1), TIFF-based RAW files (CR2, NEF, ARW, DNG…)
//! and ISO-BMFF containers (HEIC/HEIF/AVIF `Exif` item, CR3 `CMT1`/`CMT2` boxes).

use chrono::{Local, NaiveDateTime, TimeZone};
use std::{
    fs,
    io::{BufReader, Read},
    path::Path,
};

/// Containers that are not TIFF-based keep EXIF near the start of the file.
const SCAN_LIMIT: u64 = 4 * 1024 * 1024;
/// APP segments preceding the image data (EXIF itself is at most 64 KB).
const JPEG_HEADER_LIMIT: u64 = 512 * 1024;

#[derive(Default, Clone, Debug)]
pub struct ExifMetadata {
    pub orientation: Option<u16>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<f64>,
    pub iso: Option<u32>,
    pub focal_length: Option<f64>,
    pub date_time_original: Option<String>,
    /// Decimal degrees, south and west negative.
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

impl ExifMetadata {
    /// Capture date as RFC 3339, interpreting the EXIF timestamp in local time.
    pub fn captured_at(&self) -> Option<String> {
        let raw = self.date_time_original.as_deref()?.trim();
        let parsed = NaiveDateTime::parse_from_str(raw, "%Y:%m:%d %H:%M:%S").ok()?;
        let local = Local.from_local_datetime(&parsed).single()?;
        Some(local.to_rfc3339())
    }
}

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}

fn read_u16(endian: Endian, data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset + 2)?;
    Some(match endian {
        Endian::Little => u16::from_le_bytes([bytes[0], bytes[1]]),
        Endian::Big => u16::from_be_bytes([bytes[0], bytes[1]]),
    })
}

fn read_u32(endian: Endian, data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(match endian {
        Endian::Little => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        Endian::Big => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
    })
}

/// Readers for IFD entry values; offsets are relative to the TIFF header.
fn entry_ascii(endian: Endian, tiff: &[u8], entry: usize) -> Option<String> {
    let count = read_u32(endian, tiff, entry + 4)? as usize;
    let start = if count <= 4 {
        entry + 8
    } else {
        read_u32(endian, tiff, entry + 8)? as usize
    };
    let bytes = tiff.get(start..start.checked_add(count)?)?;
    let value = String::from_utf8_lossy(bytes).trim_end_matches('\0').trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn entry_short(endian: Endian, tiff: &[u8], entry: usize) -> Option<u16> {
    let count = read_u32(endian, tiff, entry + 4)?;
    match count {
        0 => None,
        1 | 2 => read_u16(endian, tiff, entry + 8),
        _ => read_u16(endian, tiff, read_u32(endian, tiff, entry + 8)? as usize),
    }
}

fn entry_rational(endian: Endian, tiff: &[u8], entry: usize) -> Option<f64> {
    if read_u32(endian, tiff, entry + 4)? == 0 {
        return None;
    }
    let offset = read_u32(endian, tiff, entry + 8)? as usize;
    let num = read_u32(endian, tiff, offset)? as f64;
    let den = read_u32(endian, tiff, offset + 4)? as f64;
    (den != 0.0).then(|| num / den)
}

/// Degrees, minutes and seconds (three rationals) as decimal degrees.
fn entry_degrees(endian: Endian, tiff: &[u8], entry: usize) -> Option<f64> {
    if read_u32(endian, tiff, entry + 4)? < 3 {
        return None;
    }
    let offset = read_u32(endian, tiff, entry + 8)? as usize;
    let mut total = 0.0;
    for (index, divisor) in [1.0, 60.0, 3600.0].into_iter().enumerate() {
        let num = read_u32(endian, tiff, offset + index * 8)? as f64;
        let den = read_u32(endian, tiff, offset + index * 8 + 4)? as f64;
        if den != 0.0 {
            total += num / den / divisor;
        }
    }
    Some(total)
}

/// Reads the GPS IFD (latitude/longitude with their N/S/E/W references).
fn parse_gps_ifd(endian: Endian, tiff: &[u8], offset: usize, meta: &mut ExifMetadata) -> Option<()> {
    let count = read_u16(endian, tiff, offset)? as usize;
    let (mut lat_ref, mut lat, mut lon_ref, mut lon) = (None, None, None, None);
    for i in 0..count.min(64) {
        let entry = offset + 2 + i * 12;
        match read_u16(endian, tiff, entry)? {
            0x0001 => lat_ref = entry_ascii(endian, tiff, entry),
            0x0002 => lat = entry_degrees(endian, tiff, entry),
            0x0003 => lon_ref = entry_ascii(endian, tiff, entry),
            0x0004 => lon = entry_degrees(endian, tiff, entry),
            _ => {}
        }
    }
    let sign = |reference: &Option<String>, negative: &str| {
        if reference.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(negative)) { -1.0 } else { 1.0 }
    };
    let (lat, lon) = (lat? * sign(&lat_ref, "S"), lon? * sign(&lon_ref, "W"));
    // (0, 0) is what many cameras write when they have no fix.
    let valid = lat.abs() <= 90.0 && lon.abs() <= 180.0 && !(lat == 0.0 && lon == 0.0);
    if valid && meta.latitude.is_none() {
        meta.latitude = Some(lat);
        meta.longitude = Some(lon);
    }
    Some(())
}

fn set_once<T>(slot: &mut Option<T>, value: Option<T>) {
    if slot.is_none() {
        *slot = value;
    }
}

/// Offsets of the sub-IFDs referenced by an IFD.
#[derive(Default)]
struct SubIfds {
    exif: Option<usize>,
    gps: Option<usize>,
}

/// Applies the known tags of the IFD at `offset` (first value wins) and
/// returns the Exif and GPS sub-IFD offsets when present.
fn parse_ifd(endian: Endian, tiff: &[u8], offset: usize, meta: &mut ExifMetadata) -> SubIfds {
    let mut sub = SubIfds::default();
    let Some(count) = read_u16(endian, tiff, offset) else {
        return sub;
    };
    let count = count as usize;
    for i in 0..count.min(512) {
        let entry = offset + 2 + i * 12;
        let Some(tag) = read_u16(endian, tiff, entry) else {
            break;
        };
        match tag {
            0x010F => set_once(&mut meta.camera_make, entry_ascii(endian, tiff, entry)),
            0x0110 => set_once(&mut meta.camera_model, entry_ascii(endian, tiff, entry)),
            0x0112 => set_once(&mut meta.orientation, entry_short(endian, tiff, entry)),
            0x829A => set_once(&mut meta.exposure_time, entry_rational(endian, tiff, entry)),
            0x829D => set_once(&mut meta.f_number, entry_rational(endian, tiff, entry)),
            0x8827 => set_once(&mut meta.iso, entry_short(endian, tiff, entry).map(u32::from)),
            0x9003 => set_once(&mut meta.date_time_original, entry_ascii(endian, tiff, entry)),
            0x920A => set_once(&mut meta.focal_length, entry_rational(endian, tiff, entry)),
            0xA434 => set_once(&mut meta.lens_model, entry_ascii(endian, tiff, entry)),
            0x8769 => sub.exif = read_u32(endian, tiff, entry + 8).map(|o| o as usize),
            0x8825 => sub.gps = read_u32(endian, tiff, entry + 8).map(|o| o as usize),
            _ => {}
        }
    }
    sub
}

/// Parses a TIFF structure starting at `tiff[0]` (IFD0 and its Exif sub-IFD).
fn parse_tiff(tiff: &[u8], meta: &mut ExifMetadata) -> Option<()> {
    let endian = match tiff.get(0..2)? {
        b"II" => Endian::Little,
        b"MM" => Endian::Big,
        _ => return None,
    };
    let ifd0 = read_u32(endian, tiff, 4)? as usize;
    let sub = parse_ifd(endian, tiff, ifd0, meta);
    if let Some(exif_ifd) = sub.exif {
        parse_ifd(endian, tiff, exif_ifd, meta);
    }
    if let Some(gps_ifd) = sub.gps {
        parse_gps_ifd(endian, tiff, gps_ifd, meta);
    }
    Some(())
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|pos| pos + from)
}

fn is_tiff_header(data: &[u8]) -> bool {
    matches!(data.get(0..2), Some(b"II" | b"MM"))
}

/// Extracts EXIF from an in-memory file of any supported container.
pub fn read_exif_bytes(data: &[u8]) -> Option<ExifMetadata> {
    let mut meta = ExifMetadata::default();
    if data.starts_with(&[0xFF, 0xD8]) {
        parse_tiff(jpeg_exif_tiff(data)?, &mut meta)?;
        return Some(meta);
    }
    if is_tiff_header(data) {
        // TIFF, DNG, CR2, NEF, ARW, ORF ("IIRO"), RW2 ("IIU\0")…
        parse_tiff(data, &mut meta)?;
        return Some(meta);
    }
    // Canon CR3: CMT1 holds IFD0, CMT2 the Exif IFD, each as a TIFF structure.
    let mut found = false;
    for box_type in [b"CMT1", b"CMT2"] {
        if let Some(pos) = find(data, box_type, 0) {
            found |= parse_tiff(&data[pos + 4..], &mut meta).is_some();
        }
    }
    if found {
        return Some(meta);
    }
    // HEIF/AVIF Exif item, WebP/PNG EXIF chunks: "Exif\0\0" followed by TIFF.
    let mut from = 0;
    while let Some(pos) = find(data, b"Exif\0\0", from) {
        let tiff = &data[pos + 6..];
        if is_tiff_header(tiff) && parse_tiff(tiff, &mut meta).is_some() {
            return Some(meta);
        }
        from = pos + 6;
    }
    None
}

/// Returns the TIFF payload of the first EXIF APP1 segment of a JPEG.
fn jpeg_exif_tiff(data: &[u8]) -> Option<&[u8]> {
    let mut pos = 2;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            pos += 1;
            continue;
        }
        let marker = data[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let length = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        if length < 2 {
            return None;
        }
        let payload = data.get(pos + 4..pos + 2 + length)?;
        if marker == 0xE1 && payload.starts_with(b"Exif\0\0") {
            return Some(&payload[6..]);
        }
        pos += 2 + length;
    }
    None
}

/// Reads EXIF metadata from a file. Only the JPEG header area is read (EXIF
/// must sit in the first segments); TIFF-based RAW files are read whole (IFD
/// offsets may point anywhere); other containers are scanned near the start.
pub fn read_exif(path: &Path) -> Option<ExifMetadata> {
    let mut reader = BufReader::new(fs::File::open(path).ok()?);
    let mut head = [0u8; 4];
    reader.read_exact(&mut head).ok()?;
    let limit = if head[0..2] == [0xFF, 0xD8] {
        JPEG_HEADER_LIMIT
    } else if is_tiff_header(&head) {
        u64::MAX
    } else {
        SCAN_LIMIT
    };
    let mut data = head.to_vec();
    reader.take(limit).read_to_end(&mut data).ok()?;
    read_exif_bytes(&data)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Minimal big-endian TIFF with Make, Orientation and an Exif IFD holding
    /// DateTimeOriginal.
    pub fn sample_tiff() -> Vec<u8> {
        let mut t = Vec::new();
        t.extend_from_slice(b"MM\0*");
        t.extend_from_slice(&8u32.to_be_bytes());
        // IFD0 at 8: 3 entries.
        t.extend_from_slice(&3u16.to_be_bytes());
        let make_offset = 8 + 2 + 3 * 12 + 4;
        t.extend_from_slice(&[0x01, 0x0F, 0, 2]);
        t.extend_from_slice(&6u32.to_be_bytes());
        t.extend_from_slice(&(make_offset as u32).to_be_bytes());
        t.extend_from_slice(&[0x01, 0x12, 0, 3]);
        t.extend_from_slice(&1u32.to_be_bytes());
        t.extend_from_slice(&[0, 6, 0, 0]);
        let exif_offset = make_offset + 6;
        t.extend_from_slice(&[0x87, 0x69, 0, 4]);
        t.extend_from_slice(&1u32.to_be_bytes());
        t.extend_from_slice(&(exif_offset as u32).to_be_bytes());
        t.extend_from_slice(&0u32.to_be_bytes());
        t.extend_from_slice(b"Sony\0\0");
        // Exif IFD: 1 entry.
        let date_offset = exif_offset + 2 + 12 + 4;
        t.extend_from_slice(&1u16.to_be_bytes());
        t.extend_from_slice(&[0x90, 0x03, 0, 2]);
        t.extend_from_slice(&20u32.to_be_bytes());
        t.extend_from_slice(&(date_offset as u32).to_be_bytes());
        t.extend_from_slice(&0u32.to_be_bytes());
        t.extend_from_slice(b"2024:05:01 10:00:00\0");
        t
    }

    fn assert_sample(meta: &ExifMetadata) {
        assert_eq!(meta.camera_make.as_deref(), Some("Sony"));
        assert_eq!(meta.orientation, Some(6));
        assert_eq!(meta.date_time_original.as_deref(), Some("2024:05:01 10:00:00"));
    }

    #[test]
    fn parses_tiff_based_raw() {
        assert_sample(&read_exif_bytes(&sample_tiff()).unwrap());
    }

    #[test]
    fn finds_exif_item_in_heif_like_container() {
        let mut data = b"\0\0\0\x18ftypheic....padding".to_vec();
        data.extend_from_slice(b"Exif\0\0\0\0junk");
        data.extend_from_slice(b"Exif\0\0");
        data.extend_from_slice(&sample_tiff());
        assert_sample(&read_exif_bytes(&data).unwrap());
    }

    /// Little-endian TIFF whose IFD0 points to a GPS IFD.
    fn gps_tiff(lat_ref: &[u8; 2], lat: [(u32, u32); 3], lon_ref: &[u8; 2], lon: [(u32, u32); 3]) -> Vec<u8> {
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&8u32.to_le_bytes());
        // IFD0 at 8: one entry (GPS pointer), next IFD = 0.
        let gps_offset = 8 + 2 + 12 + 4;
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&0x8825u16.to_le_bytes());
        t.extend_from_slice(&4u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&(gps_offset as u32).to_le_bytes());
        t.extend_from_slice(&0u32.to_le_bytes());
        // GPS IFD: 4 entries; rationals stored after it.
        let values = gps_offset + 2 + 4 * 12 + 4;
        t.extend_from_slice(&4u16.to_le_bytes());
        for (tag, reference) in [(1u16, lat_ref), (3u16, lon_ref)] {
            let value_index = if tag == 1 { 0 } else { 1 };
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&2u16.to_le_bytes());
            t.extend_from_slice(&2u32.to_le_bytes());
            t.extend_from_slice(reference);
            t.extend_from_slice(&[0, 0]);
            t.extend_from_slice(&(tag + 1).to_le_bytes());
            t.extend_from_slice(&5u16.to_le_bytes());
            t.extend_from_slice(&3u32.to_le_bytes());
            t.extend_from_slice(&((values + value_index * 24) as u32).to_le_bytes());
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        for (num, den) in lat.iter().chain(lon.iter()) {
            t.extend_from_slice(&num.to_le_bytes());
            t.extend_from_slice(&den.to_le_bytes());
        }
        t
    }

    #[test]
    fn parses_gps_coordinates() {
        // 50°50'51.6"N 4°21'7.2"E (Brussels).
        let north_east = gps_tiff(b"N\0", [(50, 1), (50, 1), (516, 10)], b"E\0", [(4, 1), (21, 1), (72, 10)]);
        let meta = read_exif_bytes(&north_east).unwrap();
        assert!((meta.latitude.unwrap() - 50.8476).abs() < 1e-4);
        assert!((meta.longitude.unwrap() - 4.3520).abs() < 1e-4);

        let south_west = gps_tiff(b"S\0", [(33, 1), (52, 1), (0, 1)], b"W\0", [(70, 1), (30, 1), (0, 1)]);
        let meta = read_exif_bytes(&south_west).unwrap();
        assert!((meta.latitude.unwrap() + 33.8667).abs() < 1e-4);
        assert!((meta.longitude.unwrap() + 70.5).abs() < 1e-4);

        let no_fix = gps_tiff(b"N\0", [(0, 1), (0, 1), (0, 1)], b"E\0", [(0, 1), (0, 1), (0, 1)]);
        assert_eq!(read_exif_bytes(&no_fix).unwrap().latitude, None);
    }

    #[test]
    fn parses_jpeg_app1() {
        let tiff = sample_tiff();
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE1];
        data.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        data.extend_from_slice(b"Exif\0\0");
        data.extend_from_slice(&tiff);
        data.extend_from_slice(&[0xFF, 0xDA, 0, 2]);
        assert_sample(&read_exif_bytes(&data).unwrap());
    }
}

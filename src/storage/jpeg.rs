//! Removing a JPEG photo's metadata before storing it (0036, decided on
//! 2026-12-22): phones record the GPS position, the date and the device
//! in EXIF and XMP blocks, which every member would otherwise download.
//! The image itself is never decoded nor re-encoded: whole blocks are
//! dropped. Only the orientation is kept, rewritten in a minimal EXIF
//! block, since browsers rotate photos taken upright by it.

/// The JPEG cannot be read: truncated, or not structured as a JPEG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unreadable JPEG")]
pub(crate) struct UnreadableJpeg;

const SOI: u8 = 0xD8;
const SOS: u8 = 0xDA;
const EOI: u8 = 0xD9;
const APP1: u8 = 0xE1;
const APP13: u8 = 0xED;
const COM: u8 = 0xFE;
const EXIF_HEADER: &[u8] = b"Exif\0\0";
const ORIENTATION_TAG: u16 = 0x0112;

/// `jpeg` without its EXIF, XMP, IPTC and comment blocks; the orientation,
/// if any, is kept in a minimal EXIF block of its own.
///
/// # Errors
///
/// Returns [`UnreadableJpeg`] for a file that is not a well-formed JPEG up
/// to its image data.
pub(crate) fn strip_metadata(jpeg: &[u8]) -> Result<Vec<u8>, UnreadableJpeg> {
    if jpeg.get(..2) != Some(&[0xFF, SOI]) {
        return Err(UnreadableJpeg);
    }
    let mut kept = Vec::with_capacity(jpeg.len());
    let mut orientation = None;
    let mut position = 2;
    loop {
        // Markers may be preceded by any number of 0xFF fill bytes.
        if jpeg.get(position) != Some(&0xFF) {
            return Err(UnreadableJpeg);
        }
        while jpeg.get(position) == Some(&0xFF) {
            position += 1;
        }
        let marker = *jpeg.get(position).ok_or(UnreadableJpeg)?;
        let start = position - 1;
        position += 1;
        if marker == EOI {
            kept.extend_from_slice(&[0xFF, EOI]);
            break;
        }
        let high = *jpeg.get(position).ok_or(UnreadableJpeg)?;
        let low = *jpeg.get(position + 1).ok_or(UnreadableJpeg)?;
        let length = usize::from(u16::from_be_bytes([high, low]));
        if length < 2 {
            return Err(UnreadableJpeg);
        }
        let end = position.checked_add(length).ok_or(UnreadableJpeg)?;
        let payload = jpeg.get(position + 2..end).ok_or(UnreadableJpeg)?;
        if marker == SOS {
            // The image data follows: copied as is, to the end.
            kept.extend_from_slice(&jpeg[start..]);
            break;
        }
        match marker {
            APP1 => {
                if let Some(exif) = payload.strip_prefix(EXIF_HEADER) {
                    orientation = orientation.or_else(|| orientation_of(exif));
                }
            }
            APP13 | COM => {}
            _ => kept.extend_from_slice(&[0xFF, marker, high, low]),
        }
        if !matches!(marker, APP1 | APP13 | COM) {
            kept.extend_from_slice(payload);
        }
        position = end;
    }
    let mut stripped = vec![0xFF, SOI];
    if let Some(orientation) = orientation.filter(|value| (2..=8).contains(value)) {
        stripped.extend_from_slice(&orientation_block(orientation));
    }
    stripped.extend_from_slice(&kept);
    Ok(stripped)
}

/// The orientation recorded in an EXIF block (the TIFF structure after
/// `Exif\0\0`), if it can be read.
fn orientation_of(tiff: &[u8]) -> Option<u16> {
    let big_endian = match tiff.get(..4)? {
        [b'M', b'M', 0, 42] => true,
        [b'I', b'I', 42, 0] => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let bytes = [*tiff.get(at)?, *tiff.get(at + 1)?];
        Some(if big_endian {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let bytes = [
            *tiff.get(at)?,
            *tiff.get(at + 1)?,
            *tiff.get(at + 2)?,
            *tiff.get(at + 3)?,
        ];
        Some(if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    };
    let first_directory = usize::try_from(u32_at(4)?).ok()?;
    let entries = usize::from(u16_at(first_directory)?);
    (0..entries).find_map(|index| {
        let entry = first_directory + 2 + index * 12;
        (u16_at(entry)? == ORIENTATION_TAG && u16_at(entry + 2)? == 3)
            .then(|| u16_at(entry + 8))
            .flatten()
    })
}

/// A minimal APP1 EXIF block holding only `orientation`.
fn orientation_block(orientation: u16) -> Vec<u8> {
    let [high, low] = orientation.to_be_bytes();
    let mut block = vec![0xFF, APP1, 0x00, 0x22];
    block.extend_from_slice(EXIF_HEADER);
    block.extend_from_slice(&[b'M', b'M', 0x00, 0x2A, 0x00, 0x00, 0x00, 0x08]);
    block.extend_from_slice(&[0x00, 0x01]);
    block.extend_from_slice(&[
        0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, high, low, 0, 0,
    ]);
    block.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let length = u16::try_from(payload.len() + 2).unwrap().to_be_bytes();
        let mut bytes = vec![0xFF, marker, length[0], length[1]];
        bytes.extend_from_slice(payload);
        bytes
    }

    /// An EXIF block, little-endian as iPhones write it, with the
    /// orientation and a GPS pointer (tag 0x8825) to a fake position.
    fn exif_with_gps(orientation: u16) -> Vec<u8> {
        let mut tiff = vec![b'I', b'I', 42, 0, 8, 0, 0, 0, 2, 0];
        tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0]);
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&[0x25, 0x88, 4, 0, 1, 0, 0, 0, 38, 0, 0, 0]);
        tiff.extend_from_slice(&[0, 0, 0, 0]);
        tiff.extend_from_slice(b"GPS 48.8566N 2.3522E 2026:12:22 10:15");
        let mut payload = EXIF_HEADER.to_vec();
        payload.extend_from_slice(&tiff);
        payload
    }

    fn photo(blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = vec![0xFF, SOI];
        for block in blocks {
            bytes.extend_from_slice(block);
        }
        bytes.extend_from_slice(&segment(SOS, &[1, 1, 0, 0, 63, 0]));
        bytes.extend_from_slice(&[0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, EOI]);
        bytes
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn the_position_and_date_go_but_the_orientation_and_the_image_stay() {
        let jfif = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let icc = segment(0xE2, b"ICC_PROFILE\0colour");
        let xmp = segment(
            APP1,
            b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>GPS</x:xmpmeta>",
        );
        let original = photo(&[
            segment(APP1, &exif_with_gps(6)),
            jfif.clone(),
            xmp,
            icc.clone(),
        ]);
        let stripped = strip_metadata(&original).unwrap();
        assert!(!contains(&stripped, b"GPS"), "no position, in EXIF nor XMP");
        assert!(!contains(&stripped, b"2026:12:22"), "no date");
        assert!(
            contains(&stripped, &jfif) && contains(&stripped, &icc),
            "colours kept"
        );
        assert!(
            stripped.ends_with(&[0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, EOI]),
            "image intact"
        );
        let exif = stripped
            .windows(EXIF_HEADER.len())
            .position(|window| window == EXIF_HEADER)
            .expect("an EXIF block for the orientation");
        assert_eq!(
            orientation_of(&stripped[exif + EXIF_HEADER.len()..]),
            Some(6)
        );
    }

    #[test]
    fn an_upright_photo_needs_no_exif_block_at_all() {
        let stripped = strip_metadata(&photo(&[segment(APP1, &exif_with_gps(1))])).unwrap();
        assert!(!contains(&stripped, EXIF_HEADER));
    }

    #[test]
    fn a_broken_jpeg_is_refused() {
        assert_eq!(strip_metadata(b"not a jpeg"), Err(UnreadableJpeg));
        assert_eq!(
            strip_metadata(&[0xFF, SOI, 0xFF, 0xE0, 0x00]),
            Err(UnreadableJpeg)
        );
        let truncated = segment(APP1, &exif_with_gps(6));
        let mut bytes = vec![0xFF, SOI];
        bytes.extend_from_slice(&truncated[..10]);
        assert_eq!(strip_metadata(&bytes), Err(UnreadableJpeg));
    }

    #[test]
    fn a_hostile_exif_block_cannot_point_outside_itself() {
        let tiff = [b'M', b'M', 0, 42, 0xFF, 0xFF, 0xFF, 0xF0];
        assert_eq!(orientation_of(&tiff), None);
    }
}

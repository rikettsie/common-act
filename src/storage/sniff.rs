//! Recognizing an uploaded file by its first bytes (0036), never by its
//! name nor by the type the browser announces: both are chosen by the
//! sender.

/// The kinds of files accepted as attachments (decisions.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    Jpeg,
    Png,
    Mp3,
    M4a,
    Ogg,
    Pdf,
}

impl FileKind {
    /// The content type stored and served.
    pub(crate) fn content_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Mp3 => "audio/mpeg",
            Self::M4a => "audio/mp4",
            Self::Ogg => "audio/ogg",
            Self::Pdf => "application/pdf",
        }
    }

    /// The kind behind a stored content type.
    pub(crate) fn from_content_type(content_type: &str) -> Option<Self> {
        match content_type {
            "image/jpeg" => Some(Self::Jpeg),
            "image/png" => Some(Self::Png),
            "audio/mpeg" => Some(Self::Mp3),
            "audio/mp4" => Some(Self::M4a),
            "audio/ogg" => Some(Self::Ogg),
            "application/pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

/// Why a file is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// An iPhone photo format only Safari displays (decided 2026-12-22).
    Heic,
    /// Anything else.
    Unknown,
}

/// The kind of the file whose content starts with `bytes`.
///
/// # Errors
///
/// Returns why the file is refused.
pub(crate) fn recognize(bytes: &[u8]) -> Result<FileKind, Refused> {
    let brand = (bytes.len() >= 12 && &bytes[4..8] == b"ftyp").then(|| &bytes[8..12]);
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => Ok(FileKind::Jpeg),
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Ok(FileKind::Png),
        [b'%', b'P', b'D', b'F', b'-', ..] => Ok(FileKind::Pdf),
        [b'O', b'g', b'g', b'S', ..] => Ok(FileKind::Ogg),
        [b'I', b'D', b'3', ..] => Ok(FileKind::Mp3),
        [0xFF, second, ..] if second & 0xE0 == 0xE0 => Ok(FileKind::Mp3),
        _ => match brand {
            Some(b"M4A " | b"M4B ") => Ok(FileKind::M4a),
            Some(b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"mif1" | b"msf1") => {
                Err(Refused::Heic)
            }
            _ => Err(Refused::Unknown),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 0, 24];
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(brand);
        bytes.extend_from_slice(&[0; 12]);
        bytes
    }

    #[test]
    fn accepted_files_are_recognized_by_their_content() {
        assert_eq!(recognize(&[0xFF, 0xD8, 0xFF, 0xE0, 0]), Ok(FileKind::Jpeg));
        assert_eq!(
            recognize(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            Ok(FileKind::Png)
        );
        assert_eq!(recognize(b"%PDF-1.7\n"), Ok(FileKind::Pdf));
        assert_eq!(recognize(b"OggS\0\x02"), Ok(FileKind::Ogg));
        assert_eq!(recognize(b"ID3\x04\0"), Ok(FileKind::Mp3));
        assert_eq!(recognize(&[0xFF, 0xFB, 0x90, 0x44]), Ok(FileKind::Mp3));
        assert_eq!(recognize(&ftyp(b"M4A ")), Ok(FileKind::M4a));
    }

    #[test]
    fn a_kind_reads_back_from_its_stored_content_type() {
        for kind in [
            FileKind::Jpeg,
            FileKind::Png,
            FileKind::Mp3,
            FileKind::M4a,
            FileKind::Ogg,
            FileKind::Pdf,
        ] {
            assert_eq!(FileKind::from_content_type(kind.content_type()), Some(kind));
        }
        assert_eq!(FileKind::from_content_type("image/heic"), None);
    }

    #[test]
    fn heic_photos_and_everything_else_are_refused() {
        assert_eq!(recognize(&ftyp(b"heic")), Err(Refused::Heic));
        assert_eq!(recognize(&ftyp(b"mif1")), Err(Refused::Heic));
        assert_eq!(
            recognize(&ftyp(b"isom")),
            Err(Refused::Unknown),
            "an MP4 video"
        );
        assert_eq!(
            recognize(b"MZ\x90\0"),
            Err(Refused::Unknown),
            "a Windows program"
        );
        assert_eq!(
            recognize(b"PK\x03\x04"),
            Err(Refused::Unknown),
            "an Office file"
        );
        assert_eq!(recognize(b"<html>"), Err(Refused::Unknown));
        assert_eq!(recognize(b""), Err(Refused::Unknown));
    }
}

//! 4 バイト長さ付きフレームの入出力実装。

use std::io::{self, Read, Write};

/// 既定の最大フレーム長（16 KiB、`ai-server` と同一契約）。
pub const DEFAULT_MAX_FRAME_BYTES: usize = 16_384;

/// フレーミング層のエラー。
#[derive(Debug)]
pub enum FrameError {
    /// 長さ 0 のフレームヘッダ。
    EmptyFrame,
    /// `max_frame_bytes` を超えるフレーム長。
    FrameTooLarge { len: usize, max: usize },
    /// ヘッダまたはペイロードの途中で EOF に到達した。
    TruncatedFrame,
    /// 下位 I/O エラー。
    Io(io::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFrame => write!(f, "empty frame header"),
            Self::FrameTooLarge { len, max } => {
                write!(f, "frame length {len} exceeds limit {max}")
            }
            Self::TruncatedFrame => write!(f, "truncated frame before EOF"),
            Self::Io(err) => write!(f, "frame I/O error: {err}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// ストリームから 1 フレームを読み取る。
///
/// 境界上の正常な EOF では `Ok(None)` を返す。
/// ヘッダ・ペイロードの途中で EOF になった場合は `Err(FrameError::TruncatedFrame)` を返す。
pub fn read_frame<R: Read>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut header = [0u8; 4];
    let mut filled = 0usize;
    while filled < 4 {
        match reader.read(&mut header[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(None);
                }
                return Err(FrameError::TruncatedFrame);
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameError::Io(err)),
        }
    }

    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    if len > max_frame_bytes {
        return Err(FrameError::FrameTooLarge {
            len,
            max: max_frame_bytes,
        });
    }

    let mut payload = vec![0u8; len];
    let mut offset = 0usize;
    while offset < len {
        match reader.read(&mut payload[offset..]) {
            Ok(0) => return Err(FrameError::TruncatedFrame),
            Ok(n) => offset += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameError::Io(err)),
        }
    }

    Ok(Some(payload))
}

/// 1 フレームを長さヘッダ付きで書き出し、`flush` する。
pub fn write_frame<W: Write>(
    writer: &mut W,
    payload: &[u8],
    max_frame_bytes: usize,
) -> Result<(), FrameError> {
    let len = payload.len();
    if len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    if len > max_frame_bytes {
        return Err(FrameError::FrameTooLarge {
            len,
            max: max_frame_bytes,
        });
    }
    let header = u32::try_from(len).map_err(|_| FrameError::FrameTooLarge {
        len,
        max: max_frame_bytes,
    })?;
    writer
        .write_all(&header.to_be_bytes())
        .map_err(FrameError::Io)?;
    writer.write_all(payload).map_err(FrameError::Io)?;
    writer.flush().map_err(FrameError::Io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_valid_frame() -> Result<(), FrameError> {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"{\"ok\":true}", DEFAULT_MAX_FRAME_BYTES)?;
        let mut cursor = Cursor::new(buf);
        let frame = read_frame(&mut cursor, DEFAULT_MAX_FRAME_BYTES)?;
        assert_eq!(frame.as_deref(), Some(b"{\"ok\":true}".as_slice()));
        assert_eq!(read_frame(&mut cursor, DEFAULT_MAX_FRAME_BYTES)?, None);
        Ok(())
    }

    #[test]
    fn rejects_empty_and_oversized_before_alloc() {
        let mut zero = Cursor::new(0u32.to_be_bytes().to_vec());
        assert!(matches!(
            read_frame(&mut zero, DEFAULT_MAX_FRAME_BYTES),
            Err(FrameError::EmptyFrame)
        ));

        let mut huge = Cursor::new((DEFAULT_MAX_FRAME_BYTES as u32 + 1).to_be_bytes().to_vec());
        assert!(matches!(
            read_frame(&mut huge, DEFAULT_MAX_FRAME_BYTES),
            Err(FrameError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn detects_truncated_header_and_payload() {
        let mut partial_hdr = Cursor::new(vec![0, 0]);
        assert!(matches!(
            read_frame(&mut partial_hdr, DEFAULT_MAX_FRAME_BYTES),
            Err(FrameError::TruncatedFrame)
        ));

        let mut partial_body = Cursor::new(vec![0, 0, 0, 10, b'a', b'b']);
        assert!(matches!(
            read_frame(&mut partial_body, DEFAULT_MAX_FRAME_BYTES),
            Err(FrameError::TruncatedFrame)
        ));
    }
}

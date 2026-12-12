//! Media for rich messages: images and files embedded in replies
//! (`pageBlockPhoto` / `pageBlockDocument`) must be uploaded first with
//! `messages.uploadMedia`, then referenced by id in `inputRichMessage.photos`
//! / `.documents`. Uploads are cached per bot and media key, so edits,
//! restarts and repeated `/raw` never upload the same bytes twice.
//!
//! Images go as photos unless a photo would not take them or would lose
//! something ([`not_a_photo`]): then as files, without a refused photo
//! upload first.

use std::io::{Cursor, Read};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use grammers_tl_types as tl;
use omni_core::BlobRef;
use rusqlite::{OptionalExtension, params};
use tracing::{info, warn};

use super::bot::BotConn;
use super::rich::{RichMedia, Uploaded};
use crate::app::App;
use crate::store::{Db, now_ms};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Shown inline; a document when it is no photo for Telegram ([`not_a_photo`])
    /// or Telegram refuses it as one.
    Photo,
    Document,
    /// A document with video attributes (playable in `pageBlockVideo`).
    Video,
    /// A document with audio attributes (playable in `pageBlockAudio`).
    Audio,
}

impl Want {
    fn as_str(self) -> &'static str {
        match self {
            Want::Photo => "photo",
            Want::Document => "document",
            Want::Video => "video",
            Want::Audio => "audio",
        }
    }
}

/// One media item a message needs.
#[derive(Debug, Clone)]
pub struct Source {
    pub key: String,
    pub blob: BlobRef,
    pub filename: String,
    pub want: Want,
}

/// Make sure every source is uploaded; adds them to `media`.
pub async fn ensure(app: &App, bot: &BotConn, chat_id: i64, sources: &[Source], media: &mut RichMedia) -> Result<()> {
    for s in sources {
        if media.items.contains_key(&s.key) {
            continue;
        }
        if let Some(u) = cached(&app.db, &bot.name, &s.key, s.want).await? {
            media.items.insert(s.key.clone(), u);
            continue;
        }
        let bytes = app.blobs.get(&s.blob).await.with_context(|| format!("load {}", s.blob))?;
        let u = upload(bot, chat_id, bytes, &s.filename, &s.blob.mime, s.want).await?;
        store(&app.db, &bot.name, &s.key, s.want, &u).await?;
        media.items.insert(s.key.clone(), u);
    }
    Ok(())
}

/// Drop cached uploads (e.g. after a file-reference error) so they are uploaded again.
pub async fn forget(db: &Db, bot: &str, keys: &[String], media: &mut RichMedia) -> Result<()> {
    for k in keys {
        media.items.remove(k);
    }
    let (bot, keys) = (bot.to_string(), keys.to_vec());
    db.call(move |c| {
        for k in keys {
            c.execute("DELETE FROM tg_uploads WHERE bot = ?1 AND key = ?2", params![bot, k])?;
        }
        Ok(())
    })
    .await
}

async fn cached(db: &Db, bot: &str, key: &str, want: Want) -> Result<Option<Uploaded>> {
    let (bot, key) = (bot.to_string(), key.to_string());
    db.call(move |c| {
        let row: Option<(String, i64, i64, Vec<u8>)> = c
            .query_row(
                "SELECT kind, media_id, access_hash, file_reference FROM tg_uploads WHERE bot = ?1 AND key = ?2 AND want = ?3",
                params![bot, key, want.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        Ok(row.map(|(kind, id, access_hash, file_reference)| match kind.as_str() {
            "photo" => Uploaded::Photo(tl::types::InputPhoto { id, access_hash, file_reference }),
            _ => Uploaded::Document(tl::types::InputDocument { id, access_hash, file_reference }),
        }))
    })
    .await
}

async fn store(db: &Db, bot: &str, key: &str, want: Want, u: &Uploaded) -> Result<()> {
    let (kind, id, hash, fr) = match u {
        Uploaded::Photo(p) => ("photo", p.id, p.access_hash, p.file_reference.clone()),
        Uploaded::Document(d) => ("document", d.id, d.access_hash, d.file_reference.clone()),
    };
    let (bot, key) = (bot.to_string(), key.to_string());
    db.call(move |c| {
        c.execute(
            "INSERT OR REPLACE INTO tg_uploads(bot, key, kind, want, media_id, access_hash, file_reference, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![bot, key, kind, want.as_str(), id, hash, fr, now_ms()],
        )?;
        Ok(())
    })
    .await
}

async fn upload_file(bot: &BotConn, bytes: &[u8], filename: &str) -> Result<tl::enums::InputFile> {
    let mut cursor = Cursor::new(bytes.to_vec());
    let up = bot
        .client
        .upload_stream(&mut cursor, bytes.len(), filename.to_string())
        .await
        .map_err(|e| anyhow!("upload {filename}: {e}"))?;
    Ok(up.raw)
}

async fn upload(
    bot: &BotConn,
    chat_id: i64,
    mut bytes: Vec<u8>,
    filename: &str,
    mime: &str,
    want: Want,
) -> Result<Uploaded> {
    let peer = bot.input_peer(chat_id).await?;
    let mut photo = want == Want::Photo;
    if photo {
        let (b, why) = check_photo(bytes).await;
        bytes = b;
        if let Some(why) = why {
            info!(bot = %bot.name, size = bytes.len(), why, "attaching the image as a file");
            photo = false;
        }
    }
    if photo {
        let file = upload_file(bot, &bytes, filename).await?;
        let media = tl::types::InputMediaUploadedPhoto {
            spoiler: false,
            live_photo: false,
            file,
            stickers: None,
            ttl_seconds: None,
            video: None,
        }
        .into();
        let call = tl::functions::messages::UploadMedia { business_connection_id: None, peer: peer.clone(), media };
        match bot.invoke(&call).await {
            Ok(tl::enums::MessageMedia::Photo(tl::types::MessageMediaPhoto {
                photo: Some(tl::enums::Photo::Photo(p)),
                ..
            })) => {
                info!(bot = %bot.name, size = bytes.len(), "uploaded photo for a rich message");
                return Ok(Uploaded::Photo(tl::types::InputPhoto {
                    id: p.id,
                    access_hash: p.access_hash,
                    file_reference: p.file_reference,
                }));
            }
            Ok(other) => warn!(bot = %bot.name, ?other, "unexpected photo upload result; attaching as a file"),
            Err(e) => {
                warn!(bot = %bot.name, error = %e, size = bytes.len(), "Telegram refused the image as a photo; attaching as a file")
            }
        }
    }
    let mut attributes: Vec<tl::enums::DocumentAttribute> =
        vec![tl::types::DocumentAttributeFilename { file_name: safe_filename(filename) }.into()];
    match want {
        Want::Video => {
            let (duration, w, h) = crate::media::mp4_info(&bytes).unwrap_or((0.0, 0, 0));
            attributes.push(
                tl::types::DocumentAttributeVideo {
                    round_message: false,
                    supports_streaming: true,
                    nosound: false,
                    duration,
                    w: w as i32,
                    h: h as i32,
                    preload_prefix_size: None,
                    video_start_ts: None,
                    video_codec: None,
                }
                .into(),
            );
        }
        Want::Audio => attributes.push(
            tl::types::DocumentAttributeAudio {
                voice: false,
                duration: crate::media::wav_seconds(&bytes).unwrap_or(0.0).round() as i32,
                title: None,
                performer: None,
                waveform: None,
            }
            .into(),
        ),
        Want::Photo | Want::Document => {}
    }
    let file = upload_file(bot, &bytes, filename).await?;
    let media = tl::types::InputMediaUploadedDocument {
        nosound_video: false,
        force_file: matches!(want, Want::Photo | Want::Document),
        spoiler: false,
        file,
        thumb: None,
        mime_type: mime.to_string(),
        attributes,
        stickers: None,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
    }
    .into();
    let call = tl::functions::messages::UploadMedia { business_connection_id: None, peer, media };
    match bot.invoke(&call).await.map_err(|e| anyhow!("upload {filename} as a file: {e}"))? {
        tl::enums::MessageMedia::Document(tl::types::MessageMediaDocument {
            document: Some(tl::enums::Document::Document(d)),
            ..
        }) => {
            info!(bot = %bot.name, size = bytes.len(), filename, "uploaded file for a rich message");
            Ok(Uploaded::Document(tl::types::InputDocument {
                id: d.id,
                access_hash: d.access_hash,
                file_reference: d.file_reference,
            }))
        }
        other => bail!("unexpected document upload result: {other:?}"),
    }
}

/// Telegram's photo limits (Bot API `sendPhoto`: "The photo must be at most
/// 10 MB in size. The photo's width and height must not exceed 10000 in
/// total. Width and height ratio must be at most 20"; TDLib's limit is 10 MiB).
const MAX_PHOTO_BYTES: usize = 10 << 20;
const MAX_PHOTO_SIDES: u64 = 10_000;
const MAX_PHOTO_RATIO: u64 = 20;

/// Why an image goes as a file rather than a photo, if it does: Telegram
/// refuses photos over its limits (an 8K image from Nano Banana 3 is 8192×8192
/// and about 13 MB), and stores photos as JPEG, so transparent pixels would be
/// lost (an alpha channel that is fully opaque loses nothing and stays a photo).
pub fn not_a_photo(b: &[u8]) -> Option<&'static str> {
    if b.len() > MAX_PHOTO_BYTES {
        return Some("over Telegram's 10 MB for photos");
    }
    if let Ok(s) = imagesize::blob_size(b) {
        let (w, h) = (s.width as u64, s.height as u64);
        if w + h > MAX_PHOTO_SIDES {
            return Some("over Telegram's 10,000 pixels of width and height for photos");
        }
        if w.max(h) > MAX_PHOTO_RATIO * w.min(h) {
            return Some("narrower than Telegram's 1:20 for photos");
        }
    }
    (transparent(b) == Some(true)).then_some("transparent (a photo would lose it)")
}

/// [`not_a_photo`] off the async threads (a large PNG is decompressed): the
/// bytes back, and why not a photo.
pub async fn check_photo(bytes: Vec<u8>) -> (Vec<u8>, Option<&'static str>) {
    let shared = Arc::new(bytes);
    let b = Arc::clone(&shared);
    let why = tokio::task::spawn_blocking(move || not_a_photo(&b)).await.unwrap_or(None);
    (Arc::try_unwrap(shared).unwrap_or_else(|a| a.as_ref().clone()), why)
}

/// Whether an image has pixels that are not fully opaque; `None` when it
/// cannot tell (another format, or a file it cannot read). PNG: a palette
/// entry or color key in `tRNS`, or an alpha sample below the maximum (the
/// image data is decompressed and unfiltered row by row, stopping at the first
/// such pixel); WebP: the alpha flag of `VP8X` or `VP8L`; GIF: a transparent
/// color in a graphic control extension; JPEG: never.
pub fn transparent(b: &[u8]) -> Option<bool> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        png_transparent(b)
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        webp_alpha(b)
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        gif_transparent(b)
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(false)
    } else {
        None
    }
}

fn png_transparent(b: &[u8]) -> Option<bool> {
    let be32 = |at: usize| -> Option<u32> { Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?)) };
    let mut at: usize = 8;
    let mut header = None;
    let mut idat = Vec::new();
    while at.checked_add(8)? <= b.len() {
        let len = be32(at)? as usize;
        let kind = b.get(at + 4..at + 8)?;
        let data = b.get(at + 8..at.checked_add(8)?.checked_add(len)?)?;
        match kind {
            b"IHDR" if data.len() >= 13 => header = Some((be32(at + 8)?, be32(at + 12)?, data[8], data[9], data[12])),
            // A palette entry below 255, or a color key (gray, RGB) that may be used.
            b"tRNS" => match header?.3 {
                0 | 2 => return Some(true),
                3 => return Some(data.iter().any(|a| *a < 255)),
                _ => {}
            },
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        at = at.checked_add(12)?.checked_add(len)?;
    }
    let (width, height, depth, color, interlace) = header?;
    // Samples per pixel with alpha: gray + alpha, RGBA; the others have none (no tRNS).
    let samples = match color {
        4 => 2,
        6 => 4,
        0 | 2 | 3 => return Some(false),
        _ => return None,
    };
    // Within Telegram's photo sizes ([`not_a_photo`] checks those first) and
    // bounded: 8192×8192 at most.
    if !matches!(depth, 8 | 16) || u64::from(width) * u64::from(height) > 1 << 26 {
        return None;
    }
    let bpp = samples * usize::from(depth / 8);
    let (width, height) = (width as usize, height as usize);
    // Adam7: seven passes of sub-images (x0, y0, dx, dy), each filtered on its own.
    let passes: &[(usize, usize, usize, usize)] = match interlace {
        0 => &[(0, 0, 1, 1)],
        1 => &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)],
        _ => return None,
    };
    let mut z = flate2::read::ZlibDecoder::new(idat.as_slice());
    for &(x0, y0, dx, dy) in passes {
        let w = width.saturating_sub(x0).div_ceil(dx);
        let h = height.saturating_sub(y0).div_ceil(dy);
        if w == 0 || h == 0 {
            continue;
        }
        let stride = w.checked_mul(bpp)?;
        let mut prev = vec![0u8; stride];
        let mut row = vec![0u8; stride + 1];
        for _ in 0..h {
            z.read_exact(&mut row).ok()?;
            unfilter(row[0], &mut row[1..], &prev, bpp)?;
            let line = &row[1..];
            let opaque = if depth == 8 {
                line.chunks_exact(bpp).all(|p| p[bpp - 1] == 0xff)
            } else {
                line.chunks_exact(bpp).all(|p| p[bpp - 2] == 0xff && p[bpp - 1] == 0xff)
            };
            if !opaque {
                return Some(true);
            }
            prev.copy_from_slice(line);
        }
    }
    Some(false)
}

/// Undo a PNG scanline filter in place (`prev`: the row above, unfiltered).
fn unfilter(filter: u8, line: &mut [u8], prev: &[u8], bpp: usize) -> Option<()> {
    match filter {
        0 => {}
        1 => {
            for i in bpp..line.len() {
                line[i] = line[i].wrapping_add(line[i - bpp]);
            }
        }
        2 => {
            for (x, up) in line.iter_mut().zip(prev) {
                *x = x.wrapping_add(*up);
            }
        }
        3 => {
            for i in 0..line.len() {
                let left = if i >= bpp { u16::from(line[i - bpp]) } else { 0 };
                line[i] = line[i].wrapping_add(((left + u16::from(prev[i])) / 2) as u8);
            }
        }
        4 => {
            for i in 0..line.len() {
                let (a, b, c) = if i >= bpp {
                    (i16::from(line[i - bpp]), i16::from(prev[i]), i16::from(prev[i - bpp]))
                } else {
                    (0, i16::from(prev[i]), 0)
                };
                let p = a + b - c;
                let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                let pred = if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                };
                line[i] = line[i].wrapping_add(pred as u8);
            }
        }
        _ => return None,
    }
    Some(())
}

fn webp_alpha(b: &[u8]) -> Option<bool> {
    match b.get(12..16)? {
        // Extended format: the alpha flag.
        b"VP8X" => Some((b.get(20)? & 0x10) != 0),
        // Lossless: signature 0x2f, then 14 + 14 bits of size and the alpha bit.
        b"VP8L" if b.get(20) == Some(&0x2f) => {
            Some((u32::from_le_bytes(b.get(21..25)?.try_into().ok()?) >> 28) & 1 == 1)
        }
        // Lossy without an alpha chunk.
        b"VP8 " => Some(false),
        _ => None,
    }
}

fn gif_transparent(b: &[u8]) -> Option<bool> {
    // The sub-blocks from `at` (a size byte each, 0 ends them): where they end.
    let skip_blocks = |mut at: usize| -> Option<usize> {
        loop {
            let n = usize::from(*b.get(at)?);
            at += 1;
            if n == 0 {
                return Some(at);
            }
            at += n;
        }
    };
    let flags = *b.get(10)?;
    let mut at = 13 + if flags & 0x80 != 0 { 3 << ((flags & 7) + 1) } else { 0 };
    loop {
        match *b.get(at)? {
            // Graphic control extension: its packed byte's last bit is "transparent color".
            0x21 if b.get(at + 1) == Some(&0xf9) => {
                if b.get(at + 2) == Some(&4) && (b.get(at + 3)? & 1) == 1 {
                    return Some(true);
                }
                at = skip_blocks(at + 2)?;
            }
            0x21 => at = skip_blocks(at + 2)?,
            0x2c => {
                let packed = *b.get(at + 9)?;
                at += 10 + if packed & 0x80 != 0 { 3 << ((packed & 7) + 1) } else { 0 };
                // The LZW minimum code size, then the image data.
                at = skip_blocks(at + 1)?;
            }
            0x3b => return Some(false),
            _ => return None,
        }
    }
}

/// A file name as Telegram shows it. Names can come from models and providers
/// (a code tool's output files): control characters, bidi overrides and
/// zero-width characters are removed (`report\u{202E}fdp.exe` would read
/// `reportexe.pdf`), path separators become `_`, and long names are shortened
/// with their extension kept.
pub fn safe_filename(name: &str) -> String {
    const MAX_CHARS: usize = 100;
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{061C}' | '\u{FEFF}')
    };
    let clean: String =
        name.chars().filter(|&c| !invisible(c)).map(|c| if c == '/' || c == '\\' { '_' } else { c }).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return "file".into();
    }
    if clean.chars().count() <= MAX_CHARS {
        return clean.to_string();
    }
    // Keep a short extension (`.pdf`) after the shortened stem.
    let ext = clean.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && e.chars().count() <= 10);
    let keep = MAX_CHARS - ext.map_or(0, |e| e.chars().count() + 1);
    let stem: String = clean.chars().take(keep).collect();
    match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{not_a_photo, safe_filename, transparent};

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        c.extend_from_slice(&[0; 4]); // the CRC, not checked
        c
    }

    /// A PNG: header fields, extra chunks before the image data, and the
    /// filtered scanlines (`stream`), compressed.
    fn png(w: u32, h: u32, depth: u8, color: u8, interlace: u8, extra: &[(&[u8; 4], &[u8])], stream: &[u8]) -> Vec<u8> {
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([depth, color, 0, 0, interlace]);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(stream).unwrap();
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        out.extend(chunk(b"IHDR", &ihdr));
        for (k, d) in extra {
            out.extend(chunk(k, d));
        }
        out.extend(chunk(b"IDAT", &z.finish().unwrap()));
        out.extend(chunk(b"IEND", &[]));
        out
    }

    /// A scanline filtered with `filter` (the encoder's side of `unfilter`).
    fn filtered(filter: u8, raw: &[u8], prev: &[u8], bpp: usize) -> Vec<u8> {
        let mut out = vec![filter];
        for i in 0..raw.len() {
            let a = if i >= bpp { raw[i - bpp] } else { 0 };
            let (b, c) = (prev[i], if i >= bpp { prev[i - bpp] } else { 0 });
            let pred = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let p = i16::from(a) + i16::from(b) - i16::from(c);
                    let (pa, pb, pc) = ((p - i16::from(a)).abs(), (p - i16::from(b)).abs(), (p - i16::from(c)).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out.push(raw[i].wrapping_sub(pred));
        }
        out
    }

    /// RGBA pixels (`w` × `h`, row-major) as a PNG, every filter in turn; Adam7 if `interlace`.
    fn rgba(w: usize, h: usize, px: &[[u8; 4]], interlace: bool) -> Vec<u8> {
        let passes: &[(usize, usize, usize, usize)] = if interlace {
            &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
        } else {
            &[(0, 0, 1, 1)]
        };
        let mut stream = Vec::new();
        let mut filter = 0;
        for &(x0, y0, dx, dy) in passes {
            let mut prev: Option<Vec<u8>> = None;
            for y in (y0..h).step_by(dy) {
                let raw: Vec<u8> = (x0..w).step_by(dx).flat_map(|x| px[y * w + x]).collect();
                let zero = vec![0; raw.len()];
                stream.extend(filtered(filter % 5, &raw, prev.as_deref().unwrap_or(&zero), 4));
                filter += 1;
                prev = Some(raw);
            }
        }
        png(w as u32, h as u32, 8, 6, u8::from(interlace), &[], &stream)
    }

    #[test]
    fn transparency_is_read_from_the_pixels() {
        // Varied colors (the filters change them), every alpha 255: a photo loses nothing.
        let mut px: Vec<[u8; 4]> = (0..81u8).map(|i| [i.wrapping_mul(37), 200 - i, i ^ 0x5a, 255]).collect();
        assert_eq!(transparent(&rgba(9, 9, &px, false)), Some(false));
        assert_eq!(transparent(&rgba(9, 9, &px, true)), Some(false));
        // One pixel below full opacity (in Adam7's last pass).
        px[9 + 1][3] = 254;
        assert_eq!(transparent(&rgba(9, 9, &px, false)), Some(true));
        assert_eq!(transparent(&rgba(9, 9, &px, true)), Some(true));
        // 16-bit RGBA: 0xFFFF is opaque.
        let row = |a: [u8; 2]| [&[0u8][..], &[1, 2, 3, 4, 5, 6], &[0xff, 0xff], &[7, 8, 9, 10, 11, 12], &a].concat();
        assert_eq!(transparent(&png(2, 1, 16, 6, 0, &[], &row([0xff, 0xff]))), Some(false));
        assert_eq!(transparent(&png(2, 1, 16, 6, 0, &[], &row([0xff, 0xfe]))), Some(true));
        // RGB: none, unless a color key; a palette: its alpha entries.
        assert_eq!(transparent(&png(1, 1, 8, 2, 0, &[], &[0, 1, 2, 3])), Some(false));
        assert_eq!(transparent(&png(1, 1, 8, 2, 0, &[(b"tRNS", &[0, 1, 0, 2, 0, 3])], &[0, 1, 2, 3])), Some(true));
        assert_eq!(transparent(&png(1, 1, 8, 3, 0, &[(b"tRNS", &[255, 0])], &[0, 0])), Some(true));
        assert_eq!(transparent(&png(1, 1, 8, 3, 0, &[(b"tRNS", &[255, 255])], &[0, 0])), Some(false));
        // Cut short: cannot tell.
        assert_eq!(transparent(&png(4, 4, 8, 6, 0, &[], &[0, 1, 2])), None);
        // WebP: the alpha flags; lossy without alpha.
        let webp = |chunk: &[u8; 4], data: &[u8]| [&b"RIFF\0\0\0\0WEBP"[..], chunk, &[10, 0, 0, 0], data].concat();
        assert_eq!(transparent(&webp(b"VP8X", &[0x10, 0, 0, 0])), Some(true));
        assert_eq!(transparent(&webp(b"VP8X", &[0x08, 0, 0, 0])), Some(false));
        assert_eq!(transparent(&webp(b"VP8L", &[0x2f, 0, 0, 0, 0x10])), Some(true));
        assert_eq!(transparent(&webp(b"VP8L", &[0x2f, 0, 0, 0, 0x00])), Some(false));
        assert_eq!(transparent(&webp(b"VP8 ", &[0; 10])), Some(false));
        // GIF: a graphic control extension with a transparent color.
        let gif = |packed: u8| {
            let head = b"GIF89a\x01\0\x01\0\0\0\0";
            let gce = [0x21, 0xf9, 4, packed, 0, 0, 0, 0];
            let image = [0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 1, 0x44, 0, 0x3b];
            [&head[..], &gce, &image].concat()
        };
        assert_eq!(transparent(&gif(1)), Some(true));
        assert_eq!(transparent(&gif(0)), Some(false));
        assert_eq!(transparent(&[0xff, 0xd8, 0xff, 0xe0]), Some(false));
        assert_eq!(transparent(b"not an image"), None);
    }

    #[test]
    fn photos_within_telegrams_limits_and_opaque() {
        let opaque = rgba(2, 2, &[[1, 2, 3, 255]; 4], false);
        assert_eq!(not_a_photo(&opaque), None);
        let clear = rgba(2, 2, &[[1, 2, 3, 0]; 4], false);
        assert!(not_a_photo(&clear).unwrap().starts_with("transparent"));
        // Nano Banana 3's 8K: 8192×8192 (only the header is read).
        let big = png(8192, 8192, 8, 2, 0, &[], &[]);
        assert!(not_a_photo(&big).unwrap().contains("10,000 pixels"));
        let narrow = png(100, 2100, 8, 2, 0, &[], &[]);
        assert!(not_a_photo(&narrow).unwrap().contains("1:20"));
        let heavy = vec![0u8; (10 << 20) + 1];
        assert!(not_a_photo(&heavy).unwrap().contains("10 MB"));
    }

    #[test]
    fn file_names_show_what_they_are() {
        assert_eq!(safe_filename("plot.png"), "plot.png");
        assert_eq!(safe_filename("报告 2026.pdf"), "报告 2026.pdf");
        // A right-to-left override would make `report<RLO>fdp.exe` read `reportexe.pdf`.
        assert_eq!(safe_filename("report\u{202E}fdp.exe"), "reportfdp.exe");
        assert_eq!(safe_filename("a\u{200B}b\u{2066}c\nd\te.txt"), "abcde.txt");
        assert_eq!(safe_filename("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(safe_filename(" \u{202E} "), "file");
        let long = format!("{}.pdf", "x".repeat(300));
        let short = safe_filename(&long);
        assert_eq!(short.chars().count(), 100);
        assert!(short.ends_with(".pdf"));
    }
}

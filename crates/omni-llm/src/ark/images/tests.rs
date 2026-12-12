//! Seedream tests: requests per model and option, the conversation rules,
//! responses (whole and streamed) written per Ark's documented shapes, cost,
//! and the HTTP path against a local fake server.

use std::time::Duration;

use base64::Engine as _;
use omni_core::content::{Part, Role};
use omni_core::trigger::OptionToken;
use omni_core::{BlobRef, Origin, Turn};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::chatstream::EventParser;
use crate::provider::Provider;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimage-bytes";
const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0jpeg-bytes";

struct Blobs(Vec<(BlobRef, Vec<u8>)>);

impl BlobLoader for Blobs {
    fn load<'a>(&'a self, r: &'a BlobRef) -> crate::BoxFuture<'a, anyhow::Result<Vec<u8>>> {
        let found = self.0.iter().find(|(b, _)| b == r).map(|(_, d)| d.clone());
        Box::pin(async move { found.ok_or_else(|| anyhow::anyhow!("no blob")) })
    }
}

fn blob(bytes: &[u8], mime: &str) -> (BlobRef, Vec<u8>) {
    (BlobRef::for_bytes(bytes, mime), bytes.to_vec())
}

fn ark_at(base: &str) -> crate::ark::Ark {
    crate::ark::Ark::new(ArkConfig {
        api_key: "k".into(),
        base_url: base.into(),
        connect_timeout: Duration::from_secs(1),
        idle_timeout: Duration::from_secs(5),
        max_tokens_cap: 65_536,
        cny_per_usd: 7.0,
    })
    .unwrap()
}

fn ark() -> crate::ark::Ark {
    ark_at(crate::ark::DEFAULT_BASE_URL)
}

fn flag(f: &str) -> OptionToken {
    OptionToken::Flag(f.into())
}

fn kv(k: &str, v: &str) -> OptionToken {
    OptionToken::KeyValue(k.into(), v.into())
}

fn input<'a>(model: &'a str, options: &'a [OptionToken], history: &'a [Turn]) -> CallInput<'a> {
    CallInput {
        model,
        options,
        history,
        session_id: Some("conv".into()),
        user: Some("u".repeat(64)),
        known_context: None,
        max_tokens_override: None,
    }
}

async fn prep_with(
    model: &str,
    options: &[OptionToken],
    history: &[Turn],
    blobs: &Blobs,
) -> Result<Prepared, LlmError> {
    ark().prepare(&input(model, options, history), &[], blobs).await
}

async fn prep(model: &str, options: &[OptionToken]) -> Prepared {
    prep_with(model, options, &[Turn::user_text("一只猫")], &Blobs(vec![])).await.unwrap()
}

async fn prep_err(model: &str, options: &[OptionToken]) -> String {
    prep_with(model, options, &[Turn::user_text("一只猫")], &Blobs(vec![])).await.unwrap_err().message
}

const S55: &str = "doubao-seedream-5-5-261028";
const PRO: &str = "doubao-seedream-5-0-pro-260628";
const FLASH: &str = "doubao-seedream-5-0-flash-260915";
const S40: &str = "doubao-seedream-4-0-260415";
/// The model 4.0's responses name (the other id Ark lists for it).
const S40_SERVED: &str = "doubao-seedream-4-0-20260415";

// ------------------------------------------------------------------ requests

#[tokio::test]
async fn defaults_are_arks_tier_without_watermark() {
    let p = prep(S55, &[]).await;
    assert_eq!(p.dialect, DIALECT);
    assert_eq!(p.url, "https://ark.cn-beijing.volces.com/api/v3/images/generations");
    assert_eq!(
        p.body,
        json!({
            "model": S55,
            "prompt": "一只猫",
            "size": "2K",
            "response_format": "b64_json",
            "output_format": "png",
            "watermark": false,
            "safety_identifier": "u".repeat(64),
        })
    );
    assert_eq!(p.settings, vec!["size 2K", "png", "no watermark"]);
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    // 5.5's 4K costs more than its default 2K: the note names the option (D79).
    assert_eq!(p.notes, ["image size is 2K by default, not the largest (4K); add +size=4K"]);
    assert_eq!(prep(S55, &[kv("ar", "16:9")]).await.notes.len(), 1, "a ratio alone keeps the default tier");
    assert!(prep(S55, &[kv("size", "1K")]).await.notes.is_empty(), "asked for");
    assert_eq!(p.max_tokens(), None);
    for model in [S55, PRO, FLASH, S40] {
        assert!(ark().knows(model), "{model}");
    }
    // 5.0 pro and flash: 2K is their largest.
    for model in [PRO, FLASH] {
        let p = prep(model, &[]).await;
        assert_eq!(p.body["size"], "2K", "{model}");
        assert_eq!(p.settings, vec!["size 2K", "png", "no watermark"], "{model}");
        assert!(p.warnings.is_empty() && p.notes.is_empty(), "{model}: {:?} {:?}", p.warnings, p.notes);
    }
    // 4.0: every size costs the same, so the largest (Ark's default is 2K); one image unless
    // n= asks, streamed, JPEG only (no output_format), safety_identifier although documented
    // for 5.x only (accepted, measured 2026-12-12).
    let p = prep(S40, &[]).await;
    assert_eq!(
        p.body,
        json!({
            "model": S40,
            "prompt": "一只猫",
            "size": "4K",
            "sequential_image_generation": "disabled",
            "stream": true,
            "response_format": "b64_json",
            "watermark": false,
            "safety_identifier": "u".repeat(64),
        })
    );
    assert_eq!(p.settings, vec!["size 4K", "no watermark"]);
    assert!(p.warnings.is_empty() && p.notes.is_empty(), "{:?} {:?}", p.warnings, p.notes);
}

#[tokio::test]
async fn sizes_and_ratios() {
    // Ark's tier × ratio table.
    assert_eq!(prep(S55, &[kv("ar", "16:9")]).await.body["size"], "2816x1584");
    assert_eq!(prep(S55, &[kv("size", "1K"), kv("ar", "3:4")]).await.body["size"], "864x1152");
    assert_eq!(prep(FLASH, &[kv("size", "1K"), kv("ar", "16:9")]).await.body["size"], "1424x800");
    assert_eq!(prep(PRO, &[kv("ar", "21:9")]).await.body["size"], "3136x1344");
    let p = prep(PRO, &[kv("size", "1K")]).await;
    assert_eq!((p.body["size"].as_str(), p.settings[0].as_str()), (Some("1K"), "size 1K"));
    let p = prep(S55, &[kv("ar", "9:16")]).await;
    assert_eq!(p.settings[0], "size 1584x2816 (2K 9:16)");
    assert_eq!(p.applied[0].source, "option");
    // Other ratios: the exact ratio at the tier's pixel count.
    assert_eq!(prep(S55, &[kv("ar", "5:4")]).await.body["size"], "2285x1828");
    assert_eq!(prep(S55, &[kv("ar", "10:8")]).await.body["size"], "2285x1828", "reduced first");
    assert_eq!(prep(S55, &[kv("ar", "1:4")]).await.body["size"], "1024x4096");
    // Outside what Ark takes.
    assert!(prep_err(S55, &[kv("ar", "1:20")]).await.contains("1:16 to 16:1"));
    assert!(prep_err(S55, &[kv("ar", "99999999999999:99999999999998")]).await.contains("smaller numbers"));
    for model in [PRO, FLASH] {
        let e = prep_err(model, &[kv("size", "4K")]).await;
        assert!(e.contains("sizes: 1K, 2K"), "{model}: {e}");
    }
    assert_eq!(dimensions(spec(S55).unwrap(), "1.5K", "16:9"), Ok((2048, 1152)));

    // 5.5's 4K: the largest explicit size of the ratio within 8,294,400 pixels (measured
    // 2026-12-12: 3840x2160 came back at that size, 3324x2493 was taken too); without ar= and
    // without a reference image, 1:1, which the reply notes.
    let p = prep(S55, &[kv("size", "4K")]).await;
    assert_eq!(p.body["size"], "2880x2880");
    assert_eq!(p.settings[0], "size 2880x2880 (4K 1:1)");
    assert_eq!(p.notes, ["size 4K is 2880x2880, aspect ratio 1:1 (no reference image); add +ar= for another"]);
    assert!(prep(S55, &[kv("size", "4K"), kv("ar", "1:1")]).await.notes.is_empty(), "asked for");
    let at = |r: &'static str| async move { prep(S55, &[kv("size", "4K"), kv("ar", r)]).await.body["size"].clone() };
    assert_eq!(at("16:9").await, "3840x2160");
    assert_eq!(at("9:16").await, "2160x3840");
    assert_eq!(at("4:3").await, "3324x2493");
    assert_eq!(at("21:9").await, "4396x1884");
    assert_eq!(at("1:16").await, "720x11520");
    // A ratio of large numbers: its sides rounded down when the exact ratio is much smaller.
    assert_eq!(at("1000:999").await, "2880x2878");
    let s55 = spec(S55).unwrap();
    for r in ["16:9", "4:3", "3:2", "21:9", "5:4", "1:16", "16:1", "1000:999", "7:5"] {
        let (w, h) = largest(s55, r).unwrap();
        assert!(u64::from(w) * u64::from(h) <= 8_294_400, "{r}: {w}x{h}");
        assert!(u64::from(w) * u64::from(h) > 8_200_000, "{r}: {w}x{h}");
    }

    // 4.0: Ark's 1K / 2K / 4K table, and computed sizes at the tier's pixels.
    assert_eq!(prep(S40, &[kv("ar", "16:9")]).await.body["size"], "5504x3040");
    assert_eq!(prep(S40, &[kv("size", "1K"), kv("ar", "16:9")]).await.body["size"], "1280x720");
    assert_eq!(prep(S40, &[kv("size", "2K"), kv("ar", "21:9")]).await.body["size"], "3136x1344");
    assert_eq!(prep(S40, &[kv("ar", "5:4")]).await.body["size"], "4575x3660");
    assert_eq!(prep(S40, &[kv("size", "1K")]).await.body["size"], "1K");
}

/// Image headers with the given size, as Ark's reference formats write them.
mod headers {
    pub fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend(b"\x08\x02\0\0\0rest");
        b
    }
    /// APP0 and a DHT segment, fill bytes, then a progressive frame header (SOF2).
    pub fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        b.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        b.extend([0xFF, 0xC4, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xC2, 0x00, 0x11, 0x08]);
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend([0x03, 0x01, 0x22, 0x00]);
        b
    }
    pub fn gif(w: u16, h: u16) -> Vec<u8> {
        let mut b = b"GIF89a".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend([0xF7, 0, 0]);
        b
    }
    /// BITMAPINFOHEADER, rows top-down (a negative height).
    pub fn bmp(w: i32, h: i32) -> Vec<u8> {
        let mut b = b"BM".to_vec();
        b.extend([0u8; 12]);
        b.extend(40u32.to_le_bytes());
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b
    }
    pub fn bmp_core(w: u16, h: u16) -> Vec<u8> {
        let mut b = b"BM".to_vec();
        b.extend([0u8; 12]);
        b.extend(12u32.to_le_bytes());
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b
    }
    fn webp(chunk: &[u8], data: &[u8]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WEBP".to_vec();
        b.extend(chunk);
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        b
    }
    pub fn webp_lossy(w: u16, h: u16) -> Vec<u8> {
        let mut d = vec![0x30, 0x01, 0x00, 0x9D, 0x01, 0x2A];
        d.extend(w.to_le_bytes());
        d.extend(h.to_le_bytes());
        webp(b"VP8 ", &d)
    }
    pub fn webp_lossless(w: u32, h: u32) -> Vec<u8> {
        let mut d = vec![0x2F];
        d.extend(((w - 1) | (h - 1) << 14).to_le_bytes());
        webp(b"VP8L", &d)
    }
    pub fn webp_extended(w: u32, h: u32) -> Vec<u8> {
        let mut d = vec![0x10, 0, 0, 0];
        d.extend(&(w - 1).to_le_bytes()[..3]);
        d.extend(&(h - 1).to_le_bytes()[..3]);
        webp(b"VP8X", &d)
    }
}

#[test]
fn image_sizes_from_headers() {
    use headers::*;
    assert_eq!(image_dims(&png(1600, 900)), Some((1600, 900)));
    assert_eq!(image_dims(&jpeg(4000, 3000)), Some((4000, 3000)));
    assert_eq!(image_dims(&gif(100, 2000)), Some((100, 2000)));
    assert_eq!(image_dims(&bmp(640, -480)), Some((640, 480)));
    assert_eq!(image_dims(&bmp(640, 480)), Some((640, 480)));
    assert_eq!(image_dims(&bmp_core(320, 240)), Some((320, 240)));
    assert_eq!(image_dims(&webp_lossy(1920, 1080)), Some((1920, 1080)));
    assert_eq!(image_dims(&webp_lossless(1000, 500)), Some((1000, 500)));
    assert_eq!(image_dims(&webp_extended(4000, 3000)), Some((4000, 3000)));
    // Unknown formats, cut headers and empty sizes.
    assert_eq!(image_dims(PNG), None);
    assert_eq!(image_dims(JPEG), None);
    assert_eq!(image_dims(&jpeg(4000, 3000)[..30]), None);
    assert_eq!(image_dims(&png(0, 900)), None);
    assert_eq!(image_dims(b"II*\0tiff"), None);
    assert_eq!(image_dims(b""), None);
}

/// 5.5's 4K without `ar=` (the owner's rule): the first reference image's
/// aspect ratio, else 1:1, and the reply says which.
#[tokio::test]
async fn four_k_follows_the_first_reference_image() {
    let wide = blob(&headers::png(1600, 900), "image/png");
    let photo = blob(&headers::jpeg(4000, 3000), "image/jpeg");
    let strip = blob(&headers::gif(100, 2000), "image/gif");
    let fake = blob(PNG, "image/png");
    let blobs = Blobs(vec![wide.clone(), photo.clone(), strip.clone(), fake.clone()]);
    let image = |b: &(BlobRef, Vec<u8>)| Part::Image {
        blob: b.0.clone(),
        filename: None,
        generated: false,
        dims: None,
        thought: false,
    };
    let ask = |parts: Vec<Part>| {
        let mut all = vec![Part::text("换成雪景")];
        all.extend(parts);
        vec![Turn { role: Role::User, origin: Origin::Live, parts: all, native: None }]
    };
    let four_k = [kv("size", "4K")];
    // The first image's ratio, whatever comes after it.
    let p = prep_with(S55, &four_k, &ask(vec![image(&wide), image(&photo)]), &blobs).await.unwrap();
    assert_eq!(p.body["size"], "3840x2160");
    assert_eq!(p.settings[0], "size 3840x2160 (4K 16:9)");
    assert_eq!(
        p.notes,
        ["size 4K is 3840x2160, aspect ratio 16:9 (the first reference image's, 1600x900); add +ar= for another"]
    );
    // An image sent as a file.
    let file = Part::File { blob: photo.0.clone(), filename: Some("p.jpg".into()), generated: false };
    let p = prep_with(S55, &four_k, &ask(vec![file]), &blobs).await.unwrap();
    assert_eq!(p.body["size"], "3324x2493");
    assert!(p.notes[0].contains("aspect ratio 4:3 (the first reference image's, 4000x3000)"), "{:?}", p.notes);
    // The image of the replied-to answer comes first; its known size is used.
    let answer = Turn {
        role: Role::Assistant,
        origin: Origin::Live,
        parts: vec![Part::Image {
            blob: fake.0.clone(),
            filename: None,
            generated: true,
            dims: Some((1152, 2048)),
            thought: false,
        }],
        native: None,
    };
    let history = vec![Turn::user_text("画一只猫"), answer, ask(vec![image(&wide)]).remove(0)];
    let p = prep_with(S55, &four_k, &history, &blobs).await.unwrap();
    assert_eq!(p.body["size"], "2160x3840");
    assert!(p.notes[0].contains("aspect ratio 9:16 (the first reference image's, 1152x2048)"), "{:?}", p.notes);
    // Its size unknown, or a ratio Ark does not take: 1:1, and why.
    let p = prep_with(S55, &four_k, &ask(vec![image(&fake), image(&wide)]), &blobs).await.unwrap();
    assert_eq!(p.body["size"], "2880x2880");
    assert_eq!(
        p.notes,
        ["size 4K is 2880x2880, aspect ratio 1:1 (the first reference image's size is unknown); add +ar= for another"]
    );
    let p = prep_with(S55, &four_k, &ask(vec![image(&strip)]), &blobs).await.unwrap();
    assert_eq!(p.body["size"], "2880x2880");
    assert!(
        p.notes[0].contains("(the first reference image, 100x2000, is outside Ark's 1:16 to 16:1)"),
        "{:?}",
        p.notes
    );
    // ar= decides, with no note; the other sizes keep Ark's choice of shape.
    let p = prep_with(S55, &[kv("size", "4K"), kv("ar", "9:16")], &ask(vec![image(&wide)]), &blobs).await.unwrap();
    assert_eq!(p.body["size"], "2160x3840");
    assert!(p.notes.is_empty(), "{:?}", p.notes);
    let p = prep_with(S55, &[kv("size", "2K")], &ask(vec![image(&wide)]), &blobs).await.unwrap();
    assert_eq!(p.body["size"], "2K");
    assert!(p.notes.is_empty(), "{:?}", p.notes);
}

#[tokio::test]
async fn groups_background_quality_and_refused_options() {
    // One image per request on 5.x; image groups on 4.0.
    for model in [S55, PRO, FLASH] {
        let e = prep_err(model, &[kv("n", "2")]).await;
        assert!(e.contains("(`n=`)"), "{model}: {e}");
    }
    let p = prep(S40, &[kv("n", "4")]).await;
    assert_eq!(p.body["sequential_image_generation"], "auto");
    assert_eq!(p.body["sequential_image_generation_options"], json!({"max_images": 4}));
    assert_eq!(p.body["stream"], true);
    assert!(p.settings.contains(&"image group: up to 4 images".to_string()), "{:?}", p.settings);
    assert!(p.applied.iter().any(|a| a.source == "option" && a.patch["sequential_image_generation"] == "auto"));
    assert_eq!(prep(S40, &[kv("n", "1")]).await.body["sequential_image_generation"], "disabled");
    assert!(prep_err(S40, &[kv("n", "16")]).await.contains("at most 15"));
    // 4.0: no background, JPEG only; prompt optimization standard or fast.
    assert!(prep_err(S40, &[kv("bg", "opaque")]).await.contains("(`bg=`)"));
    let p = prep(S40, &[kv("q", "fast")]).await;
    assert_eq!(p.body["optimize_prompt_options"], json!({"mode": "fast"}));
    assert!(p.body.get("output_format").is_none());

    let p = prep(PRO, &[kv("bg", "transparent"), kv("q", "fast")]).await;
    assert_eq!(p.body["background"], "transparent");
    assert_eq!(p.body["optimize_prompt_options"], json!({"mode": "fast"}));
    assert!(p.settings.contains(&"background transparent".to_string()));
    assert!(p.settings.contains(&"prompt optimization fast".to_string()));
    assert_eq!(prep(S55, &[kv("bg", "auto")]).await.body["background"], "auto");
    let e = prep_err(PRO, &[kv("bg", "auto")]).await;
    assert!(e.contains("backgrounds: transparent, opaque"), "{e}");
    let e = prep_err(S55, &[kv("q", "fast")]).await;
    assert!(e.contains("modes: standard"), "{e}");
    let e = prep_err(FLASH, &[kv("q", "fast")]).await;
    assert!(e.contains("modes: standard"), "{e}");

    // No model in the table searches the web.
    for model in [S55, PRO, FLASH, S40] {
        let e = prep_err(model, &[flag("s")]).await;
        assert!(e.contains("has no web search (`+s`) on Ark's image API"), "{model}: {e}");
    }
    assert!(prep_err(S55, &[flag("i")]).await.contains("draws without `+i`"));
    assert!(prep_err(S55, &[flag("c")]).await.contains("has no code execution"));
    assert!(prep_err(S55, &[kv("e", "high")]).await.contains("reasoning effort"));
    assert!(prep_err(S55, &[kv("p", "x")]).await.contains("`p=`"));
    assert!(prep_err(S55, &[kv("tier", "flex")]).await.contains("service tiers"));
    assert!(prep_err(S55, &[kv("sec", "5")]).await.contains("(`sec=`)"));
}

fn generated(blob: BlobRef) -> Part {
    Part::Image { blob, filename: None, generated: true, dims: Some((2048, 2048)), thought: false }
}

#[tokio::test]
async fn replies_edit_the_generated_images() {
    let out = blob(PNG, "image/png");
    let draft = blob(b"draft", "image/png");
    let photo = blob(JPEG, "image/jpeg");
    let blobs = Blobs(vec![out.clone(), draft.clone(), photo.clone()]);
    let answer = Turn {
        role: Role::Assistant,
        origin: Origin::Live,
        parts: vec![
            Part::Image { blob: draft.0.clone(), filename: None, generated: true, dims: None, thought: true },
            generated(out.0.clone()),
        ],
        native: None,
    };
    let reply = Turn {
        role: Role::User,
        origin: Origin::Live,
        parts: vec![
            Part::text("改成蓝色"),
            Part::Image { blob: photo.0.clone(), filename: None, generated: false, dims: None, thought: false },
            Part::text("加一顶帽子"),
        ],
        native: None,
    };
    let history = vec![Turn::user_text("画一只猫"), answer, reply];
    let p = prep_with(S55, &[], &history, &blobs).await.unwrap();
    // The replied-to image first (the draft made while thinking is not an answer), then the attached one.
    assert_eq!(
        p.body["image"],
        json!([
            format!("data:image/png;base64,{}", crate::provider::b64(PNG)),
            format!("data:image/jpeg;base64,{}", crate::provider::b64(JPEG)),
        ])
    );
    assert_eq!(p.body["prompt"], "改成蓝色\n加一顶帽子");
    assert!(p.settings.contains(&"editing the replied-to image + 1 reference image".to_string()), "{:?}", p.settings);
    // Editing is what is sent: no note about the conversation (only 5.5's default-size one).
    assert_eq!(p.notes, ["image size is 2K by default, not the largest (4K); add +size=4K"]);
    // A new request: only its own images.
    let fresh = vec![Turn {
        role: Role::User,
        origin: Origin::Live,
        parts: vec![
            Part::File { blob: photo.0.clone(), filename: Some("p.jpg".into()), generated: false },
            Part::text("变成油画"),
        ],
        native: None,
    }];
    let p = prep_with(S55, &[], &fresh, &blobs).await.unwrap();
    assert_eq!(p.body["image"], json!(format!("data:image/jpeg;base64,{}", crate::provider::b64(JPEG))));
    assert!(p.settings.contains(&"1 reference image".to_string()));
    // Switched here from a chat answer (no images to edit): one prompt per request, so the
    // conversation would be ignored, which is refused.
    let switched = vec![Turn::user_text("讲个故事"), Turn::assistant_text("从前……"), Turn::user_text("画出来")];
    let e = prep_with(S55, &[], &switched, &blobs).await.unwrap_err();
    assert_eq!(
        e.message,
        format!(
            "`{S55}` takes one prompt, not a conversation: reply to an image it generated to edit it, or start a new \
             message"
        )
    );
}

#[tokio::test]
async fn inputs_the_api_does_not_take() {
    let none = Blobs(vec![]);
    let system = vec![
        Turn { role: Role::System, origin: Origin::Synthetic, parts: vec![Part::text("你是画家")], native: None },
        Turn::user_text("画猫"),
    ];
    assert!(prep_with(S55, &[], &system, &none).await.unwrap_err().message.contains("no system prompt"));
    let pdf = blob(b"%PDF", "application/pdf");
    let doc = vec![Turn {
        role: Role::User,
        origin: Origin::Live,
        parts: vec![
            Part::text("x"),
            Part::File { blob: pdf.0.clone(), filename: Some("a.pdf".into()), generated: false },
        ],
        native: None,
    }];
    let e = prep_with(S55, &[], &doc, &Blobs(vec![pdf])).await.unwrap_err();
    assert!(e.message.contains("text and images only"), "{e}");
    let here = vec![Turn {
        role: Role::User,
        origin: Origin::Live,
        parts: vec![
            Part::text("x"),
            Part::Location { latitude: 1.0, longitude: 2.0, accuracy_m: None, title: None, address: None },
        ],
        native: None,
    }];
    assert!(prep_with(S55, &[], &here, &none).await.unwrap_err().message.contains("location"));
    let photo = blob(JPEG, "image/jpeg");
    let silent = vec![Turn {
        role: Role::User,
        origin: Origin::Live,
        parts: vec![Part::Image {
            blob: photo.0.clone(),
            filename: None,
            generated: false,
            dims: None,
            thought: false,
        }],
        native: None,
    }];
    let blobs = Blobs(vec![photo.clone()]);
    assert!(prep_with(S55, &[], &silent, &blobs).await.unwrap_err().message.contains("needs a prompt"));
    // At most 10 reference images.
    let many = |n: usize| {
        let mut parts = vec![Part::text("x")];
        parts.extend((0..n).map(|_| Part::Image {
            blob: photo.0.clone(),
            filename: None,
            generated: false,
            dims: None,
            thought: false,
        }));
        vec![Turn { role: Role::User, origin: Origin::Live, parts, native: None }]
    };
    let e = prep_with(S55, &[], &many(11), &blobs).await.unwrap_err();
    assert!(e.message.contains("at most 10 reference images"), "{e}");
    let p = prep_with(S55, &[], &many(10), &blobs).await.unwrap();
    assert!(p.settings.contains(&"10 reference images".to_string()), "{:?}", p.settings);
    // 4.0: up to 14, and references + images of a group at most 15.
    assert!(prep_with(S40, &[], &many(14), &blobs).await.is_ok());
    let e = prep_with(S40, &[], &many(15), &blobs).await.unwrap_err();
    assert!(e.message.contains("at most 14 reference images"), "{e}");
    let e = prep_with(S40, &[kv("n", "3")], &many(13), &blobs).await.unwrap_err();
    assert!(e.message.contains("can be at most 2"), "{e}");
    assert!(prep_with(S40, &[kv("n", "2")], &many(13), &blobs).await.is_ok());
}

#[tokio::test]
async fn ids_outside_the_table() {
    // Newer ids, the retired models (5.0 lite, 4.5, 4.0 250828) and the other id Ark lists
    // for 4.0 (the table has the dated one Ark names first): not supported, with or without
    // options.
    for id in [
        S40_SERVED,
        "doubao-seedream-9-0-261231",
        "doubao-seedream-5-0-260128",
        "doubao-seedream-5-0-lite-260128",
        "doubao-seedream-4-5-251128",
        "doubao-seedream-4-0-250828",
    ] {
        assert!(!ark().knows(id), "{id}");
        for options in [&[][..], &[kv("ar", "16:9")]] {
            assert_eq!(
                prep_err(id, options).await,
                format!(
                    "`{id}` is not in the bot's Volcengine Ark model table (its price is unknown), so it is not supported"
                )
            );
        }
    }
    // Chat models still go to the Chat API.
    let p = prep("doubao-seed-2-1-pro-260915", &[]).await;
    assert_eq!(p.dialect, crate::ark::DIALECT);
}

// ------------------------------------------------------------------ responses

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn parser_for(model: &str, body: Value) -> Parser {
    let p = Prepared {
        dialect: DIALECT,
        model: model.into(),
        url: String::new(),
        body,
        applied: vec![],
        warnings: vec![],
        notes: vec![],
        show_debug: false,
        auto_max_tokens: None,
        long_decode: false,
        settings: vec![],
    };
    Parser::new(&p, 7.0)
}

fn usages(evs: &[StreamEvent]) -> Vec<&Usage> {
    evs.iter().filter_map(|e| if let StreamEvent::Usage(u) = e { Some(u) } else { None }).collect()
}

#[test]
fn a_whole_response() {
    // The shape of Ark's 图生图 example (with b64_json).
    let v = json!({
        "model": S55,
        "created": 1757323224,
        "data": [{"b64_json": b64(PNG), "size": "2048x2048", "output_format": "png", "background": "opaque"}],
        "usage": {"generated_images": 1, "input_images": 1, "output_tokens": 16384, "total_tokens": 16384}
    });
    let mut p = parser_for(S55, json!({"image": "data:image/png;base64,x", "output_format": "png"}));
    let evs = p.response(&v).unwrap();
    assert!(matches!(&evs[0], StreamEvent::Meta { model: Some(m), .. } if m == S55));
    assert_eq!(evs[1], StreamEvent::Image { data: PNG.to_vec(), mime: "image/png".into() });
    let u = usages(&evs)[0];
    // ¥0.05 input + ¥0.23 for a 4.19M-pixel image, at 7 CNY/USD.
    assert!((u.cost_usd.unwrap() - 0.28 / 7.0).abs() < 1e-12, "{:?}", u.cost_usd);
    assert_eq!((u.output_tokens, u.input_tokens), (Some(16384), None));
    assert_eq!(u.cost_source, CostSource::Estimated);
    assert_eq!(evs.last(), Some(&StreamEvent::Finish { reason: Some("stop".into()), native: None }));
    assert!(p.failure().is_none());
    // The replay payload keeps everything but the image data.
    let n = p.native_payload();
    assert_eq!(n["data"], json!([{"size": "2048x2048", "output_format": "png", "background": "opaque"}]));
    assert_eq!(n["usage"]["generated_images"], 1);

    // Ark's top-level error when nothing was generated.
    let mut p = parser_for(S55, json!({}));
    let e = p
        .response(&json!({"error": {"code": "OutputImageSensitiveContentDetected", "message": "The request failed because the output image may contain sensitive information."}}))
        .unwrap_err();
    assert_eq!((e.kind, e.retry), (ErrorKind::InBand, Retry::Never));
    assert_eq!(e.error_type.as_deref(), Some("OutputImageSensitiveContentDetected"));
}

#[test]
fn a_streamed_group_with_a_failed_image() {
    // Ark's 流式输出 example (b64_json) from 4.0, which names itself by its other id, with
    // one image refused by moderation.
    let evs_in = [
        json!({"type": "image_generation.partial_succeeded", "model": S40_SERVED, "created": 1757396757, "image_index": 0, "b64_json": b64(JPEG), "size": "2496x1664"}),
        json!({"type": "image_generation.partial_failed", "model": S40_SERVED, "created": 1757396785, "image_index": 1,
               "error": {"code": "OutputImageSensitiveContentDetected", "message": "The request failed because the output image may contain sensitive information."}}),
        json!({"type": "image_generation.partial_succeeded", "model": S40_SERVED, "created": 1757396825, "image_index": 2, "b64_json": b64(JPEG), "size": "2496×1664"}),
        json!({"type": "image_generation.completed", "model": S40_SERVED, "created": 1757396825,
               "usage": {"generated_images": 2, "output_tokens": 32448, "total_tokens": 32448}}),
    ];
    let mut p = parser_for(S40, json!({"stream": true}));
    let mut evs = Vec::new();
    for v in &evs_in {
        let name = v["type"].as_str().map(str::to_string);
        evs.extend(p.event(name.as_deref(), v).unwrap());
    }
    assert!(p.finished());
    assert!(matches!(&evs[0], StreamEvent::Meta { model: Some(m), .. } if m == S40_SERVED));
    let images = evs.iter().filter(|e| matches!(e, StreamEvent::Image { mime, .. } if mime == "image/jpeg")).count();
    assert_eq!(images, 2);
    assert!(evs.iter().any(|e| matches!(e, StreamEvent::Notice(n)
        if n.starts_with("image 2 of the group was not generated: OutputImageSensitiveContentDetected"))));
    // Two images at ¥0.20 each.
    assert!((usages(&evs)[0].cost_usd.unwrap() - 0.4 / 7.0).abs() < 1e-12);
    assert!(p.failure().is_none(), "the other images are kept");
    assert_eq!(p.native_payload()["data"].as_array().unwrap().len(), 3);

    // Every image refused: a content-filter failure with Ark's errors.
    let mut p = parser_for(S40, json!({"stream": true}));
    p.event(None, &evs_in[1]).unwrap();
    let evs = p
        .event(None, &json!({"type": "image_generation.completed", "model": S40_SERVED, "usage": {"generated_images": 0, "output_tokens": 0, "total_tokens": 0}}))
        .unwrap();
    assert!(evs.contains(&StreamEvent::Finish {
        reason: Some("content_filter".into()),
        native: Some("OutputImageSensitiveContentDetected".into())
    }));
    let e = p.failure().unwrap();
    assert!(e.message.starts_with("OutputImageSensitiveContentDetected: "), "{e}");
    assert_eq!(e.retry, Retry::Never);
    assert_eq!(usages(&evs)[0].cost_usd, Some(0.0));

    // An error event.
    let mut p = parser_for(S40, json!({"stream": true}));
    let e = p
        .event(Some("error"), &json!({"error": {"code": "ModelAccountIpmRateLimitExceeded", "message": "IPM (Images Per Minute) limit of the model is exceeded."}}))
        .unwrap_err();
    assert_eq!(e.retry, Retry::After(20));
}

#[test]
fn prices_by_pixels_and_inputs() {
    let pro = spec(PRO).unwrap();
    assert!((cost_cny(pro, 0, &[(1536, 1536)], 1) - 0.30).abs() < 1e-12);
    assert!((cost_cny(pro, 0, &[(2048, 2048)], 1) - 0.60).abs() < 1e-12);
    // The first input image is free, then ¥0.02 each.
    assert!((cost_cny(pro, 3, &[(1536, 1536)], 1) - 0.34).abs() < 1e-12);
    let s55 = spec(S55).unwrap();
    assert!((cost_cny(s55, 2, &[(1424, 800)], 1) - 0.23).abs() < 1e-12);
    // 5.5: ¥0.13 up to 2.61M pixels, ¥0.23 up to 4.63M (2K), ¥0.52 above (up to 8.30M: 4K).
    assert!((cost_cny(s55, 0, &[(2048, 2048)], 1) - 0.23).abs() < 1e-12);
    assert!((cost_cny(s55, 0, &[(2150, 2150)], 1) - 0.23).abs() < 1e-12, "4,622,500 pixels");
    assert!((cost_cny(s55, 0, &[(3840, 2160)], 1) - 0.52).abs() < 1e-12);
    assert!((cost_cny(s55, 1, &[(2880, 2880)], 1) - 0.57).abs() < 1e-12);
    // Generated images without a reported size: the highest price.
    assert!((cost_cny(s55, 0, &[], 1) - 0.52).abs() < 1e-12);
    // 4.0: ¥0.20 at every size, input images free.
    let s40 = spec(S40).unwrap();
    assert!((cost_cny(s40, 3, &[(4096, 4096), (1024, 1024)], 2) - 0.40).abs() < 1e-12);
    // 5.0 flash: one price for every size, input images free.
    let flash = spec(FLASH).unwrap();
    assert!((cost_cny(flash, 3, &[(2048, 2048)], 1) - 0.12).abs() < 1e-12);
    assert_eq!(cost_cny(flash, 5, &[], 0), 0.0);
}

// ------------------------------------------------------------------ HTTP (local fake server)

async fn serve(status: u16, ctype: &str, body: String) -> (String, tokio::task::JoinHandle<(String, Value)>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api/v3", listener.local_addr().unwrap());
    let ctype = ctype.to_string();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let (mut buf, mut tmp) = (Vec::new(), vec![0u8; 65536]);
        let (head, sent) = loop {
            let n = sock.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0usize);
                while buf.len() < pos + 4 + len {
                    let n = sock.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                }
                break (head, serde_json::from_slice(&buf[pos + 4..pos + 4 + len]).unwrap_or(Value::Null));
            }
        };
        let resp = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: {ctype}\r\nx-request-id: req-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        let _ = sock.shutdown().await;
        (head, sent)
    });
    (base, server)
}

async fn exchange(
    status: u16,
    ctype: &str,
    body: String,
    model: &str,
    options: &[OptionToken],
) -> (Result<Value, LlmError>, CallOutcome, Vec<StreamEvent>, String, Value) {
    let (base, server) = serve(status, ctype, body).await;
    let a = ark_at(&base);
    let h = vec![Turn::user_text("一只猫")];
    let p = a.prepare(&input(model, options, &h), &[], &Blobs(vec![])).await.unwrap();
    let mut evs = Vec::new();
    let (r, o) = a.stream(&p, &mut |e: StreamEvent| evs.push(e), &crate::NullObserver, &CancellationToken::new()).await;
    let (head, sent) = server.await.unwrap();
    assert_eq!(sent, p.body);
    (r, o, evs, head, sent)
}

#[tokio::test]
async fn end_to_end_whole_and_streamed() {
    let body = json!({
        "model": S55, "created": 1757321139,
        "data": [{"b64_json": b64(PNG), "size": "1424x800"}],
        "usage": {"generated_images": 1, "output_tokens": 4450, "total_tokens": 4450}
    })
    .to_string();
    let (r, outcome, evs, head, _) =
        exchange(200, "application/json", body, S55, &[kv("size", "1K"), kv("ar", "16:9")]).await;
    assert!(head.starts_with("POST /api/v3/images/generations HTTP/1.1"), "{head}");
    assert!(head.to_ascii_lowercase().contains("authorization: bearer k"), "{head}");
    assert_eq!(outcome.upstream_id.as_deref(), Some("req-1"));
    assert_eq!(r.unwrap()["usage"]["generated_images"], 1);
    assert!(evs.iter().any(|e| matches!(e, StreamEvent::Image { data, .. } if data == PNG)));
    assert!((usages(&evs)[0].cost_usd.unwrap() - 0.13 / 7.0).abs() < 1e-12);

    // 4.0 streams (4K, one image unless n= asks).
    let sse: String = [
        json!({"type": "image_generation.partial_succeeded", "model": S40_SERVED, "created": 1, "image_index": 0, "b64_json": b64(JPEG), "size": "4096x4096"}),
        json!({"type": "image_generation.completed", "model": S40_SERVED, "created": 2, "usage": {"generated_images": 1, "output_tokens": 65536, "total_tokens": 65536}}),
    ]
    .iter()
    .map(|v| format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap()))
    .chain(std::iter::once("data: [DONE]\n\n".to_string()))
    .collect();
    let (r, _, evs, _, sent) = exchange(200, "text/event-stream", sse, S40, &[]).await;
    assert_eq!((sent["stream"].clone(), sent["size"].clone()), (json!(true), json!("4K")));
    assert_eq!(r.unwrap()["model"], S40_SERVED);
    assert!(evs.iter().any(|e| matches!(e, StreamEvent::Image { mime, .. } if mime == "image/jpeg")));
    assert!((usages(&evs)[0].cost_usd.unwrap() - 0.20 / 7.0).abs() < 1e-12);

    // An HTTP error, verbatim and classified.
    let err = r#"{"error":{"code":"InputTextSensitiveContentDetected","message":"The request failed because the input text may contain sensitive information.","param":"","type":"BadRequest"}}"#;
    let (r, _, _, _, _) = exchange(400, "application/json", err.into(), S55, &[]).await;
    let e = r.unwrap_err();
    assert_eq!((e.kind, e.status, e.retry), (ErrorKind::Http, Some(400), Retry::Never));
    assert_eq!(e.details.unwrap(), serde_json::from_str::<Value>(err).unwrap());
}

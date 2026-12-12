//! Alibaba Model Studio's video models (DashScope, China (Beijing)): a bare
//! HappyWan, HappyHorse or Wan video id is DashScope's asynchronous video API,
//! `POST {root}/api/v1/services/aigc/video-generation/video-synthesis` with
//! `X-DashScope-Async: enable` ("HTTP请求只支持异步"), then `GET
//! {root}/api/v1/tasks/{task_id}`. No chat model makes videos. Spec:
//! help.aliyun.com/zh/model-studio as fetched 2026-11-13 (HappyWan and the
//! retirements 2026-12-12): `video-generate-edit-model`, the model pages
//! (`happywan`, `happywan-prime`, `happyhorse-1-1-t2v` …: Beijing prices,
//! providers), the API references `happywan-video-generation-api-reference`,
//! `happyhorse-{text,image,reference}-to-video-api-reference`,
//! `wan3-video-generation-api-reference` (and its guide),
//! `image-to-video-general-api-reference`, `legacy-image-to-video-…`,
//! `manage-asynchronous-tasks`, `error-code`, `model-depreciation`. HappyWan's
//! reference names only the workspace domain (`{WorkspaceId}.cn-beijing.
//! maas.aliyuncs.com`), but a task on `dashscope.aliyuncs.com` succeeded
//! (2026-12-12): no domain check.
//!
//! **Models** ([`MODELS`]; all first-party, "推理服务供应商为阿里云百炼"):
//! `happywan` (Alibaba's first recommendation: "优先推荐使用happywan") and
//! `happywan-prime` ("任务完成速度更快，能力与标准版对齐"): one model for text,
//! first / last / first and last frames, references (up to 50 images, 10
//! videos and 10 audio clips), edits and extensions of a video; 480P–1080P,
//! 2–45 s, audio switch. HappyHorse 1.1 (`-t2v`, `-i2v` first frame, `-r2v`
//! 1–9 reference images; 480P–1080P, 3–15 s, with audio); `wan3.0-video` and
//! `-prime` (all-in-one, and a web page; 480P–1080P, 2–30 s, audio switch);
//! `wan2.7-i2v` (first / last frame and continuing a video; 720P / 1080P);
//! `wan2.6-i2v` on the older protocol (`img_url`). Undated ids only. HappyHorse
//! 1.0, Wan 2.7 t2v / r2v / videoedit, the other Wan 2.6 ids, Wan 2.5, 2.2
//! and 2.1 go offline on 2027-03-01 (no new purchases from 2026-12-30;
//! wan2.6-i2v only in US Virginia) and are not offered, nor are the VACE,
//! character animation, speech-to-video, lip-sync and style models (they need
//! input videos or audio by URL, and options the bot has not).
//!
//! **Modes, from the inputs** (one prompt per task, as in [`super::images`]:
//! the new message's text, images and (HappyWan) audio; a reply to a
//! generated answer uses what it made, first). Images and audio go as base64
//! data URLs; DashScope takes videos only as URLs (public, or uploaded to its
//! temporary storage, which the bot does not use), so the only video is the
//! one of an Alibaba answer replied to while its URL lives (24 hours).
//! - The model id picks the task where the models are separate (HappyHorse
//!   t2v, i2v, r2v). Wan 2.7 i2v: one image is the first frame, two the first
//!   and last frames, a video replied to is continued (`first_clip`, with an
//!   image as its last frame).
//! - `happywan` and `wan3.0-video`: text only is text-to-video; one image the
//!   first frame, two the first and last frames, three or more (or a prompt
//!   naming them, "图1", "[Image 1]") references; a video replied to (and on
//!   HappyWan any audio: WAV or MP3 files up to 15 MB, not Ogg/Opus voice
//!   notes, which the bot does not convert) makes everything a reference, and
//!   the model decides from the prompt whether that is an edit, an extension
//!   or a new video (HappyWan's `reference_task_type` stays `auto`); `+u`
//!   sends the message's one URL to Wan 3.0 as a `link` (a web page Wan
//!   reads). Wan 3.0 takes audio only by URL: an error.
//!
//! **Defaults** (D3, D79, the owner): Alibaba's default resolution, which is
//! the largest (1080P), `watermark: false` (HappyHorse's default adds "Happy
//! Horse"), audio on where it is a switch (`audio: true`, Alibaba's default
//! on HappyWan and Wan 3.0, the same price; `audio=off` makes a silent video),
//! Alibaba's own length and ratio (HappyWan: `duration` -1, the model picks;
//! `ratio` adaptive). Alibaba's prompt rewriting (`prompt_extend`, default
//! on; HappyWan has none) stays at its default, as for the image models.
//! Moderation is always on.
//!
//! **Options**: `size=1K` `2K` = 720P / 1080P (480P has no size); `ar=`
//! from the model's ratios (HappyHorse also 4:5, 5:4, 9:21, 21:9); `audio=`
//! (HappyWan, Wan 3.0); `sec=` from its lengths; `+u` (Wan 3.0). Options a
//! mode cannot use are not sent, with a note (a conversation's options carry
//! over to replies). Not used (no option): negative prompts, seeds, shot
//! types, files and asset ids, HappyWan's `reference_task_type` (Alibaba's
//! `auto`), its last-frame image (`return_last_frame`) and MOV output.
//!
//! **Cost**: CNY per second by resolution (Beijing list prices), for the
//! seconds DashScope bills (`usage.duration`: input video plus output where a
//! video goes in) at `usage.SR`; happywan-prime's input video seconds have
//! their own price (`input_video_duration`, `output_video_duration`). A Wan
//! 3.0 prime task that ran on the standard model under load is billed as that
//! model (`usage.served_model`, "计费按该字段返回的模型计算"), which is
//! reported as the served model.
//!
//! **Tasks**: the `task_id` is checkpointed when created ([`continuation_request`]
//! polls it again after a restart or a dropped poll; ids live 24 hours) and
//! polled every 5 s, its status on a `video_generation` tool call; the MP4 is
//! downloaded (no credentials). `FAILED` (by Alibaba's code, e.g.
//! `DataInspectionFailed`: never retried), `CANCELED` and `UNKNOWN` (gone)
//! clear the checkpoint first: a retry makes a new task.

use std::time::Duration;

use omni_core::Usage;
use omni_core::content::{Part, Role, ToolCall, Turn};
use omni_core::usage::CostSource;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::images::native_root;
use super::{NAME, error_from_json};
use crate::ark::video::{names_images, unix_now};
use crate::error::{ErrorKind, LlmError, Retry};
use crate::event::StreamEvent;
use crate::openai::media::{self, Http};
use crate::openrouter::options::{Applied, overlay};
use crate::provider::{Currency, DirectConfig, usd};
use crate::request::{self, Generation, Requested, RouteCaps, Tool};
use crate::{BlobLoader, CallInput, CallOutcome, EventSink, MediaClass, Observer, Prepared, classify_mime};

pub const DIALECT: &str = "alibaba.videos";
const SYNTHESIS: &str = "/api/v1/services/aigc/video-generation/video-synthesis";
const TASKS: &str = "/api/v1/tasks";
/// Between two polls (Alibaba suggests ~15 s; its poll API allows 20 QPS).
const POLL_EVERY: Duration = if cfg!(test) { Duration::from_millis(5) } else { Duration::from_secs(5) };
/// "链接有效期24小时".
const URL_VALID_SECS: i64 = 24 * 3600;
/// Images: "不超过20MB" (HappyWan: "不超过 30 MB").
const MAX_IMAGE: u64 = 20 * 1024 * 1024;
const MAX_IMAGE_HAPPYWAN: u64 = 30 * 1024 * 1024;
/// HappyWan's reference audio: "格式：wav、mp3", "单文件大小：不超过 15 MB".
const MAX_AUDIO: u64 = 15 * 1024 * 1024;
/// HappyWan's references: "reference_image：参考图像。最多 50 张",
/// "reference_audio：参考音频。最多 10 段" (Wan 3.0: 10 images).
const HAPPYWAN_IMAGES: usize = 50;
const HAPPYWAN_AUDIOS: usize = 10;
const WAN3_IMAGES: usize = 10;

/// The request protocol of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// HappyHorse text-to-video: `input.prompt`; resolution, ratio, duration.
    HhT2v,
    /// HappyHorse first frame: `media` with one `first_frame`.
    HhI2v,
    /// HappyHorse references: `media` with 1–9 `reference_image`.
    HhR2v,
    /// HappyWan all-in-one `media`, also `reference_audio` as base64.
    HappyWan,
    /// Wan 3.0 all-in-one `media`.
    Wan3,
    /// Wan 2.7 `media`: first frame, last frame, first clip.
    Wan27I2v,
    /// Wan 2.6 first frame: `input.img_url`.
    LegacyI2v,
}

impl Api {
    /// Takes `ratio` (else the output follows the input).
    fn ratio(self) -> bool {
        matches!(self, Api::HhT2v | Api::HhR2v | Api::HappyWan | Api::Wan3)
    }
    /// One model for every task: the inputs pick it, a video replied to is a reference.
    fn all_in_one(self) -> bool {
        matches!(self, Api::HappyWan | Api::Wan3)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub id: &'static str,
    pub api: Api,
    /// Resolution tiers, lowest first (the last is the default).
    pub resolutions: &'static [&'static str],
    /// `ratio` values.
    pub ratios: &'static [&'static str],
    /// Lengths (`duration`), shortest and longest, in seconds.
    pub seconds: (u32, u32),
    /// The output has sound.
    pub audio: bool,
    /// `parameters.audio` (Alibaba's default `true`; `audio=off` sends `false`).
    pub audio_switch: bool,
    /// CNY per second by resolution tier (input video seconds too, unless
    /// `input_price` has its own).
    pub price: &'static [(&'static str, f64)],
    /// CNY per second of input video by the output's resolution tier, where
    /// it differs from the output's.
    pub input_price: &'static [(&'static str, f64)],
}

const HH_RATIOS: &[&str] = &["16:9", "9:16", "1:1", "4:3", "3:4", "4:5", "5:4", "9:21", "21:9"];
/// Wan 3.0's and HappyWan's (whose default is `adaptive`).
const WAN3_RATIOS: &[&str] = &["21:9", "16:9", "4:3", "1:1", "3:4", "9:16"];
const R3: &[&str] = &["480P", "720P", "1080P"];

/// CNY per second by resolution, China (Beijing) list prices of the model
/// pages ("模型价格", "原价", 2026-11-13; HappyWan 2026-12-12: "输入视频和输出视频
/// 均按视频秒数计费，输入单价和输出单价根据输出视频的分辨率确定").
const HAPPYWAN: Spec = Spec {
    id: "happywan",
    api: Api::HappyWan,
    resolutions: R3,
    ratios: WAN3_RATIOS,
    seconds: (2, 45),
    audio: true,
    // "开关声音价格相同".
    audio_switch: true,
    price: &[("480P", 0.3), ("720P", 0.6), ("1080P", 1.2)],
    input_price: &[],
};
const HH11: Spec = Spec {
    id: "",
    api: Api::HhT2v,
    resolutions: R3,
    ratios: HH_RATIOS,
    seconds: (3, 15),
    audio: true,
    audio_switch: false,
    price: &[("480P", 0.45), ("720P", 0.9), ("1080P", 1.2)],
    input_price: &[],
};
const WAN3: Spec = Spec {
    id: "wan3.0-video",
    api: Api::Wan3,
    resolutions: R3,
    ratios: WAN3_RATIOS,
    seconds: (2, 30),
    audio: true,
    // "开关声音价格相同".
    audio_switch: true,
    price: &[("480P", 0.3), ("720P", 0.6), ("1080P", 1.2)],
    input_price: &[],
};
const WAN27_I2V: Spec = Spec {
    id: "wan2.7-i2v",
    api: Api::Wan27I2v,
    resolutions: &["720P", "1080P"],
    ratios: &[],
    seconds: (2, 15),
    audio: true,
    audio_switch: false,
    price: &[("720P", 0.6), ("1080P", 1.0)],
    input_price: &[],
};

/// Alibaba's first-party video models in Beijing (2026-11-13; HappyWan and
/// the retirements 2026-12-12).
pub const MODELS: &[Spec] = &[
    HAPPYWAN,
    Spec {
        id: "happywan-prime",
        price: &[("480P", 0.45), ("720P", 0.9), ("1080P", 1.8)],
        input_price: &[("480P", 0.27), ("720P", 0.54), ("1080P", 1.08)],
        ..HAPPYWAN
    },
    Spec { id: "happyhorse-1.1-t2v", ..HH11 },
    Spec { id: "happyhorse-1.1-i2v", api: Api::HhI2v, ratios: &[], ..HH11 },
    Spec { id: "happyhorse-1.1-r2v", api: Api::HhR2v, ..HH11 },
    WAN3,
    // Under load a task may run on (and be billed as) `wan3.0-video` (`usage.served_model`).
    Spec { id: "wan3.0-video-prime", price: &[("480P", 0.45), ("720P", 0.9), ("1080P", 1.8)], ..WAN3 },
    WAN27_I2V,
    // Retires on 2027-03-01 only in US Virginia's US deployment.
    Spec { id: "wan2.6-i2v", api: Api::LegacyI2v, ..WAN27_I2V },
];

pub fn spec(model: &str) -> Option<&'static Spec> {
    MODELS.iter().find(|m| m.id == model)
}

/// The protocol of a video id outside the table, by its family's naming.
fn api_by_name(model: &str) -> Option<Api> {
    if model.starts_with("happywan") {
        return Some(Api::HappyWan);
    }
    if let Some(rest) = model.strip_prefix("happyhorse-") {
        return if rest.ends_with("-i2v") {
            Some(Api::HhI2v)
        } else if rest.ends_with("-r2v") {
            Some(Api::HhR2v)
        } else if rest.ends_with("-t2v") {
            Some(Api::HhT2v)
        } else {
            None
        };
    }
    if model.starts_with("wan3") && model.contains("-video") {
        return Some(Api::Wan3);
    }
    model.strip_prefix("wan2.7-").filter(|rest| rest.starts_with("i2v")).map(|_| Api::Wan27I2v)
}

/// Whether `model` is a video model of this API (the table, or the families).
pub fn is_video_model(model: &str) -> bool {
    spec(model).is_some()
        || model.starts_with("happyhorse")
        || model.starts_with("happywan")
        || (model.starts_with("wan")
            && ["-t2v", "-i2v", "-r2v", "-kf2v", "-video", "-vace", "-animate", "-s2v"]
                .iter()
                .any(|k| model.contains(k)))
        || matches!(model, "video-style-transform" | "videoretalk")
}

/// What `/model` shows for a video model of the table.
pub fn card(s: &'static Spec) -> crate::card::ModelCard {
    use crate::card::{self, LIMITS, OUTPUT, PRICE};
    let mut c = card::ModelCard::default();
    let (shortest, longest) = s.seconds;
    c.row(LIMITS, "length", format!("{shortest} to {longest} seconds"));
    c.caps(&Caps(Some(s)));
    c.row(OUTPUT, "resolutions", format!("{} (the last is the default)", s.resolutions.join(", ")));
    if !s.ratios.is_empty() {
        c.row(OUTPUT, "aspect ratios", s.ratios.join(", "));
    }
    let sound = match (s.audio, s.audio_switch) {
        (true, true) => "on (audio=off turns it off)",
        (true, false) => "always",
        (false, _) => "none",
    };
    c.row(OUTPUT, "sound", sound);
    for (r, cny) in s.price {
        c.row(PRICE, r.to_string(), format!("{} per second", card::cny(*cny)));
    }
    for (r, cny) in s.input_price {
        c.row(PRICE, format!("{r} input video"), format!("{} per second", card::cny(*cny)));
    }
    c
}

struct Caps(Option<&'static Spec>);

impl RouteCaps for Caps {
    fn name(&self) -> &str {
        NAME
    }
    fn tool(&self, _: Tool) -> bool {
        false
    }
    fn efforts(&self) -> Option<Vec<String>> {
        None
    }
    fn can_disable_reasoning(&self) -> bool {
        false
    }
    fn budget(&self) -> bool {
        false
    }
    fn verbosity(&self) -> bool {
        false
    }
    fn image_options(&self) -> bool {
        true
    }
    fn tiers(&self) -> Vec<String> {
        Vec::new()
    }
    fn generation(&self) -> Generation {
        Generation { seconds: self.0.is_some(), audio: self.0.is_some_and(|s| s.audio_switch), ..Default::default() }
    }
}

fn err(m: impl Into<String>) -> LlmError {
    LlmError::request(m)
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn src(by_user: bool) -> String {
    if by_user { "option" } else { "default" }.into()
}

fn has_options(req: &Requested) -> bool {
    let mut r = req.clone();
    if matches!(r.tier.as_deref(), Some("default" | "auto")) {
        r.tier = None;
    }
    r != Requested::default()
}

// ------------------------------------------------------------------ inputs

#[derive(Debug, Default)]
struct Inputs {
    prompt: String,
    /// Data URLs, the replied-to answer's images first.
    images: Vec<String>,
    answer_images: usize,
    /// The URL of the Alibaba video replied to.
    video: Option<String>,
    /// Why the video of the answer replied to cannot be passed.
    video_problem: Option<String>,
    /// Data URLs of attached audio (HappyWan's references).
    audios: Vec<String>,
    notes: Vec<String>,
}

/// Image types DashScope's video models take: JPEG, PNG, WEBP, BMP (HappyHorse:
/// no BMP; HappyWan also HEIC, HEIF, TIFF and GIF).
fn image_type(mime: &str, api: Option<Api>) -> Option<&'static str> {
    let t = match media::base_mime(mime).as_str() {
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/png" => "image/png",
        "image/webp" => "image/webp",
        "image/bmp" | "image/x-ms-bmp" => "image/bmp",
        "image/heic" => "image/heic",
        "image/heif" => "image/heif",
        "image/tiff" => "image/tiff",
        "image/gif" => "image/gif",
        _ => return None,
    };
    let ok = match t {
        "image/bmp" => !matches!(api, Some(Api::HhI2v | Api::HhR2v)),
        "image/heic" | "image/heif" | "image/tiff" | "image/gif" => api == Some(Api::HappyWan),
        _ => true,
    };
    ok.then_some(t)
}

async fn image_url(
    blob: &omni_core::BlobRef,
    api: Option<Api>,
    model: &str,
    blobs: &dyn BlobLoader,
) -> Result<String, LlmError> {
    let Some(t) = image_type(&blob.mime, api) else {
        let formats = match api {
            Some(Api::HhI2v | Api::HhR2v) => "jpeg, png, webp",
            Some(Api::HappyWan) => "jpeg, png, webp, bmp, heic, heif, tiff, gif",
            _ => "jpeg, png, webp, bmp",
        };
        return Err(err(format!("`{model}` does not take {} images; formats: {formats}", blob.mime)));
    };
    let max = if api == Some(Api::HappyWan) { MAX_IMAGE_HAPPYWAN } else { MAX_IMAGE };
    if blob.size > max {
        return Err(err(format!(
            "an image is too large for `{model}` ({} bytes; at most {} MB)",
            blob.size,
            max / (1024 * 1024)
        )));
    }
    let bytes = crate::provider::load(blobs, blob).await?;
    Ok(crate::provider::data_url(t, &bytes))
}

/// Audio HappyWan takes as a reference ("格式：wav、mp3"): `wav` or `mp3`, by
/// type or file name (a voice note is Ogg/Opus: none).
fn audio_type(mime: &str, filename: Option<&str>) -> Option<&'static str> {
    let ext = filename.and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    match media::base_mime(mime).as_str() {
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => Some("wav"),
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mpeg-3" => Some("mp3"),
        _ => match ext.as_deref() {
            Some("wav") => Some("wav"),
            Some("mp3") => Some("mp3"),
            _ => None,
        },
    }
}

/// An attached audio file as HappyWan's `reference_audio` (base64: "data:audio/mp3;base64,…").
async fn audio_url(
    blob: &omni_core::BlobRef,
    filename: Option<&str>,
    model: &str,
    blobs: &dyn BlobLoader,
) -> Result<String, LlmError> {
    let name = filename.unwrap_or(&blob.mime);
    let Some(t) = audio_type(&blob.mime, filename) else {
        return Err(err(format!(
            "`{model}` takes WAV or MP3 audio on Alibaba Model Studio, not {} ({name}); the bot does not convert it",
            blob.mime
        )));
    };
    if blob.size > MAX_AUDIO {
        return Err(err(format!(
            "{name} is too large for `{model}` ({} bytes; audio must be at most 15 MB)",
            blob.size
        )));
    }
    let bytes = crate::provider::load(blobs, blob).await?;
    Ok(crate::provider::data_url(&format!("audio/{t}"), &bytes))
}

/// Days since 1970-01-01 of a calendar date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// `2026-04-20 17:56:36.658` (Beijing time, as DashScope writes its task
/// times) as a Unix time.
fn beijing_time(s: &str) -> Option<i64> {
    let (date, time) = s.trim().split_once(' ')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(['.', ':']).map(|x| x.parse::<i64>().ok());
    let (h, mi, sec) = (t.next()??, t.next()??, t.next()??);
    Some(days_from_civil(y, m, day) * 86_400 + h * 3600 + mi * 60 + sec - 8 * 3600)
}

/// The URL of an Alibaba video answer and whether it still works: its signed
/// URL's `Expires`, else 24 hours from the task's end.
fn answer_video_url(task: &Value, now: i64) -> Result<String, &'static str> {
    let url = task.pointer("/output/video_url").and_then(Value::as_str).filter(|u| !u.is_empty());
    let Some(url) = url else { return Err("its task has no video URL") };
    let expires = url.split(['?', '&']).find_map(|kv| kv.strip_prefix("Expires=")).and_then(|v| v.parse::<i64>().ok());
    let ended = task.pointer("/output/end_time").and_then(Value::as_str).and_then(beijing_time);
    let expired = match (expires, ended) {
        (Some(e), _) => now >= e,
        (None, Some(t)) => now - t >= URL_VALID_SECS,
        (None, None) => false,
    };
    if expired {
        return Err("its URL has expired (DashScope keeps generated videos 24 hours)");
    }
    Ok(url.to_string())
}

async fn inputs(
    history: &[Turn],
    model: &str,
    api: Option<Api>,
    now: i64,
    blobs: &dyn BlobLoader,
) -> Result<Inputs, LlmError> {
    let Some((last, earlier)) = history.split_last() else {
        return Err(err(format!("`{model}` needs a prompt")));
    };
    if history.iter().any(|t| t.role == Role::System && !t.answer_text().trim().is_empty()) {
        return Err(err(format!("`{model}` takes no system prompt: Alibaba's video API has a prompt and media only")));
    }
    if last.role != Role::User {
        return Err(err(format!(
            "`{model}` takes a prompt, not an assistant prefill (the conversation must end with a user message)"
        )));
    }
    let mut ins = Inputs::default();
    if let Some(prev) = earlier.last().filter(|t| t.role == Role::Assistant) {
        for p in &prev.parts {
            match p {
                Part::Image { blob, generated: true, thought: false, .. } => {
                    ins.images.push(image_url(blob, api, model, blobs).await?);
                }
                Part::File { blob, filename, generated: true }
                    if classify_mime(&blob.mime, filename.as_deref()) == MediaClass::Video =>
                {
                    match prev.native.as_ref().filter(|n| n.dialect == DIALECT) {
                        Some(n) => match answer_video_url(&n.payload, now) {
                            Ok(url) => ins.video = Some(url),
                            Err(why) => {
                                ins.video_problem = Some(format!(
                                    "the video replied to cannot be passed to `{model}`: {why}, and DashScope takes \
                                     videos only as URLs (the bot uploads nothing)"
                                ));
                            }
                        },
                        None => {
                            ins.video_problem = Some(format!(
                                "`{model}` takes videos only as URLs, and the bot uploads nothing: it can pass the \
                                 video of an Alibaba answer (in the last 24 hours), not this one{}",
                                prev.native.as_ref().map(|n| format!(" (made by `{}`)", n.model)).unwrap_or_default()
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    ins.answer_images = ins.images.len();
    let edit_chain = ins.answer_images > 0 || ins.video.is_some() || ins.video_problem.is_some();
    if !edit_chain
        && earlier.iter().any(|t| {
            t.role != Role::System
                && t.parts.iter().any(|p| matches!(p, Part::Text { text, .. } if !text.trim().is_empty()))
        })
    {
        return Err(err(format!(
            "`{model}` takes one prompt, not a conversation: reply to an image or video it generated to edit it, or start a new message"
        )));
    }
    let mut texts: Vec<&str> = Vec::new();
    for p in &last.parts {
        match p {
            Part::Text { text, .. } => {
                if !text.trim().is_empty() {
                    texts.push(text);
                }
            }
            Part::Image { blob, .. } => ins.images.push(image_url(blob, api, model, blobs).await?),
            Part::File { blob, filename, .. } => {
                let name = filename.clone().unwrap_or_else(|| blob.mime.clone());
                match classify_mime(&blob.mime, filename.as_deref()) {
                    MediaClass::Image => ins.images.push(image_url(blob, api, model, blobs).await?),
                    MediaClass::Audio if api == Some(Api::HappyWan) => {
                        ins.audios.push(audio_url(blob, filename.as_deref(), model, blobs).await?);
                    }
                    MediaClass::Video => {
                        return Err(err(format!(
                            "`{model}` takes videos only as URLs (public, or DashScope's temporary storage), and the \
                             bot uploads nothing ({name}): reply to a video Alibaba made in the last 24 hours to use it"
                        )));
                    }
                    MediaClass::Audio => {
                        return Err(err(format!(
                            "`{model}` takes audio only as URLs (public, or DashScope's temporary storage), and the \
                             bot uploads nothing ({name}); happywan takes WAV or MP3 files"
                        )));
                    }
                    _ => {
                        return Err(err(format!(
                            "`{model}` takes text and images (and its own videos) only: {name} is {}",
                            blob.mime
                        )));
                    }
                }
            }
            Part::RemoteMedia { url, .. } => {
                return Err(err(format!("`{model}` cannot read remote media on Alibaba's video API ({url})")));
            }
            Part::Location { .. } => return Err(crate::provider::no_location(model, NAME)),
            Part::Reasoning(_) | Part::ToolCall(_) | Part::Refusal { .. } => {}
        }
    }
    ins.prompt = texts.join("\n");
    Ok(ins)
}

/// The one http(s) URL of a text (`+u`: a web page for Wan 3.0).
fn the_url(text: &str, model: &str) -> Result<String, LlmError> {
    let urls: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || "<>\"'()[]（）【】，。".contains(c))
        .filter(|w| w.starts_with("http://") || w.starts_with("https://"))
        .collect();
    match urls.as_slice() {
        [u] => Ok(u.to_string()),
        [] => Err(err(format!("`+u` sends the message's web page to `{model}`, but the message has no URL"))),
        _ => Err(err(format!("`{model}` reads one web page (`+u`); the message has {} URLs", urls.len()))),
    }
}

// ------------------------------------------------------------------ requests

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Text,
    FirstFrame,
    FirstLast,
    /// Images (and a video, audio, a web page) as references.
    References,
    /// Continuing the video replied to (Wan 2.7 `first_clip`, an image as its last frame).
    Continue,
}

fn mode_for(api: Api, ins: &Inputs, link: bool, model: &str) -> Result<Mode, LlmError> {
    let n = ins.images.len();
    let video = ins.video.is_some();
    let no_video = |m: Mode| {
        if video {
            Err(err(format!(
                "`{model}` takes no video: reply to the video with a model that edits, extends or continues videos \
                 (happywan, wan3.0-video, wan2.7-i2v)"
            )))
        } else {
            Ok(m)
        }
    };
    match api {
        Api::HhT2v => {
            if n > 0 {
                return Err(err(format!(
                    "`{model}` is text-to-video: it takes no images (its image-to-video and reference models do)"
                )));
            }
            no_video(Mode::Text)
        }
        Api::HhI2v | Api::LegacyI2v => match n {
            0 => Err(err(format!("`{model}` needs an image (the first frame): attach or reply to one"))),
            1 => no_video(Mode::FirstFrame),
            _ => Err(err(format!("`{model}` takes one image (the first frame), not {n}"))),
        },
        Api::HhR2v => match n {
            0 => Err(err(format!("`{model}` needs 1–9 reference images"))),
            1..=9 => no_video(Mode::References),
            _ => Err(err(format!("`{model}` takes at most 9 reference images ({n} given)"))),
        },
        Api::Wan27I2v => match (video, n) {
            (true, 0 | 1) => Ok(Mode::Continue),
            (true, _) => Err(err(format!("`{model}` continues a video with at most one image (its last frame)"))),
            (false, 0) => Err(err(format!("`{model}` needs a first frame image, or a video replied to"))),
            (false, 1) => Ok(Mode::FirstFrame),
            (false, 2) => Ok(Mode::FirstLast),
            (false, _) => Err(err(format!("`{model}` takes a first and a last frame, not {n} images"))),
        },
        Api::HappyWan | Api::Wan3 => {
            let audios = ins.audios.len();
            if !(video || link || audios > 0 || n >= 3 || (n > 0 && names_images(&ins.prompt))) {
                return Ok(match n {
                    0 => Mode::Text,
                    1 => Mode::FirstFrame,
                    _ => Mode::FirstLast,
                });
            }
            let max = if api == Api::HappyWan { HAPPYWAN_IMAGES } else { WAN3_IMAGES };
            if n > max {
                return Err(err(format!("`{model}` takes at most {max} reference images ({n} given)")));
            }
            if audios > HAPPYWAN_AUDIOS {
                return Err(err(format!(
                    "`{model}` takes at most {HAPPYWAN_AUDIOS} reference audio clips ({audios} given)"
                )));
            }
            Ok(Mode::References)
        }
    }
}

fn describe(mode: Mode, ins: &Inputs, link: bool) -> String {
    let previous =
        |what: &str| if ins.answer_images > 0 { format!("{what} (the previous image)") } else { what.into() };
    let n = ins.images.len();
    match mode {
        Mode::Text => "text-to-video".into(),
        Mode::FirstFrame => format!("image-to-video: {}", previous("first frame")),
        Mode::FirstLast => format!("image-to-video: {} + last frame", previous("first frame")),
        Mode::References => {
            let mut parts = Vec::new();
            if ins.video.is_some() {
                parts.push("the previous video".to_string());
            }
            if n > 0 {
                parts.push(format!("{n} image{}", plural(n)));
            }
            let a = ins.audios.len();
            if a > 0 {
                parts.push(format!("{a} audio clip{}", plural(a)));
            }
            if link {
                parts.push("a web page".into());
            }
            format!("reference-to-video: {}", parts.join(" + "))
        }
        Mode::Continue => {
            if n > 0 {
                "continuing the previous video to a last frame".into()
            } else {
                "continuing the previous video".into()
            }
        }
    }
}

fn tier_for(size: &str) -> Option<&'static str> {
    match size {
        "1K" => Some("720P"),
        "2K" => Some("1080P"),
        _ => None,
    }
}

fn size_letters(spec: &Spec) -> String {
    let list: Vec<String> = [("1K", "720P"), ("2K", "1080P")]
        .iter()
        .filter(|(_, t)| spec.resolutions.contains(t))
        .map(|(l, t)| format!("{l} ({t})"))
        .collect();
    if list.is_empty() { "none (480P only)".into() } else { list.join(", ") }
}

/// A `media` item.
fn item(ty: &str, url: &str) -> Value {
    json!({"type": ty, "url": url})
}

pub async fn prepare(
    cfg: &DirectConfig,
    input: &CallInput<'_>,
    presets: &[Requested],
    blobs: &dyn BlobLoader,
) -> Result<Prepared, LlmError> {
    let model = input.model;
    let user = request::parse(input.options).map_err(LlmError::request)?;
    let mut req = Requested::default();
    for p in presets {
        req = overlay(&req, p);
    }
    let req = overlay(&req, &user);
    if req.providers.is_some() {
        return Err(err(format!("`p=` (provider choice) does not apply to {NAME}")));
    }
    let spec = spec(model);
    let Some(api) = spec.map(|s| s.api).or_else(|| api_by_name(model)) else {
        return Err(err(format!(
            "`{model}` is not in the bot's Alibaba video model table and its API is unknown: use one of the listed \
             HappyWan, HappyHorse or Wan video models"
        )));
    };
    let link = req.tools.contains(&Tool::Fetch);
    for &t in &req.tools {
        match t {
            Tool::Fetch if api == Api::Wan3 => {}
            Tool::Image => {
                return Err(err(format!(
                    "`{model}` is a video model: it makes videos without `+i` (the image tool of chat models)"
                )));
            }
            Tool::Fetch => {
                return Err(err(format!(
                    "`{model}` reads no web pages (`+u`) on Alibaba's video API (wan3.0-video does)"
                )));
            }
            t => {
                return Err(err(format!(
                    "`{model}` has no {} (`+{}`) on Alibaba's video API",
                    t.describe(),
                    t.letter()
                )));
            }
        }
    }
    if spec.is_none() && has_options(&req) {
        return Err(err(format!(
            "`{model}` is not in the bot's Alibaba video model table, so its options cannot be checked: send it \
             without options"
        )));
    }
    let mut basic = req.clone();
    basic.tools.clear();
    basic.image_size = None;
    basic.aspect_ratio = None;
    request::validate(model, &basic, &Caps(spec)).map_err(LlmError::request)?;
    let now = unix_now();
    let ins = inputs(input.history, model, Some(api), now, blobs).await?;
    if let Some(why) = &ins.video_problem {
        return Err(err(why.clone()));
    }
    let mode = mode_for(api, &ins, link, model)?;
    let needs_prompt = mode == Mode::Text || api == Api::HhR2v;
    if needs_prompt && ins.prompt.is_empty() {
        return Err(err(format!("`{model}` needs a prompt (the text of the message)")));
    }
    let link_url = if link { Some(the_url(&ins.prompt, model)?) } else { None };

    let mut notes = ins.notes.clone();
    let mut warnings = Vec::new();
    let mut unused: Vec<String> = Vec::new();
    let mut why_unused = String::new();
    // HappyWan and Wan 3.0 decide from the prompt whether a video replied to is edited or extended.
    let family = if api == Api::HappyWan { "HappyWan" } else { "Wan" };
    let source_video = api.all_in_one() && ins.video.is_some();
    let mut parameters = Map::new();
    let mut applied = Vec::new();
    let mut settings = vec![describe(mode, &ins, link)];
    let mut set = |k: &str, v: Value, source: String, parameters: &mut Map<String, Value>| {
        parameters.insert(k.into(), v.clone());
        let mut patch = Map::new();
        patch.insert(k.into(), v);
        applied.push(Applied { source, patch: json!({"parameters": patch}) });
    };

    if let Some(s) = spec {
        // Resolution and ratio.
        let tier = match req.image_size.as_deref() {
            None => s.resolutions.last().copied().unwrap_or("1080P"),
            Some(z) => match tier_for(z).filter(|t| s.resolutions.contains(t)) {
                Some(t) => t,
                None => {
                    return Err(err(format!(
                        "video size {z} is not available for `{model}`; sizes: {}",
                        size_letters(s)
                    )));
                }
            },
        };
        let ratio = match &req.aspect_ratio {
            Some(r) if s.api.ratio() => {
                if !s.ratios.contains(&r.as_str()) {
                    return Err(err(format!(
                        "aspect ratio {r} is not available for `{model}`; ratios: {}",
                        s.ratios.join(", ")
                    )));
                }
                if source_video {
                    unused.push(format!("aspect ratio {r}"));
                    why_unused = format!("{family} keeps the source video's aspect ratio in an edit or an extension");
                    None
                } else {
                    Some(r.clone())
                }
            }
            Some(r) => {
                unused.push(format!("aspect ratio {r}"));
                why_unused = if mode == Mode::Continue {
                    "a continued video keeps its aspect ratio"
                } else {
                    "image-to-video takes the image's aspect ratio"
                }
                .into();
                None
            }
            None => None,
        };
        set("resolution", json!(tier), src(user.image_size.is_some()), &mut parameters);
        settings.push(format!("resolution {tier}"));
        if let Some(r) = &ratio {
            set("ratio", json!(r), src(user.aspect_ratio.is_some()), &mut parameters);
            settings.push(format!("aspect ratio {r}"));
        }
        // Length.
        if let Some(sec) = req.seconds {
            let (shortest, longest) = s.seconds;
            if !(shortest..=longest).contains(&sec) {
                return Err(err(format!("`{model}` makes videos of {shortest}–{longest} s (sec={sec})")));
            }
            if source_video {
                unused.push(format!("sec={sec}"));
                why_unused =
                    format!("{family} keeps the source's length in an edit and picks the length of an extension");
            } else {
                set("duration", json!(sec), src(user.seconds.is_some()), &mut parameters);
                settings.push(format!("{sec} s"));
            }
        }
        let silent = s.audio_switch && req.audio == Some(false);
        if s.audio_switch {
            set("audio", json!(!silent), src(user.audio.is_some()), &mut parameters);
        }
        if s.audio && !silent {
            settings.push("with audio".into());
        } else if silent {
            settings.push("no audio".into());
        }
        set("watermark", json!(false), "default".into(), &mut parameters);
        settings.push("no watermark".into());
    } else {
        // Outside the table: no option, only what every model of the family takes.
        set("watermark", json!(false), "default".into(), &mut parameters);
        settings.push("no watermark".into());
        warnings.push(format!(
            "`{model}` is not in the bot's Alibaba video model table: resolutions, lengths and price unknown \
             (Alibaba's defaults; cost not estimated)"
        ));
    }
    if !unused.is_empty() {
        notes.push(format!("ℹ️ {} not sent: {why_unused}", unused.join(", ")));
    }

    // Input.
    let first = |i: usize| ins.images[i].clone();
    let mut input_obj = Map::new();
    if !ins.prompt.is_empty() {
        input_obj.insert("prompt".into(), json!(ins.prompt));
    }
    let video = ins.video.clone().unwrap_or_default();
    match api {
        Api::HhT2v => {}
        Api::LegacyI2v => {
            input_obj.insert("img_url".into(), json!(first(0)));
        }
        _ => {
            let mut media = Vec::new();
            match mode {
                Mode::Text => {}
                Mode::FirstFrame => media.push(item("first_frame", &ins.images[0])),
                Mode::FirstLast => {
                    media.push(item("first_frame", &ins.images[0]));
                    media.push(item("last_frame", &ins.images[1]));
                }
                Mode::References => {
                    if ins.video.is_some() {
                        media.push(item("reference_video", &video));
                    }
                    media.extend(ins.images.iter().map(|u| item("reference_image", u)));
                    media.extend(ins.audios.iter().map(|u| item("reference_audio", u)));
                    if let Some(u) = &link_url {
                        media.push(item("link", u));
                    }
                }
                Mode::Continue => {
                    media.push(item("first_clip", &video));
                    if let Some(u) = ins.images.first() {
                        media.push(item("last_frame", u));
                    }
                }
            }
            if !media.is_empty() {
                input_obj.insert("media".into(), Value::Array(media));
            }
        }
    }
    let body = json!({"model": model, "input": input_obj, "parameters": parameters});
    Ok(Prepared {
        dialect: DIALECT,
        model: model.to_string(),
        url: format!("{}{SYNTHESIS}", native_root(&cfg.base_url)),
        body,
        applied,
        warnings,
        notes,
        show_debug: false,
        auto_max_tokens: None,
        long_decode: false,
        settings,
    })
}

/// The request that resumes a task from its checkpoint (`{"task_id"}`):
/// polling `GET {root}/api/v1/tasks/{id}` instead of creating another video
/// (no body: nothing is sent).
pub fn continuation_request(p: &Prepared, item: &Value) -> Prepared {
    let mut q = p.clone();
    if let Some(id) = item.get("task_id").and_then(Value::as_str) {
        let root = p.url.find("/api/v1/").map_or(p.url.as_str(), |i| &p.url[..i]);
        q.url = format!("{root}{TASKS}/{id}");
        q.body = Value::Null;
    }
    q
}

// ------------------------------------------------------------------ running

fn identity(e: LlmError) -> LlmError {
    e
}

fn http<'a>(
    client: &'a reqwest::Client,
    cfg: &'a DirectConfig,
    observer: &'a dyn Observer,
    cancel: &'a CancellationToken,
) -> Http<'a> {
    Http {
        client,
        api_key: &cfg.api_key,
        idle_timeout: cfg.idle_timeout,
        map_error: error_from_json,
        refine: identity,
        observer,
        cancel,
    }
}

/// What the tool call shows of a request: the prompt, the media by type (no
/// data; a web page by its URL) and the parameters.
fn tool_input(body: &Value) -> Value {
    let mut o = Map::new();
    let input = body.get("input").cloned().unwrap_or(Value::Null);
    if let Some(p) = input.get("prompt") {
        o.insert("prompt".into(), p.clone());
    }
    let mut kinds: Vec<(String, usize)> = Vec::new();
    let mut count = |k: &str| match kinds.iter_mut().find(|(x, _)| x == k) {
        Some((_, n)) => *n += 1,
        None => kinds.push((k.to_string(), 1)),
    };
    for m in input.get("media").and_then(Value::as_array).into_iter().flatten() {
        match m.get("type").and_then(Value::as_str) {
            Some("link") => {
                if let Some(u) = m.get("url") {
                    o.insert("link".into(), u.clone());
                }
            }
            Some(t) => count(t),
            None => {}
        }
    }
    if input.get("img_url").is_some() {
        count("img_url");
    }
    for (k, n) in kinds {
        o.insert(k, json!(n));
    }
    if let Some(params) = body.get("parameters").and_then(Value::as_object) {
        for (k, v) in params {
            o.insert(k.clone(), v.clone());
        }
    }
    Value::Object(o)
}

/// What the tool call shows of a finished task: what DashScope says about the
/// video (the rewritten prompt, the billed length and resolution), no URL,
/// ids, times or the original prompt.
fn tool_output(task: &Value) -> Value {
    let mut o = task.get("output").and_then(Value::as_object).cloned().unwrap_or_default();
    for k in ["task_id", "task_status", "video_url", "submit_time", "scheduled_time", "end_time", "orig_prompt"] {
        o.remove(k);
    }
    if let Some(u) = task.get("usage").filter(|u| u.is_object()) {
        o.insert("usage".into(), u.clone());
    }
    Value::Object(o)
}

/// The tool call that shows a task.
fn call(id: &str, status: &str, input: Option<Value>, output: Option<Value>) -> StreamEvent {
    StreamEvent::Tool(ToolCall {
        id: Some(id.to_string()),
        name: "video_generation".into(),
        status: Some(status.to_string()),
        input,
        output,
    })
}

/// The error of a task that ended without a video.
fn task_error(status: &str, task: &Value) -> LlmError {
    let out = task.get("output").cloned().unwrap_or(Value::Null);
    let has_code = out.get("code").and_then(Value::as_str).is_some_and(|c| !c.is_empty());
    let mut e = if has_code {
        error_from_json(&out, None, None, ErrorKind::InBand)
    } else {
        match status {
            "UNKNOWN" => LlmError::new(
                ErrorKind::InBand,
                Retry::Backoff,
                "DashScope does not know the video task (task ids are kept 24 hours)",
            ),
            "CANCELED" => LlmError::new(ErrorKind::InBand, Retry::Never, "the video task was cancelled"),
            _ => LlmError::new(ErrorKind::InBand, Retry::Never, format!("the video task ended with status {status}")),
        }
    };
    if e.error_type.is_none() {
        e.error_type = Some(status.to_string());
    }
    e.details = Some(task.clone());
    e
}

/// Run a video task: create it (unless resuming one), checkpoint its id, poll
/// it, download the video. `async_client` sends `X-DashScope-Async: enable`.
pub async fn stream(
    client: &reqwest::Client,
    async_client: &reqwest::Client,
    cfg: &DirectConfig,
    p: &Prepared,
    sink: &mut dyn EventSink,
    observer: &dyn Observer,
    cancel: &CancellationToken,
) -> (Result<Value, LlmError>, CallOutcome) {
    let h = http(client, cfg, observer, cancel);
    let mut outcome = CallOutcome::default();
    let mut shown = String::new();
    let (id, poll_url) = if p.body.is_null() {
        (p.url.rsplit('/').next().unwrap_or_default().to_string(), p.url.clone())
    } else {
        let reply = match http(async_client, cfg, observer, cancel).post(&p.url, &p.body).await {
            Ok(r) => r,
            Err(e) => return (Err(e), outcome),
        };
        let body = reply.body;
        let id = body.pointer("/output/task_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let Some(id) = id else {
            let e = if body.get("code").and_then(Value::as_str).is_some_and(|c| !c.is_empty()) {
                error_from_json(&body, None, None, ErrorKind::InBand).with_details(body.clone())
            } else {
                LlmError::new(ErrorKind::Decode, Retry::Backoff, "DashScope created no task (no `output.task_id`)")
                    .with_details(body)
            };
            return (Err(e), outcome);
        };
        sink.event(StreamEvent::Meta { upstream_id: Some(id.clone()), provider: None, model: None });
        let status = body.pointer("/output/task_status").and_then(Value::as_str).unwrap_or("PENDING").to_string();
        sink.event(call(&id, &status, Some(tool_input(&p.body)), None));
        shown = status;
        let item = json!({"task_id": id});
        sink.event(StreamEvent::Checkpoint(item.clone()));
        outcome.continuation = Some(item);
        let root = p.url.find("/api/v1/").map_or(p.url.as_str(), |i| &p.url[..i]);
        let poll = format!("{root}{TASKS}/{id}");
        (id, poll)
    };
    outcome.upstream_id = Some(id.clone());
    loop {
        let task = match h.get(&poll_url).await {
            Ok(r) => r.body,
            Err(e) => return (Err(e), outcome),
        };
        let status = task.pointer("/output/task_status").and_then(Value::as_str).unwrap_or("PENDING").to_string();
        match status.as_str() {
            "SUCCEEDED" => return (finish(&h, cfg, p, &id, &task, sink).await, outcome),
            "FAILED" | "CANCELED" | "UNKNOWN" => {
                let out = task.get("output").cloned().unwrap_or(Value::Null);
                let shown_error = out.get("code").map(|_| {
                    let mut o = Map::new();
                    for k in ["code", "message"] {
                        if let Some(v) = out.get(k) {
                            o.insert(k.into(), v.clone());
                        }
                    }
                    json!({"error": o})
                });
                sink.event(call(&id, &status, None, shown_error));
                sink.event(StreamEvent::Checkpoint(Value::Null));
                outcome.continuation = None;
                return (Err(task_error(&status, &task)), outcome);
            }
            _ => {
                if status != shown {
                    sink.event(call(&id, &status, None, None));
                    shown = status;
                }
                if let Err(e) = media::pause(POLL_EVERY, cancel).await {
                    return (Err(e), outcome);
                }
            }
        }
    }
}

async fn finish(
    h: &Http<'_>,
    cfg: &DirectConfig,
    p: &Prepared,
    id: &str,
    task: &Value,
    sink: &mut dyn EventSink,
) -> Result<Value, LlmError> {
    let Some(url) = task.pointer("/output/video_url").and_then(Value::as_str).filter(|u| !u.is_empty()) else {
        let mut e = LlmError::new(ErrorKind::InBand, Retry::Never, "the video task succeeded without a video URL");
        e.details = Some(task.clone());
        return Err(e);
    };
    // The model that made (and is billed for) the video: Wan 3.0 prime may run on the standard model.
    if let Some(m) = served_model(task) {
        sink.event(StreamEvent::Meta { upstream_id: None, provider: None, model: Some(m.to_string()) });
    }
    // Billed once the video is made: counted even if downloading it fails.
    sink.event(StreamEvent::Usage(usage(p, task, cfg.cny_per_usd)));
    let (data, mime) = h.download(url).await?;
    let mime = mime.filter(|m| m.starts_with("video/")).unwrap_or_else(|| "video/mp4".into());
    sink.event(call(id, "SUCCEEDED", None, Some(tool_output(task))));
    // The output's own length (the billed one adds an input video).
    let u = task.get("usage").unwrap_or(&Value::Null);
    let secs = ["output_video_duration", "duration"].iter().find_map(|k| u.get(*k).and_then(Value::as_f64));
    let file = match secs.filter(|s| *s > 0.0) {
        Some(s) if s.fract() == 0.0 => format!("{}-{s}s.mp4", p.model),
        Some(s) => format!("{}-{s:.1}s.mp4", p.model),
        None => format!("{}.mp4", p.model),
    };
    sink.event(StreamEvent::File { data, mime, name: Some(file) });
    sink.event(StreamEvent::Finish { reason: Some("stop".into()), native: Some("SUCCEEDED".into()) });
    Ok(task.clone())
}

/// The seconds DashScope bills: `duration` (input video + output), else the
/// output's.
fn billed_seconds(u: &Value) -> Option<f64> {
    ["duration", "output_video_duration"].iter().find_map(|k| u.get(*k).and_then(Value::as_f64))
}

/// The resolution tier of a finished task: `usage.SR`, else the request's.
fn billed_tier(task: &Value, body: &Value) -> Option<String> {
    if let Some(sr) = task.pointer("/usage/SR").and_then(Value::as_u64) {
        return Some(format!("{sr}P"));
    }
    body.pointer("/parameters/resolution").and_then(Value::as_str).map(str::to_string)
}

/// The model DashScope billed the task as (`usage.served_model`, Wan 3.0
/// prime: "实际提供服务的模型，用于计量计费…降级时为 wan3.0-video").
fn served_model(task: &Value) -> Option<&str> {
    task.pointer("/usage/served_model").and_then(Value::as_str).filter(|m| !m.is_empty())
}

/// CNY per second of `tier` in `table` (the highest when unknown).
fn per_second(table: &[(&str, f64)], tier: Option<&str>) -> f64 {
    let top = table.last().map_or(0.0, |(_, p)| *p);
    tier.and_then(|t| table.iter().find(|(x, _)| x.eq_ignore_ascii_case(t))).map_or(top, |(_, p)| *p)
}

/// CNY of `seconds` at the price of the output's resolution.
pub fn cost_cny(spec: &Spec, seconds: f64, tier: Option<&str>) -> f64 {
    seconds * per_second(spec.price, tier)
}

/// CNY of a finished task: its billed seconds at the price of its resolution;
/// where input video has its own price (happywan-prime), its seconds at that
/// price and the output's at the output price.
fn task_cny(spec: &Spec, u: &Value, tier: Option<&str>) -> Option<f64> {
    let secs = |k: &str| u.get(k).and_then(Value::as_f64);
    if !spec.input_price.is_empty()
        && let (Some(input), Some(output)) = (secs("input_video_duration"), secs("output_video_duration"))
    {
        return Some(input * per_second(spec.input_price, tier) + cost_cny(spec, output, tier));
    }
    Some(cost_cny(spec, billed_seconds(u)?, tier))
}

fn usage(p: &Prepared, task: &Value, cny_per_usd: f64) -> Usage {
    let u = task.get("usage").cloned().unwrap_or(Value::Null);
    // "计费按该字段返回的模型计算": a served model outside the table has no known price.
    let priced = match served_model(task) {
        Some(m) => spec(m),
        None => spec(&p.model),
    };
    let cost = priced
        .and_then(|s| task_cny(s, &u, billed_tier(task, &p.body).as_deref()))
        .and_then(|c| usd(c, Currency::Cny, cny_per_usd));
    Usage {
        cost_usd: cost,
        cost_source: if cost.is_some() { CostSource::Estimated } else { CostSource::Unknown },
        raw: u,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;

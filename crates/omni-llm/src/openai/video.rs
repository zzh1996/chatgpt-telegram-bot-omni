//! Video understanding on GPT-6.3 Astra (video understanding guide, files
//! reference, 2026-12-12; docs/research/openai.md §6.3), and the uploads it
//! needs.
//!
//! A user's video goes up to the Files API (`purpose: user_data`) and the
//! request references it (`input_video_reference`, `execution: "server"`)
//! with the hosted `video_read` tool. The model reads the video's metadata,
//! then segments of frames and soundtrack; each call and its result come back
//! as output items (`video_metadata_call`, `video_read_call` and their
//! `_output` items), billed as input tokens, no fee per read.
//!
//! - Uploads ([`Uploads`]) expire 30 days after they were made, the longest
//!   the Files API allows (the bot keeps the video in its blob store). Every
//!   request of a conversation must name a video by the same file id, or its
//!   prefix changes: the prompt cache misses and, from GPT-6.2 on, OpenAI
//!   withholds the earlier answers' reasoning. So each answer keeps the files
//!   its request used (`uploads` in its native payload, by content hash), and
//!   later requests reuse them while they stay valid. One that expired is
//!   uploaded again, and the replayed calls that named the old file id name
//!   the new one, so the API sees one consistent conversation (whether it
//!   would take a replayed call naming an expired file is not documented);
//!   its prefix changes that once. Audio too large to send inline goes up the
//!   same way (`input_audio` with a `file_id`).
//! - Replay ([`stash`], [`restore`]): a read's result carries its frames (PNG)
//!   and the segment's whole soundtrack (`audio/pcm`, about 48 KB a second)
//!   inline. They go to the blob store ([`StreamEvent::Stash`]) and the native
//!   payload keeps their hashes; later requests put them back byte for byte,
//!   so the replayed items are exactly what the API returned.

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use omni_core::BlobRef;
use omni_core::content::Turn;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{ErrorKind, LlmError, Retry};
use crate::event::StreamEvent;
use crate::provider::DirectConfig;
use crate::{BlobLoader, EventSink, provider};

/// Files expire this long after their upload: 30 days, the most the Files
/// API allows (`expires_after.seconds` ≤ 2,592,000).
pub(crate) const EXPIRES_AFTER: i64 = 30 * 24 * 3600;

/// A file is reused only while it stays valid this much longer: the request,
/// and the reads the model makes during it, must end before it expires.
const MARGIN: i64 = 3600;

/// The Files API's limit per file ("Individual files can be up to 512 MB").
pub(crate) const FILE_MAX: u64 = 512 * 1_000_000;

/// Decoded audio in one request, "across all recordings, including audio
/// from earlier turns and tool results" (audio understanding guide).
pub(crate) const AUDIO_PER_REQUEST: u64 = 64 * 1024 * 1024;

/// The file id a content item carries until its file is uploaded.
const PENDING: &str = "omni-upload:";

/// A file a request needs uploaded: a video, or audio too large to inline.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Upload {
    pub blob: BlobRef,
    pub filename: String,
    /// The type it goes up as.
    pub mime: String,
}

impl Upload {
    /// The id its content item carries until it is uploaded ([`Resolved::apply`]).
    pub fn pending_id(&self) -> String {
        format!("{PENDING}{}", self.blob.sha256)
    }
}

/// A file uploaded for a conversation's media, as each answer keeps it
/// (`uploads` in its native payload).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Uploaded {
    /// SHA-256 of the content (the blob it went up from).
    pub sha256: String,
    pub file_id: String,
    /// When OpenAI deletes it (Unix time).
    pub expires_at: i64,
}

/// The Unix time now.
pub(crate) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The files of a request: the id for each content hash, and the file ids of
/// earlier uploads of the same content that replayed items name.
#[derive(Debug, Default)]
pub(crate) struct Resolved {
    ids: HashMap<String, String>,
    renamed: HashMap<String, String>,
}

impl Resolved {
    /// Pending ids become file ids; replayed video calls that name an earlier
    /// upload of the same video name the current one.
    pub fn apply(&self, input: &mut [Value]) {
        for item in input {
            if let Some(content) = item.get_mut("content").and_then(Value::as_array_mut) {
                for part in content {
                    let Some(sha) = part.get("file_id").and_then(Value::as_str).and_then(|f| f.strip_prefix(PENDING))
                    else {
                        continue;
                    };
                    if let Some(id) = self.ids.get(sha) {
                        part["file_id"] = json!(id);
                    }
                }
            } else if matches!(item["type"].as_str(), Some("video_metadata_call" | "video_read_call"))
                && let Some(new) = item.get("file_id").and_then(Value::as_str).and_then(|f| self.renamed.get(f))
            {
                item["file_id"] = json!(new);
            }
        }
    }
}

/// The files this process uploaded or found in conversations, by file id.
#[derive(Debug, Default)]
pub(crate) struct Uploads(Mutex<HashMap<String, Uploaded>>);

impl Uploads {
    fn remember(&self, u: &Uploaded, now: i64) {
        let mut known = self.0.lock();
        known.retain(|_, k| k.expires_at > now);
        known.insert(u.file_id.clone(), u.clone());
    }

    /// The latest valid file this process knows for a content hash.
    fn known(&self, sha: &str, now: i64) -> Option<Uploaded> {
        let known = self.0.lock();
        known.values().filter(|u| u.sha256 == sha && u.expires_at > now + MARGIN).max_by_key(|u| u.expires_at).cloned()
    }

    /// The file for each upload `needed`: the one the conversation's latest
    /// answer used while it stays valid, else one this process uploaded, else
    /// a new upload.
    pub async fn resolve(
        &self,
        needed: &[Upload],
        history: &[Turn],
        http: &reqwest::Client,
        cfg: &DirectConfig,
        blobs: &dyn BlobLoader,
        now: i64,
    ) -> Result<Resolved, LlmError> {
        // What earlier answers used, oldest first.
        let recorded: Vec<Uploaded> = history
            .iter()
            .filter_map(|t| t.native.as_ref().filter(|n| n.dialect == super::DIALECT))
            .filter_map(|n| n.payload.get("uploads").and_then(Value::as_array))
            .flatten()
            .filter_map(|u| serde_json::from_value(u.clone()).ok())
            .collect();
        let mut r = Resolved::default();
        for u in needed {
            let sha = &u.blob.sha256;
            if r.ids.contains_key(sha) {
                continue;
            }
            let latest = recorded.iter().rev().find(|k| k.sha256 == *sha).filter(|k| k.expires_at > now + MARGIN);
            let file = match latest.cloned().or_else(|| self.known(sha, now)) {
                Some(f) => f,
                None => {
                    let bytes = provider::load(blobs, &u.blob).await?;
                    upload(http, cfg, u, bytes, now).await?
                }
            };
            self.remember(&file, now);
            for old in recorded.iter().filter(|k| k.sha256 == *sha && k.file_id != file.file_id) {
                r.renamed.insert(old.file_id.clone(), file.file_id.clone());
            }
            r.ids.insert(sha.clone(), file.file_id);
        }
        Ok(r)
    }

    /// The files `body` references (its user messages' `file_id`s), for the
    /// answer's native payload: later requests send the same ones.
    pub fn used_in(&self, body: &Value) -> Option<Value> {
        let known = self.0.lock();
        let mut used: Vec<&Uploaded> = Vec::new();
        for item in body.get("input").and_then(Value::as_array).into_iter().flatten() {
            for part in item.get("content").and_then(Value::as_array).into_iter().flatten() {
                if let Some(u) = part.get("file_id").and_then(Value::as_str).and_then(|f| known.get(f))
                    && !used.contains(&u)
                {
                    used.push(u);
                }
            }
        }
        (!used.is_empty()).then(|| json!(used))
    }
}

/// Upload one file (`purpose: user_data`, expiring after [`EXPIRES_AFTER`]).
/// The request is not sent without its files, and a failed preparation is
/// not retried by the bot: a transient failure is tried twice more here.
async fn upload(
    http: &reqwest::Client,
    cfg: &DirectConfig,
    u: &Upload,
    bytes: Vec<u8>,
    now: i64,
) -> Result<Uploaded, LlmError> {
    let mut pause = Duration::from_secs(1);
    let mut attempt = 1;
    loop {
        match upload_once(http, cfg, u, bytes.clone(), now).await {
            Ok(f) => return Ok(f),
            Err(e) if attempt < 3 && e.retry != Retry::Never => {
                tracing::warn!(error = %e, file = %u.filename, attempt, "upload to OpenAI failed; trying again");
                let wait = match e.retry {
                    Retry::After(s) => Duration::from_secs(s.min(30)),
                    _ => pause,
                };
                tokio::time::sleep(wait).await;
                pause *= 3;
                attempt += 1;
            }
            Err(mut e) => {
                e.message = format!("uploading {} to OpenAI's Files API failed: {}", u.filename, e.message);
                return Err(e);
            }
        }
    }
}

async fn upload_once(
    http: &reqwest::Client,
    cfg: &DirectConfig,
    u: &Upload,
    bytes: Vec<u8>,
    now: i64,
) -> Result<Uploaded, LlmError> {
    let size = bytes.len();
    let file = reqwest::multipart::Part::bytes(bytes)
        .file_name(u.filename.clone())
        .mime_str(&u.mime)
        .map_err(|e| LlmError::request(format!("bad media type {}: {e}", u.mime)))?;
    let form = reqwest::multipart::Form::new()
        .text("purpose", "user_data")
        .text("expires_after[anchor]", "created_at")
        .text("expires_after[seconds]", EXPIRES_AFTER.to_string())
        .part("file", file);
    let request = http.post(cfg.url("/files")).bearer_auth(&cfg.api_key).multipart(form).send();
    let resp = match tokio::time::timeout(cfg.idle_timeout, request).await {
        Err(_) => return Err(LlmError::new(ErrorKind::Timeout, Retry::Backoff, "the upload did not finish in time")),
        Ok(Err(e)) => return Err(LlmError::network(format!("upload failed: {e}"))),
        Ok(Ok(r)) => r,
    };
    let status = resp.status().as_u16();
    let retry_after =
        resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse().ok());
    let text = resp.text().await.map_err(|e| LlmError::network(format!("upload response read error: {e}")))?;
    if !(200..300).contains(&status) {
        return Err(crate::chatstream::http_error(status, retry_after, &text, super::error_from_json));
    }
    let body: Value = serde_json::from_str(&text).map_err(|e| {
        LlmError::new(ErrorKind::Decode, Retry::Backoff, format!("bad JSON from the Files API: {e}"))
            .with_details(Value::String(text.chars().take(4000).collect()))
    })?;
    let Some(file_id) = body.get("id").and_then(Value::as_str) else {
        return Err(
            LlmError::new(ErrorKind::Decode, Retry::Never, "the Files API returned no file id").with_details(body)
        );
    };
    let created = body.get("created_at").and_then(Value::as_i64).unwrap_or(now);
    let expires_at = body.get("expires_at").and_then(Value::as_i64).unwrap_or(created + EXPIRES_AFTER);
    tracing::info!(file_id, file = %u.filename, size, expires_at, "uploaded to OpenAI's Files API");
    Ok(Uploaded { sha256: u.blob.sha256.clone(), file_id: file_id.to_string(), expires_at })
}

// ------------------------------------------------------------------ replay

/// The key of a stashed data URL in a native payload: `{"$blob": <BlobRef>,
/// "$prefix": "data:audio/pcm;base64,"}`.
const BLOB: &str = "$blob";
const PREFIX: &str = "$prefix";

/// Whether a native output item carries media [`stash`] moves.
fn stashable(item: &Value) -> bool {
    item.get("type").and_then(Value::as_str) == Some("video_read_call_output")
}

/// `data:<mime>[;…];base64,<data>` → (the part up to the comma, the bytes,
/// the media type), when encoding the bytes again gives back exactly `data`.
fn split_data_url(s: &str) -> Option<(&str, Vec<u8>, String)> {
    let comma = s.find(',')?;
    let (head, data) = (&s[..=comma], &s[comma + 1..]);
    let meta = head.strip_prefix("data:")?.strip_suffix(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    if base64::engine::general_purpose::STANDARD.encode(&bytes) != data {
        return None;
    }
    let mime = meta.split(';').next().filter(|m| !m.is_empty()).unwrap_or("application/octet-stream");
    Some((head, bytes, mime.to_string()))
}

/// Move the frames and soundtracks of the video reads in `payload` (an
/// answer's native output) to the blob store: each large data URL becomes a
/// reference to its bytes, which go to `sink` ([`StreamEvent::Stash`]).
/// Only what [`restore`] rebuilds exactly (standard base64) moves.
pub(crate) fn stash(payload: &mut Value, sink: &mut dyn EventSink) {
    fn walk(v: &mut Value, sink: &mut dyn EventSink) {
        match v {
            Value::String(s) if s.len() >= omni_core::json::BLOB_THRESHOLD => {
                if let Some((head, bytes, mime)) = split_data_url(s) {
                    let blob = BlobRef::for_bytes(&bytes, mime.clone());
                    let head = head.to_string();
                    sink.event(StreamEvent::Stash { data: bytes, mime });
                    *v = json!({BLOB: blob, PREFIX: head});
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, sink)),
            Value::Object(o) => o.values_mut().for_each(|x| walk(x, sink)),
            _ => {}
        }
    }
    for item in payload.get_mut("output").and_then(Value::as_array_mut).into_iter().flatten() {
        if stashable(item)
            && let Some(out) = item.get_mut("output")
        {
            walk(out, sink);
        }
    }
}

/// An earlier answer's output items as the API returned them: what [`stash`]
/// moved out put back. Adds the decoded size of their soundtracks
/// (`audio/pcm`) to `soundtrack`: OpenAI counts them toward its audio limit.
pub(crate) async fn restore(
    items: &[Value],
    blobs: &dyn BlobLoader,
    soundtrack: &mut u64,
) -> Result<Vec<Value>, LlmError> {
    fn refs(v: &Value, out: &mut Vec<BlobRef>, soundtrack: &mut u64) {
        match v {
            Value::Object(o) if o.len() == 2 && o.contains_key(PREFIX) => {
                if let Some(b) = o.get(BLOB).and_then(|b| serde_json::from_value::<BlobRef>(b.clone()).ok()) {
                    if b.mime == "audio/pcm" {
                        *soundtrack += b.size;
                    }
                    out.push(b);
                }
            }
            Value::String(s) if s.starts_with("data:audio/pcm") => {
                let data = s.split_once(',').map_or("", |(_, d)| d);
                *soundtrack += (data.len() / 4 * 3) as u64;
            }
            Value::Array(a) => a.iter().for_each(|x| refs(x, out, soundtrack)),
            Value::Object(o) => o.values().for_each(|x| refs(x, out, soundtrack)),
            _ => {}
        }
    }
    fn put_back(v: &mut Value, loaded: &HashMap<String, Vec<u8>>) {
        match v {
            Value::Object(o) if o.len() == 2 && o.contains_key(PREFIX) => {
                let sha = o.get(BLOB).and_then(|b| b.get("sha256")).and_then(Value::as_str);
                if let (Some(bytes), Some(head)) =
                    (sha.and_then(|s| loaded.get(s)), o.get(PREFIX).and_then(Value::as_str))
                {
                    *v = Value::String(format!("{head}{}", base64::engine::general_purpose::STANDARD.encode(bytes)));
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| put_back(x, loaded)),
            Value::Object(o) => o.values_mut().for_each(|x| put_back(x, loaded)),
            _ => {}
        }
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let mut item = item.clone();
        if stashable(&item) {
            let mut wanted = Vec::new();
            refs(&item, &mut wanted, soundtrack);
            let mut loaded = HashMap::new();
            for b in wanted {
                let bytes = blobs.load(&b).await.map_err(|e| {
                    LlmError::request(format!(
                        "an earlier video read cannot be sent again: its frames or soundtrack are missing from the \
                         bot's store ({b}: {e:#})"
                    ))
                })?;
                loaded.insert(b.sha256, bytes);
            }
            put_back(&mut item, &loaded);
        }
        out.push(item);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::wire::tests::MemBlobs;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// A read's result as the API returns it (live shape, 2026-12-12).
    fn read_output(frames: &[Vec<u8>], pcm: &[u8]) -> Value {
        let frames: Vec<Value> = frames
            .iter()
            .enumerate()
            .map(|(i, f)| json!({"image_url": format!("data:image/png;base64,{}", b64(f)), "timestamp_seconds": i as f64}))
            .collect();
        json!({"call_id": "call_r", "execution": "server", "id": "vrco_1", "status": "completed", "type": "video_read_call_output",
            "output": {"audio": {"audio_url": format!("data:audio/pcm;base64,{}", b64(pcm)), "start_seconds": 0.0}, "frames": frames}})
    }

    #[tokio::test]
    async fn read_media_leave_the_payload_and_come_back_byte_for_byte() {
        let frames = vec![vec![1u8; 3000], vec![2u8; 3000], vec![3u8; 10]];
        let pcm = vec![7u8; 192_000];
        let meta = json!({"call_id": "call_m", "execution": "server", "id": "vmc_1", "type": "video_metadata_call", "file_id": "file-a"});
        let read = read_output(&frames, &pcm);
        let original = json!({"id": "resp_1", "output": [meta.clone(), read.clone()]});
        let mut payload = original.clone();
        let mut stashed = Vec::new();
        let mut sink = |e: StreamEvent| {
            if let StreamEvent::Stash { data, mime } = e {
                stashed.push((BlobRef::for_bytes(&data, mime.clone()), data));
            } else {
                panic!("{e:?}");
            }
        };
        stash(&mut payload, &mut sink);
        // The two large frames and the soundtrack went to the store; the tiny frame stays inline.
        let mut kinds: Vec<(&str, u64)> = stashed.iter().map(|(b, _)| (b.mime.as_str(), b.size)).collect();
        kinds.sort();
        assert_eq!(kinds, [("audio/pcm", 192_000), ("image/png", 3000), ("image/png", 3000)]);
        let out = &payload["output"][1]["output"];
        assert_eq!(out["audio"]["audio_url"]["$prefix"], "data:audio/pcm;base64,");
        assert_eq!(out["audio"]["audio_url"]["$blob"]["size"], 192_000);
        assert_eq!(out["frames"][0]["image_url"]["$blob"]["mime"], "image/png");
        assert!(out["frames"][2]["image_url"].as_str().unwrap().starts_with("data:image/png;base64,"));
        assert_eq!(payload["output"][0], meta, "other items are untouched");
        assert!(payload.to_string().len() < 2_000, "the payload keeps references only");
        // Replay: exactly the items the API returned, and the soundtrack's size counted.
        let items = payload["output"].as_array().unwrap();
        let mut soundtrack = 0;
        let back = restore(items, &MemBlobs(stashed.clone()), &mut soundtrack).await.unwrap();
        assert_eq!(Value::Array(back), original["output"]);
        assert_eq!(soundtrack, 192_000);
        // Payloads stored before (inline) replay as they are, their soundtrack counted too.
        let mut soundtrack = 0;
        let back = restore(original["output"].as_array().unwrap(), &MemBlobs(vec![]), &mut soundtrack).await.unwrap();
        assert_eq!(Value::Array(back), original["output"]);
        assert_eq!(soundtrack, 192_000);
        // A blob gone from the store: said, not sent without it.
        let e = restore(items, &MemBlobs(stashed[..2].to_vec()), &mut 0).await.unwrap_err();
        assert!(e.message.starts_with("an earlier video read cannot be sent again"), "{}", e.message);
    }

    #[test]
    fn only_exact_base64_moves() {
        let data = b64(&[9u8; 3000]);
        assert!(split_data_url(&format!("data:image/png;base64,{data}")).is_some());
        // Line breaks or missing padding would not come back the same: left inline.
        let broken = format!("data:image/png;base64,{}\n{}", &data[..100], &data[100..]);
        assert!(split_data_url(&broken).is_none());
        assert!(
            split_data_url(&format!("data:audio/pcm;base64,{}", b64(&[1u8; 3001]).trim_end_matches('='))).is_none()
        );
        assert!(split_data_url("https://example.com/a.png").is_none());
        let mut payload =
            json!({"output": [{"type": "video_read_call_output", "output": {"frames": [{"image_url": broken}]}}]});
        let before = payload.clone();
        stash(&mut payload, &mut |e: StreamEvent| panic!("{e:?}"));
        assert_eq!(payload, before);
    }

    fn turn_with_uploads(uploads: Value) -> Turn {
        let mut t = Turn::assistant_text("ok");
        t.native = Some(omni_core::content::NativeOutput {
            dialect: super::super::DIALECT.into(),
            model: "gpt-6.3-astra".into(),
            payload: json!({"output": [], "uploads": uploads}),
            context_tokens: None,
        });
        t
    }

    fn cfg(base: &str) -> DirectConfig {
        DirectConfig {
            api_key: "sk-test".into(),
            base_url: base.into(),
            connect_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(5),
            max_tokens_cap: None,
            cny_per_usd: 7.1,
            long_decode_budget: 393_216,
        }
    }

    #[tokio::test]
    async fn files_are_reused_while_valid_and_uploaded_again_when_expired() {
        use crate::openai::media::tests::serve_seq;
        let video = BlobRef::for_bytes(b"....ftypmp42 video", "video/mp4");
        let needed = vec![Upload { blob: video.clone(), filename: "clip.mp4".into(), mime: "video/mp4".into() }];
        let blobs = MemBlobs(vec![(video.clone(), b"....ftypmp42 video".to_vec())]);
        let now = 1_800_000_000;
        let reply = |id: &str| {
            let body = json!({"id": id, "object": "file", "bytes": 18, "created_at": now, "expires_at": now + EXPIRES_AFTER,
                "filename": "clip.mp4", "purpose": "user_data", "status": "processed"});
            (200, "application/json", body.to_string().into_bytes())
        };
        let (base, got) = serve_seq(vec![reply("file-new"), reply("file-other")]).await;
        let http = reqwest::Client::new();
        let cfg = cfg(&base);
        let pending = needed[0].pending_id();
        let request = |file_id: &str| {
            vec![
                json!({"type": "message", "role": "user", "content": [
                    {"type": "input_video_reference", "execution": "server", "file_id": file_id},
                    {"type": "input_text", "text": "what happens?"}]}),
                json!({"type": "video_metadata_call", "call_id": "call_m", "execution": "server", "id": "vmc_1", "file_id": "file-old"}),
                json!({"type": "video_read_call", "call_id": "call_r", "execution": "server", "id": "vrc_1", "file_id": "file-old", "status": "completed"}),
            ]
        };

        // The latest answer's file, still valid: reused, nothing uploaded, nothing renamed.
        let history = vec![turn_with_uploads(
            json!([{"sha256": video.sha256, "file_id": "file-old", "expires_at": now + 86_400}]),
        )];
        let r = Uploads::default().resolve(&needed, &history, &http, &cfg, &blobs, now).await.unwrap();
        let mut input = request(&pending);
        r.apply(&mut input);
        assert_eq!(input, request("file-old"));
        assert!(got.lock().unwrap().is_empty());

        // Expired (or about to): uploaded again; the replayed calls name the new file.
        let uploads = Uploads::default();
        let history =
            vec![turn_with_uploads(json!([{"sha256": video.sha256, "file_id": "file-old", "expires_at": now + 60}]))];
        let r = uploads.resolve(&needed, &history, &http, &cfg, &blobs, now).await.unwrap();
        let mut input = request(&pending);
        r.apply(&mut input);
        assert_eq!(input[0]["content"][0]["file_id"], "file-new");
        assert_eq!((input[1]["file_id"].clone(), input[2]["file_id"].clone()), (json!("file-new"), json!("file-new")));
        assert_eq!(input[0]["content"][1], json!({"type": "input_text", "text": "what happens?"}));
        {
            let got = got.lock().unwrap();
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].0, "POST /v1/files");
            assert_eq!(got[0].1.as_deref(), Some("Bearer sk-test"));
            // The multipart form: purpose, the 30-day expiry, the file with its name and type.
            let form = got[0].2.as_str().unwrap();
            for field in [
                "name=\"purpose\"\r\n\r\nuser_data\r\n",
                "name=\"expires_after[anchor]\"\r\n\r\ncreated_at\r\n",
                "name=\"expires_after[seconds]\"\r\n\r\n2592000\r\n",
                "name=\"file\"; filename=\"clip.mp4\"\r\nContent-Type: video/mp4\r\n\r\n....ftypmp42 video\r\n",
            ] {
                assert!(form.contains(field), "{field:?} in {form}");
            }
        }
        // The answer keeps the file it used, so the next request sends the same id.
        let body = json!({"input": input});
        assert_eq!(
            uploads.used_in(&body),
            Some(json!([{"sha256": video.sha256, "file_id": "file-new", "expires_at": now + EXPIRES_AFTER}]))
        );
        // A conversation with no record of it (the answer failed): this process's upload, not another.
        let r = uploads.resolve(&needed, &[], &http, &cfg, &blobs, now).await.unwrap();
        let mut input = request(&pending);
        r.apply(&mut input);
        assert_eq!(input[0]["content"][0]["file_id"], "file-new");
        assert_eq!(got.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn failed_uploads_say_which_file() {
        use crate::openai::media::tests::serve_seq;
        let video = BlobRef::for_bytes(b"x", "video/x-msvideo");
        let needed = vec![Upload { blob: video.clone(), filename: "a.avi".into(), mime: "video/x-msvideo".into() }];
        let blobs = MemBlobs(vec![(video, b"x".to_vec())]);
        let err = br#"{"error": {"message": "Invalid file format.", "type": "invalid_request_error", "param": "file", "code": null}}"#;
        let (base, got) = serve_seq(vec![(400, "application/json", err.to_vec())]).await;
        let e = Uploads::default()
            .resolve(&needed, &[], &reqwest::Client::new(), &cfg(&base), &blobs, now())
            .await
            .unwrap_err();
        assert_eq!(e.message, "uploading a.avi to OpenAI's Files API failed: Invalid file format.");
        assert_eq!((e.status, e.retry), (Some(400), Retry::Never));
        assert_eq!(got.lock().unwrap().len(), 1, "not tried again");
    }
}

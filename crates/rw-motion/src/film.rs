//! `rw-motion film`: one video per scene of a project, as `docs/SLICE.md` describes.
//!
//! Reads `<project>/script.json` and `<project>/voice/timeline.json`, writes
//! `<project>/render/<scene_id>.mp4` (picture only) and a small `<scene_id>.json` beside it that
//! records what the video was made from. A scene whose inputs have not changed is skipped.
//!
//! What counts as a scene's inputs: its template (name and source), its params, its length in frames,
//! where each of its sentences starts and ends *relative to the scene*, the frame size and rate, and
//! the encoder settings. Its position in the film does not count, so editing one scene never
//! re-renders the scenes after it.

use std::io::{Read, Write};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, sync_channel};
use std::time::Instant;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use skia_safe::{
    AlphaType, ColorType, IRect, ImageInfo, Surface,
    gpu::SyncCpu,
    image::{AsyncReadResult, RescaleGamma, RescaleMode},
};

#[path = "../../film-format.rs"]
mod canvas;
use canvas::{FORMATS, FilmFormat};
use crate::templates::{self, Template};
use crate::{Backend, Engine, Gpu, gpu::read_rgba, yuv};

/// x264 settings for the 1080p scene videos. The 4:2:2 10-bit master settings return with 4K export.
/// Every scene uses the same settings, so the scene files can be joined without re-encoding.
pub(super) const ENCODE: &[&str] = &[
    "-c:v", "libx264", "-preset", "medium", "-crf", "16", "-profile:v", "high", "-pix_fmt", "yuv420p", "-bf", "2",
    "-x264-params", "aq-mode=3:aq-strength=0.8:colorprim=bt709:transfer=bt709:colormatrix=bt709:chromaloc=1",
];
pub(super) const COLOR_TAGS: &[&str] = &["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Device {
    /// Direct3D 12, then Vulkan, then the CPU rasteriser: whichever starts first
    Auto,
    Cpu,
}

pub struct FilmArgs {
    pub project: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub device: Device,
    /// part of a GPU's name, to pick one of several (testing only)
    pub adapter: Option<String>,
    pub only: Option<String>,
    /// path of the ffmpeg program; required as soon as a scene has to be rendered
    pub ffmpeg: Option<PathBuf>,
    /// validate and plan, render nothing (`rw-motion check`)
    pub check_only: bool,
    pub burn_captions: bool,
}

/// A failure, as the one JSON line the command prints: a short stable `code` and a plain `message`.
#[derive(Debug)]
pub struct FilmError {
    pub code: &'static str,
    pub message: String,
}
impl std::fmt::Display for FilmError {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{}",self.message)}
}
impl std::error::Error for FilmError {}

fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T, FilmError> {
    Err(FilmError { code, message: message.into() })
}

/// One scene, ready to render.
pub struct ScenePlan {
    pub id: String,
    pub(crate) picture: Picture,
    pub params: Value,
    pub frames: u64,
    /// sentence (start, end) in seconds from the start of the scene, to the millisecond
    pub sentences: Vec<(f64, f64)>,
    pub input_hash: String,
    pub(crate) captions: Vec<crate::caption_track::Cue>,
}

pub(crate) enum Picture {
    Template(&'static Template),
    Layers(crate::composition::Plan),
}

impl ScenePlan {
    fn receipt_name(&self)->String {
        rw_core::scenes::receipt_name(&self.id,matches!(self.picture,Picture::Layers(_)))
    }
    fn name(&self) -> &'static str {
        match &self.picture { Picture::Template(t) => t.name, Picture::Layers(_) => "composition" }
    }
    /// What the template sees as `SCENE`.
    fn scene_json(&self, fps: u32, format: FilmFormat, content_bottom: Option<f32>) -> Value {
        json!({
            "params": self.params,
            "width": format.width,
            "height": format.height,
            "contentBottom": content_bottom,
            "duration": self.frames as f64 / fps as f64,
            "fps": fps,
            "sentences": self.sentences.iter().map(|(a, b)| json!({ "start": a, "end": b })).collect::<Vec<_>>(),
        })
    }
}

fn read_json(path: &Path, code: &'static str, what: &str) -> Result<Value, FilmError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return fail(code, format!("cannot read {what} at {}: {e}", path.display())),
    };
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v) => Ok(v),
        Err(e) => fail(code, format!("{what} is not valid JSON ({}): {e}", path.display())),
    }
}

/// JSON with object keys sorted, so the same params always hash the same.
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String((*k).clone()).to_string());
                out.push(':');
                canonical(&m[*k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

pub(super) fn sha(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Reads and checks the project, and works out every scene's length and input hash.
pub fn plan(project: &Path, width: u32, height: u32, fps: u32) -> Result<Vec<ScenePlan>, FilmError> {
    plan_with_decoder(project, width, height, fps, None)
}

fn plan_with_decoder(project: &Path, width: u32, height: u32, fps: u32, decoder: Option<&Path>) -> Result<Vec<ScenePlan>, FilmError> {
    if !project.is_dir() {
        return fail("no_project", format!("project folder not found: {}", project.display()));
    }
    let script = read_json(&project.join("script.json"), "bad_script", "script.json")?;
    if script.get("version").is_some() {
        return crate::composition::plans(project, width, height, fps, decoder)
            .map_err(|e| FilmError { code:"invalid_composition", message:format!("{e:#}") });
    }
    let timeline = read_json(&project.join("voice").join("timeline.json"), "bad_timeline", "voice/timeline.json")?;
    let Some(scenes) = script.get("scenes").and_then(Value::as_array).filter(|a| !a.is_empty()) else {
        return fail("bad_script", "script.json needs a non-empty \"scenes\" list");
    };
    let Some(tl_scenes) = timeline.get("scenes").and_then(Value::as_array) else {
        return fail("bad_timeline", "voice/timeline.json needs a \"scenes\" list");
    };
    let prelude_hash = sha(&[templates::PRELUDE]);
    let encode = [ENCODE, COLOR_TAGS].concat().join(" ");
    let mut plans: Vec<ScenePlan> = Vec::new();
    for (n, sc) in scenes.iter().enumerate() {
        let Some(id) = sc.get("id").and_then(Value::as_str).filter(|s| valid_id(s)) else {
            return fail("bad_script", format!("scene {} in script.json needs an \"id\" made of letters, digits, _ or -", n + 1));
        };
        if plans.iter().any(|p| p.id == id) {
            return fail("bad_script", format!("scene id \"{id}\" is used twice in script.json"));
        }
        let name = sc.get("template").and_then(Value::as_str).unwrap_or("");
        let Some(template) = templates::get(name) else {
            return fail("unknown_template", format!("scene {id}: there is no template \"{name}\" (templates: {})", templates::names().join(", ")));
        };
        let params = sc.get("params").cloned().unwrap_or_else(|| json!({}));
        let errs = templates::validate(template, &params);
        if !errs.is_empty() {
            return fail("bad_params", format!("scene {id} ({name}): {}", errs.join("; ")));
        }
        let narration: Vec<&str> = sc.get("narration").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let listed = sc.get("narration").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
        if narration.is_empty() || narration.len() != listed || narration.iter().any(|s| s.trim().is_empty()) {
            return fail("bad_script", format!("scene {id}: \"narration\" must be a list of at least one sentence"));
        }

        // timing: this scene's entry in the voice timeline
        let Some(tl) = tl_scenes.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(id)) else {
            return fail("timeline_mismatch", format!("scene {id} is in script.json but not in voice/timeline.json; run the narrator first"));
        };
        let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
        let (Some(start), Some(end)) = (num(tl, "start"), num(tl, "end")) else {
            return fail("bad_timeline", format!("scene {id}: voice/timeline.json needs numeric \"start\" and \"end\" in seconds"));
        };
        if !(end > start) || end - start > 1800.0 {
            return fail("bad_timeline", format!("scene {id}: \"end\" ({end}) must be after \"start\" ({start}), and a scene may not exceed 30 minutes"));
        }
        let frames = ((end - start) * fps as f64).round() as u64;
        if frames == 0 {
            return fail("bad_timeline", format!("scene {id}: it is shorter than one frame"));
        }
        let tl_sentences = tl.get("sentences").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        if tl_sentences.len() != narration.len() {
            return fail(
                "timeline_mismatch",
                format!("scene {id}: script.json has {} sentence(s) but voice/timeline.json has {}; run the narrator again", narration.len(), tl_sentences.len()),
            );
        }
        let mut sentences = Vec::new();
        let mut prev = start - 0.05;
        for (i, s) in tl_sentences.iter().enumerate() {
            let (Some(a), Some(b)) = (num(s, "start"), num(s, "end")) else {
                return fail("bad_timeline", format!("scene {id}, sentence {}: needs numeric \"start\" and \"end\" in seconds", i + 1));
            };
            if !(b > a) || a < prev || b > end + 0.05 {
                return fail(
                    "bad_timeline",
                    format!("scene {id}, sentence {}: its times ({a} to {b}) must be in order and inside the scene ({start} to {end}); all times are seconds from the start of the film", i + 1),
                );
            }
            prev = b - 0.05; // the next sentence may not start before this one ends
            let ms = |x: f64| ((x - start) * 1000.0).round() / 1000.0;
            sentences.push((ms(a).max(0.0), ms(b)));
        }

        let mut canon = String::new();
        canonical(&params, &mut canon);
        let timing: Vec<String> = sentences.iter().map(|(a, b)| format!("{a:.3}-{b:.3}")).collect();
        let input_hash = sha(&[
            "rw-motion scene v1",
            env!("CARGO_PKG_VERSION"),
            template.name,
            template.source,
            &prelude_hash,
            &canon,
            &format!("{frames} frames at {fps} fps, {width}x{height}"),
            &timing.join(","),
            &encode,
        ]);
        plans.push(ScenePlan { id: id.to_string(), picture: Picture::Template(template), params, frames, sentences, input_hash, captions: Vec::new() });
    }
    Ok(plans)
}

pub(super) fn video_hash(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    if std::io::copy(&mut file, &mut hash)? == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "empty scene video"));
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// A receipt commits both the input identity and the exact encoded bytes.
fn up_to_date(render_dir: &Path, p: &ScenePlan) -> bool {
    let video = render_dir.join(format!("{}.mp4", p.id));
    let record = render_dir.join(p.receipt_name());
    let recorded = std::fs::read_to_string(&record).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(recorded) = recorded else { return false };
    recorded["input_hash"].as_str() == Some(p.input_hash.as_str())
        && recorded["output_sha256"].as_str().is_some_and(|expected| {
            video_hash(&video).is_ok_and(|actual| actual == expected)
        })
}

/// One rendered frame on its way to the encoder: a pooled CPU buffer, or the GPU's own mapped
/// transfer buffer (asynchronous readback: the render thread copies nothing).
enum Frame {
    Owned(Vec<u8>),
    Mapped(AsyncReadResult),
}

impl Frame {
    fn with_rgba<R>(&self, w: usize, h: usize, scratch: &mut Vec<u8>, f: impl FnOnce(&[u8]) -> R) -> R {
        match self {
            Frame::Owned(v) => f(v),
            Frame::Mapped(r) => {
                let (rb, p) = (r.row_bytes(0), r.data(0) as *const u8);
                if rb == w * 4 {
                    f(unsafe { std::slice::from_raw_parts(p, w * h * 4) })
                } else {
                    scratch.resize(w * h * 4, 0);
                    for y in 0..h {
                        let row = unsafe { std::slice::from_raw_parts(p.add(y * rb), w * 4) };
                        scratch[y * w * 4..(y + 1) * w * 4].copy_from_slice(row);
                    }
                    f(scratch)
                }
            }
        }
    }
}

fn spawn_ffmpeg(ffmpeg: &Path, w: usize, h: usize, fps: u32, out: &Path) -> std::io::Result<std::process::Child> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "yuv420p"]);
    cmd.args(["-s", &format!("{w}x{h}"), "-r", &fps.to_string()]).args(COLOR_TAGS).args(["-i", "-", "-an"]);
    cmd.args(ENCODE).args(["-g", &fps.to_string()]).args(COLOR_TAGS).args(["-movflags", "+faststart", "-f", "mp4"]).arg(out);
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        // never open a console window, even when the caller is a windowed app
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.spawn()
}

/// Renders one scene to `out` (a temporary name). `on_frame` is called with the number of frames drawn.
#[allow(clippy::too_many_arguments)]
fn render_scene(
    gpu: &mut Gpu,
    surface: &mut Surface,
    p: &ScenePlan,
    w: usize,
    h: usize,
    format: FilmFormat,
    fps: u32,
    ffmpeg: &Path,
    out: &Path,
    on_frame: &mut dyn FnMut(u64),
) -> Result<(), FilmError> {
    let scale = w as f32 / format.width as f32;
    let overlay = crate::captions::Overlay::for_plan(p, w, h)
        .map_err(|e| FilmError { code: "bad_captions", message: format!("{e:#}") })?;
    let content_bottom = overlay.as_ref().map(|o| o.content_bottom() / scale);
    let mut draw: Box<dyn FnMut(&mut Surface,u64)->anyhow::Result<()> + '_> = match &p.picture {
        Picture::Template(template) => {
            let mut engine = Engine::load_template(template, &p.scene_json(fps, format, content_bottom))
                .map_err(|e| FilmError { code:"template_failed", message:format!("scene {}: {e:#}",p.id) })?;
            engine.tune_for(gpu.backend);
            Box::new(move |s, i| engine.draw(crate::frame_time(i, fps as f64), s.canvas(), scale).map(|_| ()))
        }
        Picture::Layers(plan) => {
            let mut renderer = crate::composition::Renderer::new(plan,ffmpeg,w as u32,h as u32,fps)
                .map_err(|e| FilmError { code:"composition_failed", message:format!("scene {}: {e:#}",p.id) })?;
            Box::new(move |s,i| renderer.draw(s,i))
        }
    };
    let mut ff = match spawn_ffmpeg(ffmpeg, w, h, fps, out) {
        Ok(c) => c,
        Err(e) => return fail("ffmpeg_missing", format!("cannot start ffmpeg at {}: {e}", ffmpeg.display())),
    };
    let mut stdin = ff.stdin.take().expect("piped stdin");
    let mut stderr = ff.stderr.take().expect("piped stderr");
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    // render thread -> convert + write thread; owned buffers circulate back
    let use_async = gpu.ctx.is_some();
    let (frame_tx, frame_rx) = sync_channel::<Frame>(3);
    let (free_tx, free_rx) = sync_channel::<Vec<u8>>(6);
    if !use_async {
        for _ in 0..4 {
            let _ = free_tx.send(vec![0u8; w * h * 4]);
        }
    }
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        let mut yuv = vec![0u8; yuv::yuv420p8_len(w, h)];
        let mut scratch = Vec::new();
        for frame in frame_rx {
            frame.with_rgba(w, h, &mut scratch, |px| yuv::rgba_to_yuv420p8(px, w, h, &mut yuv));
            stdin.write_all(&yuv)?;
            if let Frame::Owned(buf) = frame {
                let _ = free_tx.send(buf);
            }
        }
        Ok(())
    });

    let info = ImageInfo::new((w as i32, h as i32), ColorType::RGBA8888, AlphaType::Premul, None);
    let (done_tx, done_rx) = channel::<(u64, Option<AsyncReadResult>)>();
    let mut inflight = 0usize;
    let mut drawn = 0u64;
    let mut result: Result<(), FilmError> = Ok(());
    // forwards finished readbacks to the encoder, in order; false when the encoder side has gone
    let forward = |r: Option<AsyncReadResult>, id: &str| -> Result<bool, FilmError> {
        match r {
            Some(r) => Ok(frame_tx.send(Frame::Mapped(r)).is_ok()),
            None => fail("render_failed", format!("scene {id}: the GPU did not return a frame")),
        }
    };
    'frames: for i in 0..p.frames {
        if let Err(e) = draw(surface, i) {
            result = fail("render_failed", format!("scene {} ({}), frame {i}: {e:#}", p.id, p.name()));
            break;
        }
        if let Some(overlay) = &overlay {
            overlay.draw(surface.canvas(), i * 1000 / u64::from(fps));
        }
        if use_async {
            let tx = done_tx.clone();
            surface.async_rescale_and_read_pixels(&info, IRect::from_wh(w as i32, h as i32), RescaleGamma::Src, RescaleMode::Nearest, move |r| {
                let _ = tx.send((i, r));
            });
            gpu.flush();
            inflight += 1;
            let ctx = gpu.ctx.as_mut().expect("gpu context");
            ctx.check_async_work_completion();
            loop {
                match done_rx.try_recv() {
                    Ok((_, r)) => {
                        inflight -= 1;
                        match forward(r, &p.id) {
                            Ok(true) => {}
                            Ok(false) => break 'frames, // the encoder stopped; its error is reported below
                            Err(e) => {
                                result = Err(e);
                                break 'frames;
                            }
                        }
                    }
                    Err(_) if inflight > 2 => {
                        ctx.submit(SyncCpu::Yes);
                        ctx.check_async_work_completion();
                    }
                    Err(_) => break,
                }
            }
        } else {
            let Ok(mut buf) = free_rx.recv() else { break };
            if let Err(e) = read_rgba(surface, &mut buf) {
                result = fail("render_failed", format!("scene {}: {e:#}", p.id));
                break;
            }
            if frame_tx.send(Frame::Owned(buf)).is_err() {
                break;
            }
        }
        drawn = i + 1;
        on_frame(drawn);
    }
    if use_async {
        let ctx = gpu.ctx.as_mut().expect("gpu context");
        while inflight > 0 {
            ctx.submit(SyncCpu::Yes);
            ctx.check_async_work_completion();
            while let Ok((_, r)) = done_rx.try_recv() {
                inflight -= 1;
                if result.is_ok() {
                    if let Err(e) = forward(r, &p.id) {
                        result = Err(e);
                    }
                }
            }
        }
    }
    drop(frame_tx);
    let wrote = writer.join();
    let status = ff.wait();
    let ff_err = err_thread.join().unwrap_or_default();
    result?;
    let encoder_ok = matches!(&status, Ok(s) if s.success()) && matches!(&wrote, Ok(Ok(())));
    if !encoder_ok || drawn != p.frames {
        let detail = ff_err.lines().last().unwrap_or("it stopped before the scene was complete").trim().to_string();
        return fail("ffmpeg_failed", format!("scene {}: ffmpeg did not finish the video: {detail}", p.id));
    }
    Ok(())
}

/// Writes `text` to `path` through a temporary name.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().expect("render directory"))?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

/// Runs the command. `emit` receives each progress line; the returned value is the final line.
pub(crate) fn canvas_format(w:u32,h:u32)->Result<FilmFormat,FilmError>{
    let format = FORMATS.into_iter().find(|f| {
        u64::from(w) * u64::from(f.height) == u64::from(h) * u64::from(f.width)
    }).filter(|_| {
        w.min(h) >= 180 && w.max(h) >= 320 && w % 2 == 0 && h % 2 == 0
            && u64::from(w) * u64::from(h) <= 7680 * 4320
    });
    let Some(format) = format else {
        return fail("bad_args", format!("--size {w}x{h}: use an even 16:9, 9:16, 1:1 or 4:5 size with a short edge of at least 180, a long edge of at least 320 and at most 33,177,600 pixels"));
    };
    Ok(format)
}

pub(crate) fn valid_canvas(w:u32,h:u32,fps:u32)->anyhow::Result<()>{
    canvas_format(w,h)?;
    anyhow::ensure!((1..=120).contains(&fps),"Choose 1 to 120 frames per second.");
    Ok(())
}

pub(crate) fn render_job(p:&ScenePlan,w:u32,h:u32,fps:u32,ffmpeg:&Path,directory:&Path,cpu:bool)->anyhow::Result<Value>{
    let format=canvas_format(w,h)?;
    let mut gpu=if cpu {Gpu::new(Backend::Cpu)?} else {Gpu::auto(None).0};
    let mut surface=gpu.surface(w as i32,h as i32)?;
    let video=directory.join("scene.mp4");
    use std::os::windows::fs::OpenOptionsExt;
    let pin=File::options().create_new(true).write(true).read(true).share_mode(3).open(&video)?;
    render_scene(&mut gpu,&mut surface,p,w as usize,h as usize,format,fps,ffmpeg,&video,&mut |_|{})?;
    pin.sync_all()?;
    let output=video_hash(&video)?;
    Ok(json!({"input_hash":p.input_hash,"output_sha256":output,"template":p.name(),"frames":p.frames,
        "width":w,"height":h,"fps":fps,"seconds":p.frames as f64 / fps as f64,"device":gpu.adapter}))
}

pub fn run(args: &FilmArgs, emit: &mut dyn FnMut(Value)) -> Result<Value, FilmError> {
    run_reviewed(args, None, emit)
}

pub fn run_reviewed(args: &FilmArgs, expected: Option<&str>, emit: &mut dyn FnMut(Value)) -> Result<Value, FilmError> {
    let started = Instant::now();
    let (w, h, fps) = (args.width, args.height, args.fps);
    let format=canvas_format(w,h)?;
    if !(1..=120).contains(&fps) {
        return fail("bad_args", format!("--fps {fps}: use a whole number from 1 to 120"));
    }
    let mut plans = plan_with_decoder(&args.project, w, h, fps, args.ffmpeg.as_deref())?;
    let reviewed_error = |e:anyhow::Error| FilmError {code:"picture_changed",message:format!("{e:#}")};
    let design = match plans.first().map(|p| &p.picture) {
        Some(Picture::Layers(plan)) => Some(crate::composition::reviewed_design(&plan.inputs, format.aspect_ratio, expected).map_err(reviewed_error)?),
        _ if expected.is_some() => return fail("picture_changed", "The reviewed layered script changed. Make the film again."),
        _ => None,
    };
    if args.burn_captions {
        crate::captions::attach(&args.project, &mut plans, fps).map_err(|e| FilmError { code: "bad_captions", message: format!("{e:#}") })?;
    }
    let selected: Vec<&ScenePlan> = match &args.only {
        Some(id) => {
            let one: Vec<&ScenePlan> = plans.iter().filter(|p| &p.id == id).collect();
            if one.is_empty() {
                return fail("unknown_scene", format!("--only {id}: script.json has no scene with that id"));
            }
            one
        }
        None => plans.iter().collect(),
    };
    let render_dir = args.project.join("render");
    let _publication = match plans.first().map(|p|&p.picture) {
        Some(Picture::Layers(plan)) if !args.check_only => Some(plan.inputs.prepare_output()
            .map_err(|e| FilmError { code:"write_failed", message:format!("{e:#}") })?),
        _ => None
    };
    let fresh: Vec<bool> = selected.iter().map(|p| up_to_date(&render_dir, p)).collect();
    if args.check_only {
        let scenes: Vec<Value> = selected
            .iter()
            .zip(&fresh)
            .map(|(p, f)| json!({ "id": p.id, "template": p.name(), "frames": p.frames, "seconds": p.frames as f64 / fps as f64, "up_to_date": f, "input_hash":p.input_hash }))
            .collect();
        return Ok(json!({ "ok": true, "stage": "check", "width": w, "height": h, "aspect_ratio": format.aspect_ratio, "design_sha256":design, "scenes": scenes }));
    }
    let total: u64 = selected.iter().zip(&fresh).filter(|(_, f)| !**f).map(|(p, _)| p.frames).sum();
    let to_render = fresh.iter().filter(|f| !**f).count();
    emit(json!({ "stage": "render", "event": "start", "scenes": selected.len(), "to_render": to_render, "done": 0, "total": total }));

    // declared in this order so the surface is released before the context that owns it
    let mut gpu: Option<Gpu> = None;
    let mut surface: Option<Surface> = None;
    let (mut rendered, mut skipped) = (Vec::new(), Vec::new());
    let mut base = 0u64; // frames finished in earlier scenes of this run
    for (p, is_fresh) in selected.iter().zip(&fresh) {
        if *is_fresh {
            emit(json!({ "stage": "render", "event": "scene_skipped", "scene": p.id, "reason": "inputs unchanged" }));
            skipped.push(p.id.clone());
            continue;
        }
        // first scene that needs work: find ffmpeg, start the renderer
        let Some(ffmpeg) = args.ffmpeg.as_deref().filter(|f| f.is_file()) else {
            return match &args.ffmpeg {
                Some(f) => fail("ffmpeg_missing", format!("ffmpeg not found at {}", f.display())),
                None => fail("ffmpeg_missing", "pass --ffmpeg <path of the ffmpeg program>"),
            };
        };
        if gpu.is_none() {
            let mut g = match args.device {
                Device::Cpu => Gpu::new_on(Backend::Cpu, None).expect("the CPU rasteriser always starts"),
                Device::Auto => Gpu::auto(args.adapter.as_deref()).0,
            };
            surface = match g.surface(w as i32, h as i32) {
                Ok(s) => Some(s),
                Err(e) => return fail("render_failed", format!("cannot create a {w}x{h} drawing surface on {}: {e:#}", g.adapter)),
            };
            if let Err(e) = std::fs::create_dir_all(&render_dir) {
                return fail("write_failed", format!("cannot create {}: {e}", render_dir.display()));
            }
            emit(json!({ "stage": "render", "event": "device", "device": g.adapter }));
            gpu = Some(g);
        }
        let (g, surface) = (gpu.as_mut().expect("renderer started"), surface.as_mut().expect("renderer started"));
        let video = render_dir.join(format!("{}.mp4", p.id));
        let write_error = |e: std::io::Error| FilmError {
            code: "write_failed", message: format!("scene {}: {}: {e}", p.id, video.display()),
        };
        let part = tempfile::NamedTempFile::new_in(&render_dir).map_err(write_error)?;
        // FFmpeg needs a seekable pathname for faststart. Pin the freshly-created
        // regular file against Windows rename/deletion while the encoder opens it.
        #[cfg(windows)]
        let pin = {
            use std::os::windows::fs::OpenOptionsExt;
            File::options().read(true).share_mode(3).open(part.path()).map_err(write_error)?
        };
        let t0 = Instant::now();
        let mut last = Instant::now();
        render_scene(g, surface, p, w as usize, h as usize, format, fps, ffmpeg, part.path(), &mut |n| {
            if last.elapsed().as_millis() >= 250 {
                last = Instant::now();
                emit(json!({ "stage": "render", "scene": p.id, "done": base + n, "total": total }));
            }
        })?;
        part.as_file().sync_all().map_err(write_error)?;
        let encoded_hash = video_hash(part.path()).map_err(write_error)?;
        #[cfg(windows)]
        drop(pin);
        // Publish the receipt last. An interruption between the two replacements
        // leaves a mismatched digest and the next invocation renders again.
        let record = render_dir.join(p.receipt_name());
        let seconds = p.frames as f64 / fps as f64;
        let note = json!({
            "input_hash": p.input_hash, "template": p.name(), "frames": p.frames, "fps": fps, "width": w, "height": h,
            "seconds": seconds, "device": g.adapter, "output_sha256": encoded_hash,
        });
        if let Picture::Layers(plan) = &p.picture {
            plan.inputs.verify_documents().map_err(reviewed_error)?;
        }
        let done = part.persist(&video).map_err(|e| e.error)
            .and_then(|_| write_atomic(&record, &format!("{note:#}\n")));
        if let Err(e) = done {
            return fail("write_failed", format!("scene {}: cannot write {}: {e}", p.id, video.display()));
        }
        base += p.frames;
        emit(json!({
            "stage": "render", "event": "scene_done", "scene": p.id, "template": p.name(), "frames": p.frames, "seconds": seconds,
            "path": format!("render/{}.mp4", p.id), "render_seconds": (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
            "done": base, "total": total,
        }));
        rendered.push(p.id.clone());
    }
    if args.only.is_none() && let Some(Picture::Layers(plan)) = plans.first().map(|p|&p.picture) {
        plan.inputs.verify_documents().map_err(reviewed_error)?;
        rw_core::project::write(&render_dir.join("timeline-v2.json"),plan.schedule.as_ref())
            .map_err(|e|FilmError{code:"write_failed",message:format!("{e:#}")})?;
    }
    Ok(json!({
        "ok": true, "stage": "render", "width": w, "height": h, "aspect_ratio": format.aspect_ratio, "rendered": rendered, "skipped": skipped, "frames": total,
        "seconds": (started.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        "device": gpu.as_ref().map(|g| g.adapter.clone()), "design_sha256": design,
    }))
}

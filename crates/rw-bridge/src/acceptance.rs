//! The test render, and what it takes to call it passed.
//!
//! An exit code of zero is not a pass. A test render passes only when:
//! - the receipt is for this request, finished, not cancelled, exit code 0;
//! - it lists exactly the expected files: ten frames and `render.json`;
//! - every frame that came home decodes, completely, as a 640x360 JPEG (a
//!   file is size-checked before it is read, and a truncated frame fails even
//!   when its transfer hash matched);
//! - `render.json` says Blender rendered every frame on a GPU device, not on
//!   the processor.
//!
//! The device is reported from two independent places, kept apart:
//! - **Blender's word** (`render.json`): the device type it was set to and
//!   the device names it enabled. The worker asks CUDA to show the job only
//!   the reserved GPU (`CUDA_VISIBLE_DEVICES`), so those names should be
//!   that one card.
//! - **The driver's word** (the receipt's `gpu_process_seen`): whether
//!   `nvidia-smi` listed the job's process on the reserved GPU while it ran.
//!
//! These are separate pieces of evidence. Neither demonstrates exclusive
//! confinement: the visibility setting is honoured by CUDA and OptiX, not
//! enforced by the operating system, and the driver is sampled, so a short
//! job can end unseen ("not confirmed", never a pass).
//!
//! A processor fallback is its own failure with its own words.

use crate::{
    Bridge, JobInput, JobReport,
    error::{BridgeError, ErrorKind, Result},
    protocol::{JobEvent, JobSpec, Receipt, ReceiptState, valid_job_id},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use zune_core::{bytestream::ZCursor, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

pub const SCENE: &str = include_str!("../assets/test_render.py");
pub const SCENE_NAME: &str = "test_render.py";
pub const FRAMES: u32 = 10;
pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 360;
/// What the test scene needs on the GPU, with room to spare.
pub const VRAM_MB: u32 = 2048;
pub const REPORT_NAME: &str = "render.json";
/// No 640x360 test frame comes near this. A larger file is not read.
pub const MAX_FRAME_BYTES: u64 = 2 * 1024 * 1024;
const MAX_REPORT_BYTES: u64 = 64 * 1024;

/// A file's bytes, if it is no larger than `max`. The size is checked before
/// anything is allocated, and the read stops at the limit regardless.
fn read_bounded(path: &Path, max: u64) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > max {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

/// Decode a whole JPEG and return its width and height. None for anything
/// that is not a complete image: no end marker, a stream the decoder cannot
/// finish, or dimensions beyond the test frame's (refused before any pixel
/// memory is allocated).
pub fn decode_frame(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[..2] != [0xFF, 0xD8] || bytes[bytes.len() - 2..] != [0xFF, 0xD9] {
        return None;
    }
    let options = DecoderOptions::default()
        .set_max_width(WIDTH as usize)
        .set_max_height(HEIGHT as usize)
        .set_strict_mode(true);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    let (width, height) = (width as usize, height as usize);
    let pixels = decoder.decode().ok()?;
    (width > 0 && height > 0 && pixels.len() >= width * height).then_some((width as u32, height as u32))
}

pub fn frame_name(frame: u32) -> String {
    format!("frame_{frame:04}.jpg")
}
/// The files a passed test render leaves, and no others.
pub fn expected_names() -> Vec<String> {
    let mut names: Vec<String> = (1..=FRAMES).map(frame_name).collect();
    names.push(REPORT_NAME.to_owned());
    names
}

/// Whether the helper's Blender is Blender itself (blender.exe) rather than a Python with
/// Blender's bpy module. Blender's own bundled python.exe has no bpy, so it is neither.
pub fn is_blender_exe(program: &str) -> bool {
    program.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("blender.exe"))
}

/// The job: the scene runs in Blender, which finds it in the job's own `in` folder. With
/// blender.exe it runs in the background as Blender's script (arguments after `--` are the
/// scene's; a Python error ends Blender with code 1, not 0); with a Python that has bpy, the
/// Python runs it directly.
pub fn spec(blender: &str) -> JobSpec {
    let scene: Vec<String> = vec![
        "--out".into(),
        "{out}".into(),
        "--frames".into(),
        FRAMES.to_string(),
        "--width".into(),
        WIDTH.to_string(),
        "--height".into(),
        HEIGHT.to_string(),
    ];
    let script = format!("{{in}}\\{SCENE_NAME}");
    let args = if is_blender_exe(blender) {
        let mut args: Vec<String> = vec!["-b".into(), "--factory-startup".into(), "--python-exit-code".into(), "1".into(), "--python".into(), script, "--".into()];
        args.extend(scene);
        args
    } else {
        let mut args = vec![script];
        args.extend(scene);
        args
    };
    JobSpec {
        program: blender.to_owned(),
        args,
        cwd: None,
        env: BTreeMap::new(),
        timeout_s: Some(600),
    }
}

/// `render.json` as the scene writes it.
#[derive(Clone, Debug, Deserialize)]
struct Report {
    device: String,
    #[serde(default)]
    cycles_device: String,
    #[serde(default)]
    devices: Vec<String>,
    #[serde(default)]
    frames: u32,
}

/// What rendered, and how that is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Evidence {
    /// "OPTIX" or "CUDA".
    pub device: String,
    /// The device names Blender enabled.
    pub device_names: Vec<String>,
    /// The GPU the job was given (made the only one CUDA shows it).
    pub gpu_index: Option<u32>,
    /// Whether the graphics driver listed the job's process on that GPU.
    /// None when the driver could not be asked.
    pub driver_confirmed: Option<bool>,
    pub frames: u32,
}

fn failed(name: &str, detail: String) -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        format!("The test render didn't pass on {name}"),
        detail,
        format!("Check that Blender on {name} is blender.exe (or a Python with Blender's bpy module), then run the test render again."),
    )
}

/// Before any file is fetched or anything is cleaned up: is this receipt a
/// finished run that left exactly the expected files?
pub fn check_receipt(name: &str, receipt: &Receipt) -> Result<()> {
    if receipt.state != ReceiptState::Finished {
        return Err(failed(name, format!("{name} has no finished result for it.")));
    }
    if receipt.cancelled {
        return Err(BridgeError::new(
            ErrorKind::Cancelled,
            "The test render was cancelled",
            format!("{name} confirmed that it stopped the render before it finished."),
            "Start it again whenever you like.",
        ));
    }
    if receipt.timed_out {
        return Err(failed(name, "It ran past its time limit and was stopped.".into()));
    }
    if receipt.exit_code != Some(0) {
        return Err(failed(name, "Blender started but reported an error.".into()).with_exit_code(receipt.exit_code));
    }
    let expected = expected_names();
    let frames_present = (1..=FRAMES)
        .filter(|frame| receipt.outputs.iter().any(|o| o.name == frame_name(*frame) && o.size > 0))
        .count();
    if frames_present != FRAMES as usize {
        return Err(failed(
            name,
            format!("Blender finished without an error, but left {frames_present} of the {FRAMES} frames."),
        ));
    }
    if !receipt.outputs.iter().any(|o| o.name == REPORT_NAME) {
        return Err(failed(name, "Blender finished, but didn't say which device it rendered on.".into()));
    }
    // The test render's own size limits, applied before anything is fetched.
    let too_big = receipt.outputs.iter().any(|o| o.size > if o.name == REPORT_NAME { MAX_REPORT_BYTES } else { MAX_FRAME_BYTES });
    if too_big {
        return Err(failed(name, "Blender left files far larger than a test frame, so none were fetched.".into()));
    }
    if receipt.outputs.iter().any(|o| !expected.contains(&o.name)) || receipt.outputs.len() != expected.len() {
        return Err(failed(name, "Blender left files the test render doesn't make.".into()));
    }
    Ok(())
}

/// After the files are home and hash-checked: are the frames images, and did
/// a GPU render them?
pub fn check_files(name: &str, receipt: &Receipt, dir: &Path) -> Result<Evidence> {
    for frame in 1..=FRAMES {
        let decoded = read_bounded(&dir.join(frame_name(frame)), MAX_FRAME_BYTES).and_then(|bytes| decode_frame(&bytes));
        match decoded {
            Some((WIDTH, HEIGHT)) => {}
            Some((width, height)) => {
                return Err(failed(name, format!("Frame {frame} of {FRAMES} is {width}x{height}, not the {WIDTH}x{HEIGHT} the test renders.")));
            }
            None => return Err(failed(name, format!("Frame {frame} of {FRAMES} came back, but it isn't a complete image."))),
        }
    }
    let report: Report = read_bounded(&dir.join(REPORT_NAME), MAX_REPORT_BYTES)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| failed(name, "Blender's note about which device it rendered on can't be read.".into()))?;
    if report.frames != FRAMES {
        return Err(failed(name, format!("Blender says it rendered {} of the {FRAMES} frames.", report.frames.min(FRAMES))));
    }
    let on_gpu = matches!(report.device.as_str(), "OPTIX" | "CUDA") && report.cycles_device == "GPU" && !report.devices.is_empty();
    if !on_gpu {
        return Err(BridgeError::new(
            ErrorKind::GpuNotUsed,
            format!("The test render ran on {name}'s processor, not its graphics card"),
            format!("All {FRAMES} frames came back, but Blender couldn't use the NVIDIA card and fell back to the processor. That works, far more slowly, and it means {name} isn't doing GPU work yet."),
            format!("Update the NVIDIA driver on {name}, check that Blender there supports its card, then run the test render again."),
        ));
    }
    Ok(Evidence {
        device: report.device,
        device_names: report
            .devices
            .iter()
            .take(8)
            .map(|n| crate::error::display_text(n, 96))
            .collect(),
        gpu_index: receipt.gpu_index,
        driver_confirmed: receipt.gpu_process_seen,
        frames: FRAMES,
    })
}

/// A test render that passed every check.
#[derive(Clone, Debug, Serialize)]
pub struct Passed {
    pub report: JobReport,
    pub evidence: Evidence,
    /// Where the verified frames are on this computer.
    pub folder: PathBuf,
    /// The frames and the device note, on this computer.
    pub files: Vec<PathBuf>,
    /// The job's folder was removed from the helper afterwards.
    pub cleaned: bool,
}

impl Bridge {
    /// Run the test render on a helper and decide whether it passed.
    ///
    /// The order matters: the receipt is checked for the ten expected files
    /// before anything is fetched; the files are fetched, hash-checked and
    /// examined (images, and which device rendered them) before the helper's
    /// copy is cleaned up. A render that fails a check leaves its files on
    /// the helper, where they can still be looked at.
    pub fn test_render(
        &self,
        id: &str,
        request_id: &str,
        relative: &[&str],
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<Passed> {
        let enrollment = self.helper(id)?.enrollment_id();
        self.test_render_enrolled(id, &enrollment, request_id, relative, cancel, on_event)
    }

    /// Run against the enrollment displayed by the caller. Keep its shared
    /// lease through staging, running, fetching and cleaning the outputs.
    pub fn test_render_enrolled(
        &self,
        id: &str,
        enrollment: &str,
        request_id: &str,
        relative: &[&str],
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<Passed> {
        let (helper, _in_use) = self.using_as(id, Some(enrollment), false)?;
        crate::check_worker_intent(&helper)?;
        if !valid_job_id(request_id) {
            return Err(BridgeError::local("A job was given an unusable name."));
        }
        let program = helper.blender_python.clone().ok_or_else(|| {
            BridgeError::new(
                ErrorKind::InvalidInput,
                format!("Reelwright doesn't know where Blender is on {}", helper.name),
                "A test render runs Blender on the helper.",
                format!("Choose Install Blender on {}'s card (it finds the Blender that's there, or installs one), then start the test render again.", helper.name),
            )
        })?;
        // The scene travels as a file; where it lands on the helper is the
        // worker's to fill in ({in}, {out}), never this computer's to guess.
        let staging = self.root().join("staging").join(request_id);
        std::fs::create_dir_all(&staging)?;
        std::fs::write(staging.join(SCENE_NAME), SCENE)?;
        let inputs = [JobInput {
            dir: staging.clone(),
            name: SCENE_NAME.into(),
        }];
        let result = self.run_job_held(&helper, request_id, &spec(&program), &inputs, VRAM_MB, cancel, on_event);
        let _ = std::fs::remove_dir_all(&staging);
        let report = result?;
        check_receipt(&helper.name, &report.receipt)?;
        let (folder, files) = self.fetch_outputs_held(&helper, request_id, relative, cancel)?;
        let evidence = check_files(&helper.name, &report.receipt, &folder)?;
        let cleaned = self.clean_job_held(&helper, request_id).is_ok();
        Ok(Passed {
            report,
            evidence,
            folder,
            files,
            cleaned,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::OutputFile;

    fn receipt(names: &[String]) -> Receipt {
        Receipt {
            request_id: "test-render-1".into(),
            digest: "d".repeat(64),
            state: ReceiptState::Finished,
            started_at: 1,
            exit_code: Some(0),
            cancelled: false,
            timed_out: false,
            elapsed_s: 30.0,
            outputs: names
                .iter()
                .map(|name| OutputFile {
                    name: name.clone(),
                    size: 7000,
                    sha256: "ab".repeat(32),
                })
                .collect(),
            gpu_index: Some(0),
            gpu_process_seen: Some(true),
            inventory: crate::protocol::Inventory::Complete,
            outputs_skipped: 0,
            owner: "enrollment-1".into(),
        }
    }
    /// A real 640x360 JPEG, and a real one of the wrong size.
    const FRAME: &[u8] = include_bytes!("../tests/fixtures/frame_640x360.jpg");
    const SMALL_FRAME: &[u8] = include_bytes!("../tests/fixtures/frame_320x180.jpg");
    fn write_frames(dir: &Path, report: &str) {
        for frame in 1..=FRAMES {
            std::fs::write(dir.join(frame_name(frame)), FRAME).unwrap();
        }
        std::fs::write(dir.join(REPORT_NAME), report).unwrap();
    }
    const GPU_REPORT: &str = r#"{"device":"OPTIX","cycles_device":"GPU","devices":["NVIDIA GeForce RTX 4090"],"frames":10,"visible_gpus":"0","setup_error":""}"#;

    #[test]
    fn exit_code_zero_with_a_missing_frame_is_not_a_pass() {
        assert!(check_receipt("RenderPC", &receipt(&expected_names())).is_ok());
        // Frame 7 is missing; Blender still exited 0.
        let mut names = expected_names();
        names.retain(|n| n != "frame_0007.jpg");
        let error = check_receipt("RenderPC", &receipt(&names)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::JobFailed);
        assert!(error.detail.contains("9 of the 10 frames"), "{}", error.detail);
        // An empty frame file is a missing frame.
        let mut empty = receipt(&expected_names());
        empty.outputs[2].size = 0;
        assert!(check_receipt("RenderPC", &empty).unwrap_err().detail.contains("9 of the 10"));
        // No device note, extra files, a failing exit code, a cancel, a
        // receipt that is not finished: none of them pass.
        let mut names = expected_names();
        names.retain(|n| n != REPORT_NAME);
        assert!(check_receipt("RenderPC", &receipt(&names)).is_err());
        let mut names = expected_names();
        names.push("extra.exe".into());
        assert!(check_receipt("RenderPC", &receipt(&names)).is_err());
        // A receipt whose files are larger than any test frame is refused
        // before a byte is fetched.
        let mut bad = receipt(&expected_names());
        bad.outputs[0].size = MAX_FRAME_BYTES + 1;
        assert!(check_receipt("RenderPC", &bad).unwrap_err().detail.contains("none were fetched"));
        let mut bad = receipt(&expected_names());
        bad.exit_code = Some(1);
        assert_eq!(check_receipt("RenderPC", &bad).unwrap_err().exit_code, Some(1));
        let mut bad = receipt(&expected_names());
        bad.cancelled = true;
        assert_eq!(check_receipt("RenderPC", &bad).unwrap_err().kind, ErrorKind::Cancelled);
        let mut bad = receipt(&expected_names());
        bad.state = ReceiptState::Interrupted;
        assert!(check_receipt("RenderPC", &bad).is_err());
    }

    #[test]
    fn a_processor_fallback_is_told_apart_from_a_gpu_render() {
        let dir = tempfile::tempdir().unwrap();
        let done = receipt(&expected_names());
        write_frames(dir.path(), GPU_REPORT);
        let evidence = check_files("RenderPC", &done, dir.path()).unwrap();
        assert_eq!(evidence.device, "OPTIX");
        assert_eq!(evidence.device_names, ["NVIDIA GeForce RTX 4090"]);
        assert_eq!((evidence.gpu_index, evidence.driver_confirmed, evidence.frames), (Some(0), Some(true), 10));
        // The driver's word is reported as it is, also when it is missing.
        let mut unasked = done.clone();
        unasked.gpu_process_seen = None;
        assert_eq!(check_files("RenderPC", &unasked, dir.path()).unwrap().driver_confirmed, None);

        // Ten good frames and exit 0, rendered on the processor.
        for fallback in [
            r#"{"device":"CPU","cycles_device":"CPU","devices":[],"frames":10,"setup_error":"RuntimeError"}"#,
            r#"{"device":"OPTIX","cycles_device":"CPU","devices":["NVIDIA GeForce RTX 4090"],"frames":10}"#,
            r#"{"device":"OPTIX","cycles_device":"GPU","devices":[],"frames":10}"#,
        ] {
            write_frames(dir.path(), fallback);
            let error = check_files("RenderPC", &done, dir.path()).unwrap_err();
            assert_eq!(error.kind, ErrorKind::GpuNotUsed, "{fallback}");
            assert!(error.title.contains("processor"));
        }
        // The fixture really decodes, at the size the test renders.
        assert_eq!(decode_frame(FRAME), Some((WIDTH, HEIGHT)));
        // A truncated frame (its transfer hash would still match what the
        // helper recorded) is not a complete image, wherever it is cut.
        for keep in [FRAME.len() - 2, FRAME.len() / 2, 700, 20, 3] {
            write_frames(dir.path(), GPU_REPORT);
            std::fs::write(dir.path().join(frame_name(7)), &FRAME[..keep]).unwrap();
            let error = check_files("RenderPC", &done, dir.path()).unwrap_err();
            assert!(error.detail.contains("Frame 7") && error.detail.contains("complete image"), "{keep}: {}", error.detail);
        }
        // A JPEG prefix with nothing behind it, a frame of the wrong size,
        // and a file too large to be a test frame (refused before it is read).
        write_frames(dir.path(), GPU_REPORT);
        std::fs::write(dir.path().join(frame_name(4)), [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9]).unwrap();
        assert!(check_files("RenderPC", &done, dir.path()).unwrap_err().detail.contains("Frame 4"));
        write_frames(dir.path(), GPU_REPORT);
        std::fs::write(dir.path().join(frame_name(2)), SMALL_FRAME).unwrap();
        assert!(check_files("RenderPC", &done, dir.path()).unwrap_err().detail.contains("Frame 2"));
        write_frames(dir.path(), GPU_REPORT);
        let huge = std::fs::File::create(dir.path().join(frame_name(9))).unwrap();
        huge.set_len(MAX_FRAME_BYTES + 1).unwrap();
        drop(huge);
        assert!(check_files("RenderPC", &done, dir.path()).unwrap_err().detail.contains("Frame 9"));
        write_frames(dir.path(), GPU_REPORT);
        std::fs::write(dir.path().join(REPORT_NAME), vec![b' '; MAX_REPORT_BYTES as usize + 1]).unwrap();
        assert_eq!(check_files("RenderPC", &done, dir.path()).unwrap_err().kind, ErrorKind::JobFailed);
        write_frames(dir.path(), r#"{"device":"OPTIX","cycles_device":"GPU","devices":["x"],"frames":6}"#);
        assert!(check_files("RenderPC", &done, dir.path()).unwrap_err().detail.contains("6 of the 10"));
        write_frames(dir.path(), "not json");
        assert_eq!(check_files("RenderPC", &done, dir.path()).unwrap_err().kind, ErrorKind::JobFailed);
    }

    #[test]
    fn the_job_runs_the_scene_from_its_own_folder_and_expects_ten_frames() {
        let job = spec("C:\\Blender\\python.exe");
        assert_eq!(job.args[0], "{in}\\test_render.py");
        assert!(job.args.windows(2).any(|w| w == ["--frames", "10"]));
        assert_eq!(expected_names().len(), 11);
        assert_eq!(expected_names()[9], "frame_0010.jpg");
        assert!(SCENE.contains("render.json") && SCENE.contains("RW_PROGRESS"));
    }
}

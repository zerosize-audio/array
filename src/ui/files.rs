//! Reading and writing files through the system's dialogs, one at a time, without blocking
//! the editor.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use zerosize_dialog::AsyncFileDialog;

use crate::dsp::ring::SharedRing;
use crate::state::{Preset, read_wav, wav};

/// What a dialog came back with.
pub enum Done {
    /// Cancelled.
    Nothing,
    Say(String),
    Preset(Box<Preset>),
    Audio(Vec<[f32; 2]>, u32),
}

type Outcome = Result<Done, String>;

pub struct Job(Pin<Box<dyn Future<Output = Outcome> + Send>>);

impl Job {
    fn new(work: impl Future<Output = Outcome> + Send + 'static) -> Self {
        Self(Box::pin(work))
    }

    /// Look whether it is done. Once per frame.
    pub fn poll(&mut self) -> Option<Done> {
        // Every frame asks again, so nothing has to wake it.
        match self
            .0
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(r) => Some(r.unwrap_or_else(|e| Done::Say(e.to_uppercase()))),
            Poll::Pending => None,
        }
    }
}

/// `path` with `extension`, which some systems' dialogs leave to the program.
fn with(path: PathBuf, extension: &str) -> PathBuf {
    let lower = path.to_string_lossy().to_lowercase();
    if lower.ends_with(&format!(".{extension}")) {
        path
    } else {
        let mut name = path.into_os_string();
        name.push(format!(".{extension}"));
        name.into()
    }
}

pub fn save_preset(mut preset: Preset) -> Job {
    let name = format!("{}.array.json", preset.name);
    let pick = AsyncFileDialog::new()
        .set_title("Save the preset")
        .set_file_name(name)
        .add_filter("ARRAY preset", &["json"])
        .save_file();
    Job::new(async move {
        let Some(file) = pick.await else {
            return Ok(Done::Nothing);
        };
        let path = with(file.path().to_owned(), "json");
        if let Some(stem) = path.file_name() {
            let stem = stem.to_string_lossy();
            let stem = stem.trim_end_matches(".json").trim_end_matches(".array");
            stem.clone_into(&mut preset.name);
        }
        let text = preset.to_json().map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("not saved: {e}"))?;
        Ok(Done::Say(format!("SAVED {}", preset.name.to_uppercase())))
    })
}

pub fn load_preset() -> Job {
    let pick = AsyncFileDialog::new()
        .set_title("Load a preset")
        .add_filter("ARRAY preset", &["json"])
        .pick_file();
    Job::new(async move {
        let Some(file) = pick.await else {
            return Ok(Done::Nothing);
        };
        let text = std::fs::read_to_string(file.path()).map_err(|e| format!("not read: {e}"))?;
        let preset = Preset::from_json(&text).map_err(|e| e.to_string())?;
        Ok(Done::Preset(Box::new(preset)))
    })
}

/// Write what `ring` holds now to a WAV file.
pub fn export(ring: &Arc<SharedRing>) -> Job {
    // Before the dialog, during which a listening ring moves on.
    let (frames, sr) = (ring.snapshot(), ring.sample_rate() as u32);
    let pick = AsyncFileDialog::new()
        .set_title("Export the capture")
        .set_file_name("array-capture.wav")
        .add_filter("WAV", &["wav"])
        .save_file();
    Job::new(async move {
        let Some(file) = pick.await else {
            return Ok(Done::Nothing);
        };
        let path = with(file.path().to_owned(), "wav");
        std::fs::write(&path, wav(&frames, sr)).map_err(|e| format!("not saved: {e}"))?;
        Ok(Done::Say("CAPTURE EXPORTED".to_owned()))
    })
}

pub fn import() -> Job {
    let pick = AsyncFileDialog::new()
        .set_title("Load audio into the capture")
        .add_filter("WAV", &["wav", "WAV"])
        .pick_file();
    Job::new(async move {
        let Some(file) = pick.await else {
            return Ok(Done::Nothing);
        };
        let bytes = std::fs::read(file.path()).map_err(|e| format!("not read: {e}"))?;
        let (frames, sr) = read_wav(&bytes).ok_or("not a 16-bit or 32-bit float WAV file")?;
        Ok(Done::Audio(frames, sr))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extension_is_added_once() {
        assert_eq!(with("a/b".into(), "wav"), PathBuf::from("a/b.wav"));
        assert_eq!(with("a/b.WAV".into(), "wav"), PathBuf::from("a/b.WAV"));
        assert_eq!(with("v1.2".into(), "wav"), PathBuf::from("v1.2.wav"));
    }
}

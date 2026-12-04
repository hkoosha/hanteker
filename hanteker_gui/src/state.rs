//! What is remembered from one run of the program to the next.

use std::path::PathBuf;

use crate::device::CaptureRate;
use crate::retain::Retain;

/// Nothing of this is worth a complaint if it can not be read or written:
/// the program then starts as if for the first time.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// Size of the window, in points.
    pub window: Option<[f32; 2]>,
    pub cursors_time_on: bool,
    pub cursors_time: [f32; 2],
    pub cursors_level_on: bool,
    pub cursors_level: [f32; 2],
    /// Where the last file was saved.
    pub export_dir: Option<PathBuf>,
    pub capture_rate: CaptureRate,
    pub retain: Retain,
    /// The retained traces in colours for how often they pass.
    pub retain_graded: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            window: None,
            cursors_time_on: false,
            cursors_time: [-2.0, 2.0],
            cursors_level_on: false,
            cursors_level: [-1.0, 1.0],
            export_dir: None,
            capture_rate: CaptureRate::default(),
            retain: Retain::default(),
            retain_graded: false,
        }
    }
}

fn pair(text: &str) -> Option<[f32; 2]> {
    let (a, b) = text.split_once(' ')?;
    let pair = [a.parse::<f32>().ok()?, b.parse::<f32>().ok()?];
    pair.iter().all(|value| value.is_finite()).then_some(pair)
}

impl State {
    /// A line for each value: its name, `=`, the value. What is missing or
    /// not understood stays as it is by default.
    fn from_text(text: &str) -> Self {
        let mut state = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "window" => {
                    state.window = pair(value).filter(|size| size[0] > 0.0 && size[1] > 0.0)
                }
                "cursors_time_on" => state.cursors_time_on = value == "true",
                "cursors_time" => state.cursors_time = pair(value).unwrap_or(state.cursors_time),
                "cursors_level_on" => state.cursors_level_on = value == "true",
                "cursors_level" => state.cursors_level = pair(value).unwrap_or(state.cursors_level),
                "export_dir" if !value.is_empty() => state.export_dir = Some(PathBuf::from(value)),
                "capture_rate" => {
                    state.capture_rate = CaptureRate::from_name(value).unwrap_or(state.capture_rate)
                }
                "retain" => state.retain = Retain::from_name(value).unwrap_or(state.retain),
                "retain_graded" => state.retain_graded = value == "true",
                _ => {}
            }
        }
        state
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        if let Some([width, height]) = self.window {
            text += &format!("window={} {}\n", width, height);
        }
        text += &format!("cursors_time_on={}\n", self.cursors_time_on);
        text += &format!(
            "cursors_time={} {}\n",
            self.cursors_time[0], self.cursors_time[1]
        );
        text += &format!("cursors_level_on={}\n", self.cursors_level_on);
        text += &format!(
            "cursors_level={} {}\n",
            self.cursors_level[0], self.cursors_level[1]
        );
        // A path that is not text, or has a line break in it, is not kept.
        if let Some(dir) = self.export_dir.as_ref().and_then(|dir| dir.to_str())
            && !dir.contains('\n')
        {
            text += &format!("export_dir={}\n", dir);
        }
        text += &format!("capture_rate={}\n", self.capture_rate.name());
        text += &format!("retain={}\n", self.retain.name());
        text += &format!("retain_graded={}\n", self.retain_graded);
        text
    }

    /// Where the state is kept: with the settings of the user's programs.
    fn path() -> Option<PathBuf> {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let dir = if cfg!(windows) {
            PathBuf::from(var("APPDATA")?)
        } else if cfg!(target_os = "macos") {
            PathBuf::from(var("HOME")?).join("Library/Application Support")
        } else {
            match var("XDG_CONFIG_HOME") {
                Some(dir) => PathBuf::from(dir),
                None => PathBuf::from(var("HOME")?).join(".config"),
            }
        };
        Some(dir.join("hanteker").join("gui.conf"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::from_text(&text))
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        // Written next to it and put in its place, so that a program ended
        // in the middle of it leaves the last one whole.
        let new = path.with_extension("conf.new");
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&new, self.to_text()))
            .and_then(|()| std::fs::rename(&new, &path));
        if let Err(error) = written {
            log::debug!("can not write {}: {}", path.display(), error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let state = State {
            window: Some([1180.0, 720.5]),
            cursors_time_on: true,
            cursors_time: [-1.25, 3.5],
            cursors_level_on: false,
            cursors_level: [0.04, 2.0],
            export_dir: Some(PathBuf::from("/home/user/my captures=1")),
            capture_rate: CaptureRate::Fastest,
            retain: Retain::Secs5,
            retain_graded: true,
        };
        assert_eq!(State::from_text(&state.to_text()), state);
        assert_eq!(
            State::from_text(&State::default().to_text()),
            State::default()
        );
    }

    #[test]
    fn bad_text() {
        let state = State::from_text(
            "window=0 100\ncursors_time=1 nan\nnonsense\nwhat=ever\ncapture_rate=warp\nretain=a while\n",
        );
        assert_eq!(state, State::default());
    }
}

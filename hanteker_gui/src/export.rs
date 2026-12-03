//! Saving what is on the screen: the samples as CSV, the picture as PNG.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use eframe::egui::{self, ColorImage, Rect};

use crate::analysis::Math;
use crate::screen::Trace;
use crate::settings::{probe_factor, scale_volts, time_scale_secs, Settings, H_DIVS};

/// The samples on the screen as CSV: the time from the trigger point in
/// seconds, then the volts of each channel, then the math trace if there is
/// one.
///
/// Scaled with `settings`, as everything read off the screen is: they are
/// taken to be those the capture was made with.
pub fn csv(traces: &[Trace], settings: &Settings, math: Option<&Math>) -> String {
    let mut text = String::from("time_s");
    for trace in traces {
        let _ = write!(text, ",ch{}_v", trace.channel);
    }
    if let Some(math) = math {
        text += if math.unit == "V" {
            ",math_v"
        } else {
            ",math_v2"
        };
    }
    text.push('\n');

    let secs_per_div = time_scale_secs(&settings.time_scale);
    let volts_per_div: Vec<f32> = traces
        .iter()
        .map(|trace| {
            let channel = &settings.channels[trace.channel - 1];
            scale_volts(&channel.scale) * probe_factor(&channel.probe)
        })
        .collect();
    // The channels are sampled together.
    let Some(first) = traces.first() else {
        return text;
    };
    for idx in 0..first.divs.len() {
        let div = first.start_div + idx as f32 / first.per_div;
        let from_trigger = div - H_DIVS / 2.0 - settings.time_offset_div;
        let _ = write!(text, "{:.6e}", from_trigger as f64 * secs_per_div);
        for (trace, volts_per_div) in traces.iter().zip(&volts_per_div) {
            let offset = settings.channels[trace.channel - 1].offset_div;
            match trace.divs.get(idx) {
                Some(div) => {
                    let _ = write!(text, ",{:.5}", (div - offset) * volts_per_div);
                }
                None => text.push(','),
            }
        }
        if let Some(math) = math {
            match math.trace.divs.get(idx) {
                Some(div) => {
                    let _ = write!(text, ",{:.5}", div * math.per_div);
                }
                None => text.push(','),
            }
        }
        text.push('\n');
    }
    text
}

/// The part of a screenshot that is within `rect`, as a PNG file.
pub fn png(shot: &ColorImage, rect: Rect, pixels_per_point: f32) -> Result<Vec<u8>, String> {
    let whole = Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(shot.width() as f32, shot.height() as f32) / pixels_per_point,
    );
    let rect = rect.intersect(whole);
    if !rect.is_positive() {
        return Err("the screen is not in the picture of the window".to_owned());
    }
    let part = shot.region(&rect, Some(pixels_per_point));
    let mut file = Vec::new();
    image::write_buffer_with_format(
        &mut std::io::Cursor::new(&mut file),
        part.as_raw(),
        part.width() as u32,
        part.height() as u32,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|err| err.to_string())?;
    Ok(file)
}

/// How saving a file ended: where it is now, `None` if the user did not want
/// it after all.
pub type Saved = Result<Option<PathBuf>, String>;

/// Asks where to save `contents` and saves them. That takes the user a
/// while, so it is done by a thread of its own: the result goes to `done`.
pub fn save(
    contents: Vec<u8>,
    extension: &'static str,
    directory: Option<PathBuf>,
    done: Sender<Saved>,
    ctx: egui::Context,
) {
    std::thread::spawn(move || {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save the capture")
            .set_file_name(format!("capture.{extension}"))
            .add_filter(extension.to_uppercase(), &[extension]);
        if let Some(directory) = directory {
            dialog = dialog.set_directory(directory);
        }
        let saved = match dialog.save_file() {
            Some(mut path) => {
                if path.extension().is_none() {
                    path.set_extension(extension);
                }
                std::fs::write(&path, contents)
                    .map(|()| Some(path.clone()))
                    .map_err(|err| format!("{}: {}", path.display(), err))
            }
            None => Ok(None),
        };
        let _ = done.send(saved);
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{math, MathOp, Volts};
    use crate::device::Capture;
    use crate::screen::decode;
    use hanteker_lib::device::cfg::{Scale, TimeScale};

    #[test]
    fn csv_columns() {
        let mut settings = Settings {
            time_scale: TimeScale::us1,
            time_offset_div: 1.0,
            ..Default::default()
        };
        settings.channels[0].scale = Scale::v1;
        settings.channels[0].offset_div = 0.0;
        settings.channels[1].scale = Scale::mv100;
        settings.channels[1].offset_div = -1.0;

        // Channel 1 at the centre of the screen, channel 2 a division up.
        let data: Vec<u8> = (0..2400)
            .map(|i| if i % 2 == 0 { 130 } else { 155 })
            .collect();
        let capture = Capture {
            channels: vec![1, 2],
            data,
        };
        let traces = decode(&capture, 100.0);
        let text = csv(&traces, &settings, None);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1201);
        assert_eq!(lines[0], "time_s,ch1_v,ch2_v");
        // The trigger point is a division right of the centre.
        assert_eq!(lines[1], "-7.000000e-6,0.00000,0.20000");
        assert_eq!(lines[701], "0.000000e0,0.00000,0.20000");
        assert_eq!(lines[1200], "4.990000e-6,0.00000,0.20000");

        let volts = |per_div| Volts {
            offset_div: 0.0,
            per_div,
        };
        let math = math(
            MathOp::Sub,
            [(&traces[0], volts(1.0)), (&traces[1], volts(0.1))],
        );
        let text = csv(&traces, &settings, math.as_ref());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "time_s,ch1_v,ch2_v,math_v");
        assert_eq!(lines[1], "-7.000000e-6,0.00000,0.20000,-0.10000");
    }

    #[test]
    fn csv_empty() {
        assert_eq!(csv(&[], &Settings::default(), None), "time_s\n");
    }

    #[test]
    fn png_crop() {
        let shot = ColorImage::filled([40, 20], egui::Color32::RED);
        let rect = Rect::from_min_max(egui::pos2(5.0, 5.0), egui::pos2(15.0, 30.0));
        let file = png(&shot, rect, 2.0).unwrap();
        let picture = image::load_from_memory(&file).unwrap();
        assert_eq!((picture.width(), picture.height()), (20, 10));
        let outside = Rect::from_min_max(egui::pos2(50.0, 5.0), egui::pos2(60.0, 30.0));
        assert!(png(&shot, outside, 2.0).is_err());
    }
}

//! Pictures and videos with the parts that Windows has: cut, join, size,
//! sound off, turn.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::core::HSTRING;
use windows::Foundation::{AsyncStatus, TimeSpan};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapInterpolationMode, BitmapPixelFormat,
    BitmapRotation, BitmapTransform, ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Editing::{MediaClip, MediaComposition, MediaTrimmingPreference};
use windows::Media::MediaProperties::{
    AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality,
};
use windows::Media::Transcoding::TranscodeFailureReason;
use windows::Storage::FileProperties::VideoOrientation;
use windows::Storage::{FileAccessMode, StorageFile};

use super::How;

/// Windows counts time in parts of 100 ns.
const TICKS_IN_MS: i64 = 10_000;

fn file(path: &Path) -> windows::core::Result<StorageFile> {
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.get()
}

/// These objects wait for each other, so they get a thread without a window.
fn on_own_thread<T: Send>(work: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
    std::thread::scope(|s| s.spawn(work).join()).map_err(|_| "Windows stopped the work")?
}

fn say(error: windows::core::Error) -> String {
    format!("Windows cannot do this: {}", error.message())
}

/// `to` is an empty file.
pub fn video(from: &[PathBuf], to: &Path, how: &How, stop: &AtomicBool) -> Result<(), String> {
    on_own_thread(|| {
        let (film, profile) = plan(from, how)?;
        let work = film
            .RenderToFileWithProfileAsync(
                &file(to).map_err(say)?,
                MediaTrimmingPreference::Precise,
                &profile,
            )
            .map_err(say)?;
        while work.Status().map_err(say)? == AsyncStatus::Started {
            if stop.load(Ordering::SeqCst) {
                let _ = work.Cancel();
                // The file is free only after the end of the work.
                for _ in 0..50 {
                    if work.Status().is_ok_and(|s| s != AsyncStatus::Started) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                return Err(crate::hands::STOPPED.into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        match work.GetResults().map_err(say)? {
            TranscodeFailureReason::None => Ok(()),
            why => Err(format!("Windows cannot make this video ({})", why.0)),
        }
    })
}

fn plan(from: &[PathBuf], how: &How) -> Result<(MediaComposition, MediaEncodingProfile), String> {
    let film = MediaComposition::new().map_err(say)?;
    let clips = film.Clips().map_err(say)?;
    for path in from {
        let clip = MediaClip::CreateFromFileAsync(&file(path).map_err(say)?)
            .and_then(|c| c.get())
            .map_err(say)?;
        cut(&clip, how)?;
        clips.Append(&clip).map_err(say)?;
    }
    let first = clips.GetAt(0).map_err(say)?;
    let profile = profile_like(&from[0], &first, how).map_err(say)?;
    Ok((film, profile))
}

fn cut(clip: &MediaClip, how: &How) -> Result<(), String> {
    let all = clip.OriginalDuration().map_err(say)?.Duration;
    let ticks = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX / TICKS_IN_MS) * TICKS_IN_MS;
    let start = how.start.map_or(0, ticks);
    // A time after the end means the end.
    let end = how.end.map_or(all, ticks).min(all);
    if start >= end {
        let seconds = all / TICKS_IN_MS / 1000;
        return Err(format!("nothing is left: the video has {seconds} s"));
    }
    clip.SetTrimTimeFromStart(TimeSpan { Duration: start })
        .and_then(|()| {
            clip.SetTrimTimeFromEnd(TimeSpan {
                Duration: all - end,
            })
        })
        .map_err(say)
}

/// An MP4 with the size and the speed of the first video.
fn profile_like(
    path: &Path,
    clip: &MediaClip,
    how: &How,
) -> windows::core::Result<MediaEncodingProfile> {
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p)?;
    let old = file(path)?.Properties()?.GetVideoPropertiesAsync()?.get()?;
    let (mut width, mut height) = (old.Width()?, old.Height()?);
    // A phone writes a high picture as a wide one that is turned.
    if [VideoOrientation::Rotate90, VideoOrientation::Rotate270].contains(&old.Orientation()?) {
        std::mem::swap(&mut width, &mut height);
    }
    // The encoder takes only even sizes.
    let (width, height) = how.size.unwrap_or((width, height));
    let (width, height) = (width.max(2) / 2 * 2, height.max(2) / 2 * 2);
    let new = profile.Video()?;
    new.SetWidth(width)?;
    new.SetHeight(height)?;
    let speed = clip.GetVideoEncodingProperties()?.FrameRate()?;
    let (top, bottom) = (speed.Numerator()?, speed.Denominator()?);
    let mut frames = 30.0;
    if top > 0 && bottom > 0 {
        new.FrameRate()?.SetNumerator(top)?;
        new.FrameRate()?.SetDenominator(bottom)?;
        frames = f64::from(top) / f64::from(bottom);
    }
    // About 0.1 bit for each point: more than most cameras need.
    let bits = f64::from(width) * f64::from(height) * frames * 0.1;
    new.SetBitrate(bits.clamp(500_000.0, 50_000_000.0) as u32)?;
    if how.is_mute {
        profile.SetAudio(None::<&AudioEncodingProperties>)?;
    }
    Ok(profile)
}

/// `to` is an empty file. Its ending gives the kind.
pub fn picture(from: &Path, to: &Path, how: &How) -> Result<(), String> {
    on_own_thread(|| draw(from, to, how).map_err(say))
}

fn draw(from: &Path, to: &Path, how: &How) -> windows::core::Result<()> {
    let source = file(from)?.OpenAsync(FileAccessMode::Read)?.get()?;
    let decoder = BitmapDecoder::CreateAsync(&source)?.get()?;
    let change = BitmapTransform::new()?;
    let is_side = matches!(how.turn, Some(90 | 270));
    if let Some((width, height)) = how.size {
        // Windows changes the size first and turns after that.
        let (width, height) = if is_side {
            (height, width)
        } else {
            (width, height)
        };
        change.SetScaledWidth(width)?;
        change.SetScaledHeight(height)?;
        change.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    }
    change.SetRotation(match how.turn {
        Some(90) => BitmapRotation::Clockwise90Degrees,
        Some(180) => BitmapRotation::Clockwise180Degrees,
        Some(270) => BitmapRotation::Clockwise270Degrees,
        _ => BitmapRotation::None,
    })?;
    let end = super::ending(&super::name_of(to));
    let (kind, alpha) = match end.as_str() {
        "png" => (BitmapEncoder::PngEncoderId()?, BitmapAlphaMode::Straight),
        "bmp" => (BitmapEncoder::BmpEncoderId()?, BitmapAlphaMode::Ignore),
        "tif" | "tiff" => (BitmapEncoder::TiffEncoderId()?, BitmapAlphaMode::Straight),
        _ => (BitmapEncoder::JpegEncoderId()?, BitmapAlphaMode::Ignore),
    };
    let bitmap = decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            alpha,
            &change,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )?
        .get()?;
    let target = file(to)?.OpenAsync(FileAccessMode::ReadWrite)?.get()?;
    let encoder = BitmapEncoder::CreateAsync(kind, &target)?.get()?;
    encoder.SetSoftwareBitmap(&bitmap)?;
    encoder.FlushAsync()?.get()?;
    target.Close()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows::UI::Color;

    /// A video of one colour.
    pub fn sample(to: &Path, seconds: i64) -> Result<(), String> {
        std::fs::write(to, "").map_err(|e| e.to_string())?;
        on_own_thread(|| {
            let film = MediaComposition::new().map_err(say)?;
            let red = Color {
                A: 255,
                R: 200,
                G: 0,
                B: 0,
            };
            let length = TimeSpan {
                Duration: seconds * 1000 * TICKS_IN_MS,
            };
            let clip = MediaClip::CreateFromColor(red, length).map_err(say)?;
            film.Clips().and_then(|c| c.Append(&clip)).map_err(say)?;
            let profile =
                MediaEncodingProfile::CreateMp4(VideoEncodingQuality::Qvga).map_err(say)?;
            let video = profile.Video().map_err(say)?;
            video
                .SetWidth(320)
                .and_then(|()| video.SetHeight(180))
                .map_err(say)?;
            film.RenderToFileWithProfileAsync(
                &file(to).map_err(say)?,
                MediaTrimmingPreference::Precise,
                &profile,
            )
            .and_then(|work| work.get())
            .map_err(say)
            .map(|_| ())
        })
    }

    /// Seconds, size, and whether it has sound.
    pub fn look(path: &Path) -> Result<(f64, (u32, u32), bool), String> {
        on_own_thread(|| {
            let read = || -> windows::core::Result<_> {
                let file = file(path)?;
                let old = file.Properties()?.GetVideoPropertiesAsync()?.get()?;
                let ticks = old.Duration()?.Duration;
                let profile = MediaEncodingProfile::CreateFromFileAsync(&file)?.get()?;
                Ok((
                    ticks as f64 / (TICKS_IN_MS * 1000) as f64,
                    (old.Width()?, old.Height()?),
                    profile.Audio().is_ok(),
                ))
            };
            read().map_err(say)
        })
    }
}

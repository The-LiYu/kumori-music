use lofty::{
    config::ParseOptions,
    file::TaggedFileExt,
    probe::Probe,
    tag::{ItemKey, Tag},
};
use std::path::Path;

const MAX_BOOST_DB: f32 = 6.0;
const MAX_CUT_DB: f32 = -24.0;
const OUTPUT_PEAK: f32 = 0.98;

/// Pre-read only local-file metadata on the playback worker. Playback samples
/// and audio files are not decoded or altered. A missing or unreadable tag is unity.
pub fn track_gain(path: &Path) -> f32 {
    let read = || {
        let tagged = Probe::open(path)
            .ok()?
            .guess_file_type()
            .ok()?
            .options(
                ParseOptions::new()
                    .read_properties(false)
                    .read_cover_art(false),
            )
            .read()
            .ok()?;
        tagged.primary_tag().and_then(tag_gain).or_else(|| {
            tagged
                .tags()
                .iter()
                .filter(|tag| tag.tag_type() != tagged.primary_tag_type())
                .find_map(tag_gain)
        })
    };
    read().unwrap_or(1.0)
}

fn db(input: &str) -> Option<f32> {
    let input = input.trim();
    let input = match input.split_at_checked(input.len().saturating_sub(2)) {
        Some((number, suffix)) if suffix.eq_ignore_ascii_case("db") => number.trim_end(),
        _ => input,
    };
    let value: f32 = input.parse().ok()?;
    value.is_finite().then_some(value)
}

fn peak(input: &str) -> Option<f32> {
    let value: f32 = input.trim().parse().ok()?;
    // A few compressed sources overshoot unity. Zero/missing/absurd values
    // don't justify boosting since we cannot tell what headroom exists.
    (value > 0.0 && value <= 8.0).then_some(value)
}

fn tag_gain(tag: &Tag) -> Option<f32> {
    let gain = tag
        .get_strings(&ItemKey::ReplayGainTrackGain)
        .find_map(db)?;
    // Use the largest valid duplicate peak, so conflicting tags never allow
    // a louder gain than the most conservative peak in this tag.
    let peak = tag
        .get_strings(&ItemKey::ReplayGainTrackPeak)
        .filter_map(peak)
        .reduce(f32::max);
    let gain = 10.0_f32.powf(gain.clamp(MAX_CUT_DB, MAX_BOOST_DB) / 20.0);
    Some(gain.min(peak.map_or(1.0, |peak| OUTPUT_PEAK / peak)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::tag::{TagExt, TagType};

    fn gain_tag(gain: &str, peak: Option<&str>) -> Tag {
        let mut tag = Tag::new(TagType::Id3v2);
        assert!(tag.insert_text(ItemKey::ReplayGainTrackGain, gain.into()));
        if let Some(peak) = peak {
            assert!(tag.insert_text(ItemKey::ReplayGainTrackPeak, peak.into()));
        }
        tag
    }

    #[test]
    fn track_tags_attenuate_loud_tracks_and_ignore_album_only() {
        let gain = tag_gain(&gain_tag(" -6.00 dB ", Some("1.0"))).unwrap();
        assert!((gain - 0.5011872).abs() < 1e-6);
        let mut album = Tag::new(TagType::Id3v2);
        assert!(album.insert_text(ItemKey::ReplayGainAlbumGain, "-10 dB".into()));
        assert!(tag_gain(&album).is_none());
        assert_eq!(db("-5.5Db"), Some(-5.5));
    }

    #[test]
    fn only_known_headroom_permits_boost_and_caps_output_peak() {
        for p in [None, Some("0"), Some("-0.5"), Some("NaN"), Some("99")] {
            assert_eq!(tag_gain(&gain_tag("+4 dB", p)), Some(1.0));
        }
        let gain = tag_gain(&gain_tag("+20 dB", Some("0.1"))).unwrap();
        assert!((gain - 10.0_f32.powf(6.0 / 20.0)).abs() < 1e-6);
        let constrained = tag_gain(&gain_tag("+6 dB", Some("0.8"))).unwrap();
        assert!((constrained * 0.8 - OUTPUT_PEAK).abs() < 1e-6);
        assert!(tag_gain(&gain_tag("0 dB", Some("1.2"))).unwrap() * 1.2 <= 1.0);
    }

    #[test]
    fn invalid_values_are_ignored_and_excessive_cuts_are_bounded() {
        for invalid in ["NaN dB", "inf dB", "dB", "冫", "1 db extra"] {
            assert!(tag_gain(&gain_tag(invalid, Some("0.2"))).is_none());
        }
        assert_eq!(
            tag_gain(&gain_tag("-9999 dB", None)),
            tag_gain(&gain_tag("-24 dB", None))
        );
    }

    #[test]
    fn reads_id3_replaygain_without_altering_the_local_audio() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("synthetic.wav");
        let mut wave = b"RIFF".to_vec();
        wave.extend(68u32.to_le_bytes());
        wave.extend(b"WAVEfmt ");
        wave.extend(16u32.to_le_bytes());
        wave.extend(1u16.to_le_bytes()); // PCM
        wave.extend(1u16.to_le_bytes()); // mono
        wave.extend(8000u32.to_le_bytes());
        wave.extend(16000u32.to_le_bytes());
        wave.extend(2u16.to_le_bytes());
        wave.extend(16u16.to_le_bytes());
        wave.extend(b"data");
        wave.extend(32u32.to_le_bytes());
        wave.extend([0u8; 32]);
        std::fs::write(&path, wave).unwrap();
        assert_eq!(track_gain(&path), 1.0);
        gain_tag("-6 dB", Some("0.5"))
            .save_to_path(&path, Default::default())
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!((track_gain(&path) - 0.5011872).abs() < 1e-6);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(track_gain(&temp.path().join("missing.mp3")), 1.0);
    }
}

// Apply the per-track multiplier before the existing EQ and hardware volume.
// The saved setting can change live; make the transition over about 12 ms.
pub(super) struct Gain<S> {
    source: S,
    control: std::sync::Arc<std::sync::atomic::AtomicU32>,
    value: f32,
    target: f32,
    step: f32,
    remaining: u32,
    channel: u16,
}
impl<S: rodio::Source> Gain<S> {
    pub(super) fn new(source: S, control: std::sync::Arc<std::sync::atomic::AtomicU32>) -> Self {
        let value = f32::from_bits(control.load(std::sync::atomic::Ordering::Relaxed));
        Self {
            source,
            control,
            value,
            target: value,
            step: 0.0,
            remaining: 0,
            channel: 0,
        }
    }
}
impl<S: rodio::Source> Iterator for Gain<S> {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let ch = self.source.channels().max(1);
        if self.channel >= ch {
            self.channel = 0;
        }
        if self.channel == 0 {
            let target = f32::from_bits(self.control.load(std::sync::atomic::Ordering::Relaxed));
            if target != self.target {
                self.target = target;
                self.remaining = (self.source.sample_rate() / 83).max(1);
                self.step = (target - self.value) / self.remaining as f32;
            }
            if self.remaining != 0 {
                self.remaining -= 1;
                self.value = if self.remaining == 0 {
                    self.target
                } else {
                    self.value + self.step
                };
            }
        }
        self.channel = (self.channel + 1) % ch;
        let value = self.source.next()?;
        if self.value == 1.0 {
            Some(value)
        } else {
            Some((value * self.value).clamp(-1.0, 1.0))
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source.size_hint()
    }
}

impl<S: rodio::Source> rodio::Source for Gain<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }
    fn channels(&self) -> u16 {
        self.source.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.source.sample_rate()
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        self.source.total_duration()
    }
    fn try_seek(&mut self, position: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        self.source.try_seek(position)?;
        self.channel = 0;
        Ok(())
    }
}

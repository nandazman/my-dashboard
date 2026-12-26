//! The pictures of the sprite: one PNG strip per mood, and pack.json. README.md describes a pack.

use std::{collections::HashMap, fs, io::Cursor, path::Path};

use serde::Deserialize;

const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_FRAME: u32 = 512;
const MAX_FRAMES: u32 = 120;
const FRAME_MS: u32 = 120;
/// Faster than this only costs processor time.
const MIN_MS: u32 = 30;

type Error = Box<dyn std::error::Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mood {
    Idle,
    Sleeping,
    Working,
    Asking,
    Finished,
    Dragged,
    Walking,
}

impl Mood {
    const ALL: [Self; 7] = [
        Self::Idle,
        Self::Sleeping,
        Self::Working,
        Self::Asking,
        Self::Finished,
        Self::Dragged,
        Self::Walking,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Sleeping => "sleeping",
            Self::Working => "working",
            Self::Asking => "asking",
            Self::Finished => "finished",
            Self::Dragged => "dragged",
            Self::Walking => "walking",
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Times {
    All(u32),
    Each(Vec<u32>),
}

/// pack.json. Everything in it is optional.
#[derive(Default, Deserialize)]
#[serde(default)]
struct About {
    /// Pixels around the character in each frame, for what sticks out of it.
    margin: u32,
    ms: HashMap<String, Times>,
    /// The frame that a mood goes on with after its last one.
    #[serde(rename = "loop")]
    again: HashMap<String, usize>,
}

/// The frames of one mood in the size of the screen, side by side in blue, green, red, alpha, premultiplied.
#[derive(Debug, PartialEq)]
pub struct Strip {
    pub pixels: Vec<u8>,
    /// The width and height of a frame.
    pub side: u32,
    pub ms: Vec<u32>,
    pub again: usize,
}

impl Strip {
    /// Every frame looks the other way.
    pub fn mirror(&mut self) {
        for row in self.pixels.chunks_exact_mut(self.side as usize * 4) {
            row.reverse();
            row.as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p.reverse());
        }
    }
}

pub struct Pack {
    files: HashMap<Mood, Vec<u8>>,
    about: About,
}

impl Pack {
    pub fn calico() -> Self {
        macro_rules! file {
            ($name:literal) => {
                include_bytes!(concat!("../../sprites/calico/", $name)).as_slice()
            };
        }
        let read = |name: &str| {
            Some(match name {
                "idle.png" => file!("idle.png").to_vec(),
                "sleeping.png" => file!("sleeping.png").to_vec(),
                "working.png" => file!("working.png").to_vec(),
                "asking.png" => file!("asking.png").to_vec(),
                "finished.png" => file!("finished.png").to_vec(),
                "dragged.png" => file!("dragged.png").to_vec(),
                "walking.png" => file!("walking.png").to_vec(),
                "pack.json" => file!("pack.json").to_vec(),
                _ => return None,
            })
        };
        Self::new(read).expect("the built-in pack is right")
    }

    /// The user's own pack, or the cat if there is none or a file of it is wrong.
    pub fn load(folder: &Path) -> Self {
        if !folder.join("idle.png").exists() {
            return Self::calico();
        }
        let read = |name: &str| {
            let file = folder.join(name);
            let size = fs::metadata(&file).ok()?.len();
            // An empty file is as wrong as one that is too large.
            Some(if size > MAX_FILE {
                Vec::new()
            } else {
                fs::read(file).ok()?
            })
        };
        Self::new(read).and_then(Self::check).unwrap_or_else(|e| {
            log!("the sprite in {} is not used: {e}", folder.display());
            Self::calico()
        })
    }

    fn new(read: impl Fn(&str) -> Option<Vec<u8>>) -> Result<Self, Error> {
        let about = match read("pack.json") {
            Some(text) => serde_json::from_slice(&text)?,
            None => About::default(),
        };
        let mut files = HashMap::new();
        for mood in Mood::ALL {
            if let Some(file) = read(&format!("{}.png", mood.name())) {
                files.insert(mood, file);
            }
        }
        Ok(Self { files, about })
    }

    fn check(self) -> Result<Self, Error> {
        for mood in Mood::ALL {
            self.strip(mood, 1)
                .map_err(|e| format!("{}: {e}", mood.name()))?;
        }
        Ok(self)
    }

    /// `size` is that of the character on the screen, without the margin.
    pub fn strip(&self, mood: Mood, size: u32) -> Result<Strip, Error> {
        // A mood without a picture looks idle.
        let mood = if self.files.contains_key(&mood) {
            mood
        } else {
            Mood::Idle
        };
        let file = self.files.get(&mood).ok_or("there is no idle.png")?;
        let (pixels, width, frame) = decode(file)?;
        let count = width / frame;
        if self.about.margin * 2 >= frame {
            return Err("the margin is larger than the frame".into());
        }
        let ms = match self.about.ms.get(mood.name()) {
            Some(Times::Each(all)) if all.len() == count as usize => all.clone(),
            Some(Times::Each(all)) => {
                return Err(format!("{} times for {count} frames", all.len()).into());
            }
            Some(Times::All(ms)) => vec![*ms; count as usize],
            None => vec![FRAME_MS; count as usize],
        };
        let again = self.about.again.get(mood.name()).copied().unwrap_or(0);
        if again >= ms.len() {
            return Err("the loop starts after the last frame".into());
        }
        let side = (size * frame)
            .div_ceil(frame - 2 * self.about.margin)
            .max(1);
        Ok(Strip {
            pixels: scale(&pixels, frame, count, side),
            side,
            ms: ms.into_iter().map(|ms| ms.max(MIN_MS)).collect(),
            again,
        })
    }
}

/// The pixels, the width of the strip and the height, which is the side of a frame.
fn decode(file: &[u8]) -> Result<(Vec<u8>, u32, u32), Error> {
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if height == 0
        || height > MAX_FRAME
        || width % height != 0
        || !(1..=MAX_FRAMES).contains(&(width / height))
    {
        return Err(format!(
            "{width} x {height} is not a row of square frames up to {MAX_FRAME} pixels"
        )
        .into());
    }
    let mut raw = vec![0; reader.output_buffer_size().ok_or("too large")?];
    let info = reader.next_frame(&mut raw)?;
    let pixels = raw[..info.buffer_size()]
        .chunks_exact(info.color_type.samples())
        .flat_map(|p| {
            let ([r, g, b], a) = match *p {
                [grey, a] => ([grey; 3], a),
                [r, g, b, a] => ([r, g, b], a),
                _ => ([0; 3], 0),
            };
            let times = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            [times(b), times(g), times(r), a]
        })
        .collect();
    Ok((pixels, width, height))
}

/// For each new pixel the old ones under it, by how much of them it covers. Pixel art that grows keeps its edges.
fn covers(old: u32, new: u32) -> Vec<Vec<(usize, f32)>> {
    let step = old as f32 / new as f32;
    (0..new)
        .map(|i| {
            let (from, to) = (i as f32 * step, ((i + 1) as f32 * step).min(old as f32));
            (from as u32..(to.ceil() as u32).min(old))
                .map(|p| {
                    (
                        p as usize,
                        (to.min((p + 1) as f32) - from.max(p as f32)) / step,
                    )
                })
                .filter(|(_, part)| *part > 0.0)
                .collect()
        })
        .collect()
}

fn scale(pixels: &[u8], frame: u32, count: u32, side: u32) -> Vec<u8> {
    if frame == side {
        return pixels.to_vec();
    }
    let parts = covers(frame, side);
    let (frame, count, side) = (frame as usize, count as usize, side as usize);
    let mut out = Vec::with_capacity(side * side * count * 4);
    let mut row = vec![0f32; frame * count * 4];
    for down in &parts {
        row.fill(0.0);
        for (y, part) in down {
            let line = &pixels[y * frame * count * 4..][..frame * count * 4];
            row.iter_mut()
                .zip(line)
                .for_each(|(sum, p)| *sum += *p as f32 * part);
        }
        for f in 0..count {
            for across in &parts {
                for c in 0..4 {
                    let sum: f32 = across
                        .iter()
                        .map(|(x, part)| row[((f * frame + x) * 4) + c] * part)
                        .sum();
                    out.push((sum + 0.5) as u8);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        let data = color.repeat((width * height) as usize);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&data)
            .unwrap();
        file
    }

    fn pack(files: &[(&str, Vec<u8>)]) -> Result<Pack, Error> {
        Pack::new(|name| {
            files
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, file)| file.clone())
        })?
        .check()
    }

    #[test]
    fn the_cat_has_every_mood_in_both_sizes() {
        let cat = Pack::calico();
        for mood in Mood::ALL {
            for size in [64, 96, 192] {
                let strip = cat.strip(mood, size).unwrap();
                assert_eq!(strip.side, (size * 4).div_ceil(3));
                assert_eq!(
                    strip.pixels.len(),
                    (strip.side * strip.side * 4) as usize * strip.ms.len()
                );
                assert!(strip.pixels.iter().any(|p| *p > 0));
            }
        }
    }

    #[test]
    fn one_picture_is_a_pack() {
        let one = pack(&[("idle.png", picture(32, 32, [200, 100, 50, 128]))]).unwrap();
        let strip = one.strip(Mood::Working, 64).unwrap();
        assert_eq!((strip.side, strip.ms.len()), (64, 1));
        assert_eq!(strip.pixels[..4], [25, 50, 100, 128]);
    }

    #[test]
    fn times_and_the_margin_come_from_the_json() {
        let json = br#"{ "margin": 8, "ms": { "idle": 5, "working": [100, 200] }, "loop": { "working": 1 } }"#;
        let files = [
            ("idle.png", picture(32, 32, [255; 4])),
            ("working.png", picture(64, 32, [255; 4])),
            ("pack.json", json.to_vec()),
        ];
        let pack = pack(&files).unwrap();
        let strip = pack.strip(Mood::Working, 16).unwrap();
        assert_eq!(
            (strip.side, &*strip.ms, strip.again),
            (32, &[100, 200][..], 1)
        );
        assert_eq!(pack.strip(Mood::Idle, 16).unwrap().ms, [MIN_MS]);
    }

    #[test]
    fn a_wrong_pack_is_refused() {
        let idle = || ("idle.png", picture(8, 8, [255; 4]));
        let json = |text: &str| ("pack.json", text.as_bytes().to_vec());
        let wrong: [&[(&str, Vec<u8>)]; 8] = [
            &[],
            &[("idle.png", b"not a png".to_vec())],
            &[("idle.png", picture(12, 8, [255; 4]))],
            &[("idle.png", picture(600, 600, [255; 4]))],
            &[idle(), ("working.png", Vec::new())],
            &[idle(), json("no json")],
            &[idle(), json(r#"{ "margin": 4 }"#)],
            &[idle(), json(r#"{ "ms": { "idle": [1, 2] } }"#)],
        ];
        for (i, files) in wrong.iter().enumerate() {
            assert!(pack(files).is_err(), "pack {i}");
        }
    }

    #[test]
    fn a_folder_replaces_the_cat_and_a_broken_one_does_not() {
        let folder = std::env::temp_dir().join(format!("sprite-pack-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let side = |pack: Pack| pack.strip(Mood::Idle, 96).unwrap().ms.len();
        let cat = side(Pack::calico());
        assert_eq!(side(Pack::load(&folder)), cat);
        fs::write(folder.join("idle.png"), picture(16, 16, [255; 4])).unwrap();
        assert_eq!(side(Pack::load(&folder)), 1);
        fs::write(folder.join("working.png"), b"broken").unwrap();
        assert_eq!(side(Pack::load(&folder)), cat);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_mirrored_strip_turns_each_frame_and_no_colour() {
        let mut strip = Strip {
            pixels: (0..16).collect(),
            side: 2,
            ms: vec![100],
            again: 0,
        };
        strip.mirror();
        let turned = [4, 5, 6, 7, 0, 1, 2, 3, 12, 13, 14, 15, 8, 9, 10, 11];
        assert_eq!(strip.pixels, turned);
    }

    #[test]
    fn scaling_keeps_the_mean() {
        let half = scale(
            &[
                0, 0, 0, 0, 200, 200, 200, 200, 0, 0, 0, 0, 200, 200, 200, 200,
            ],
            2,
            1,
            1,
        );
        assert_eq!(half, [100; 4]);
        assert_eq!(scale(&[9; 4], 1, 1, 3), [9; 36]);
    }
}

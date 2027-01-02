// SPDX-FileCopyrightText: © 2027 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lens calibrations and one-pass corrections for straight sensor light.

use super::rows;

const HEADER: &[u8] = b"RAW-LENS-DATABASE version 1\n\
Made from Lensfun's database: https://github.com/lensfun/lensfun\n\
License: CC BY-SA 3.0\n\
Source: https://github.com/lensfun/lensfun/tree/master/data/db\n\n";
const MAGIC: &[u8; 4] = b"LNS1";
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_RECORDS: usize = 100_000;

/// A photo's camera and lens metadata.
#[derive(Debug, Clone, Copy)]
pub struct Taken<'a> {
    pub maker: &'a str,
    pub model: &'a str,
    pub lens: &'a str,
    pub focal: f32,
    pub aperture: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct Mount {
    name: String,
    compatible: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Camera {
    makers: Vec<String>,
    models: Vec<String>,
    mount: String,
    crop: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct DistortionSample {
    model: u8,
    focal: f32,
    terms: [f32; 5],
}

#[derive(Debug, Clone, PartialEq)]
struct TcaSample {
    model: u8,
    focal: f32,
    terms: [f32; 6],
}

#[derive(Debug, Clone, PartialEq)]
struct VignetteSample {
    model: u8,
    focal: f32,
    aperture: f32,
    distance: f32,
    terms: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
struct Calibration {
    crop: f32,
    aspect: f32,
    distortion: Vec<DistortionSample>,
    tca: Vec<TcaSample>,
    vignetting: Vec<VignetteSample>,
}

#[derive(Debug, Clone, PartialEq)]
struct LensEntry {
    makers: Vec<String>,
    models: Vec<String>,
    focal_min: f32,
    focal_max: f32,
    mounts: Vec<String>,
    fixed: bool,
    center_x: f32,
    center_y: f32,
    calibrations: Vec<Calibration>,
}

/// The packed camera, mount and lens database.
#[derive(Debug, Clone, PartialEq)]
pub struct List {
    mounts: Vec<Mount>,
    cameras: Vec<Camera>,
    lenses: Vec<LensEntry>,
}

/// How much lighter each place of a picture got when its lens was put right.
#[derive(Debug, Clone)]
pub struct Corners {
    mapping: Mapping,
    zoom: f32,
    /// Where the picture that's left begins in the one that was put right.
    from: (usize, usize),
}

impl Corners {
    pub fn at(&self, x: usize, y: usize) -> f32 {
        let (x, y) = ((x + self.from.0) as f32, (y + self.from.1) as f32);
        let (x, y) = self.mapping.source(x, y, self.zoom, 1);
        self.mapping.vignette_gain(x, y)
    }
}

/// The corrections applicable to one photo.
#[derive(Debug, Clone, PartialEq)]
pub struct Lens {
    /// The database name of the lens.
    pub name: String,
    crop: f32,
    center_x: f32,
    center_y: f32,
    distortion: Option<Distortion>,
    tca: Option<Tca>,
    vignetting: Option<Vignetting>,
}

#[derive(Debug, Clone, PartialEq)]
struct Distortion {
    model: u8,
    crop: f32,
    aspect: f32,
    terms: [f32; 5],
}

#[derive(Debug, Clone, PartialEq)]
struct Tca {
    model: u8,
    crop: f32,
    aspect: f32,
    terms: [f32; 6],
}

#[derive(Debug, Clone, PartialEq)]
struct Vignetting {
    crop: f32,
    terms: [f32; 3],
}

#[derive(Debug, Clone)]
struct Mapping {
    width: usize,
    height: usize,
    center_x: f32,
    center_y: f32,
    frame_x: f32,
    frame_y: f32,
    half_short: f32,
    distortion_scale: f32,
    tca_scale: f32,
    vignette_scale: f32,
    distortion: Option<Distortion>,
    tca: Option<Tca>,
    vignetting: Option<Vignetting>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(count)?;
        let part = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(part)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u16(&mut self) -> Option<u16> {
        let mut value = [0u8; 2];
        value.copy_from_slice(self.take(2)?);
        Some(u16::from_le_bytes(value))
    }

    fn u32(&mut self) -> Option<u32> {
        let mut value = [0u8; 4];
        value.copy_from_slice(self.take(4)?);
        Some(u32::from_le_bytes(value))
    }

    fn f32(&mut self) -> Option<f32> {
        let mut value = [0u8; 4];
        value.copy_from_slice(self.take(4)?);
        let value = f32::from_le_bytes(value);
        value.is_finite().then_some(value)
    }

    fn count(&mut self, minimum_size: usize) -> Option<usize> {
        let count = usize::from(self.u16()?);
        if count > MAX_RECORDS || count > self.remaining() / minimum_size.max(1) {
            return None;
        }
        Some(count)
    }

    fn string(&mut self) -> Option<String> {
        let len = usize::from(self.u16()?);
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    fn string_at(strings: &[String], index: u16) -> Option<String> {
        strings.get(usize::from(index)).cloned()
    }

    fn string_ids(&mut self, strings: &[String]) -> Option<Vec<String>> {
        let count = usize::from(self.u8()?);
        if count > self.remaining() / 2 {
            return None;
        }
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(Self::string_at(strings, self.u16()?)?);
        }
        Some(values)
    }

    fn terms<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut terms = [0.0; N];
        for term in &mut terms {
            *term = self.f32()?;
        }
        Some(terms)
    }
}

impl List {
    /// Read the versioned Lensfun-derived list. Invalid or incomplete data is not usable.
    pub fn read(bytes: &[u8]) -> Option<List> {
        if bytes.len() > MAX_FILE_BYTES {
            return None;
        }
        let data = bytes.strip_prefix(HEADER)?;
        let mut envelope = Reader::new(data);
        if envelope.take(MAGIC.len())? != MAGIC {
            return None;
        }
        let checksum = envelope.u32()?;
        let payload = envelope.take(envelope.remaining())?;
        if crc32(payload) != checksum {
            return None;
        }
        let mut reader = Reader::new(payload);

        let string_count = reader.count(2)?;
        let mut strings = Vec::with_capacity(string_count);
        for _ in 0..string_count {
            strings.push(reader.string()?);
        }

        let mount_count = reader.count(3)?;
        let mut mounts = Vec::with_capacity(mount_count);
        for _ in 0..mount_count {
            let name = Reader::string_at(&strings, reader.u16()?)?;
            let compatible = reader.string_ids(&strings)?;
            mounts.push(Mount { name, compatible });
        }

        let camera_count = reader.count(14)?;
        let mut cameras = Vec::with_capacity(camera_count);
        for _ in 0..camera_count {
            let makers = reader.string_ids(&strings)?;
            let models = reader.string_ids(&strings)?;
            let _variant = Reader::string_at(&strings, reader.u16()?)?;
            let mount = Reader::string_at(&strings, reader.u16()?)?;
            let crop = reader.f32()?;
            if makers.is_empty() || models.is_empty() || mount.is_empty() || crop <= 0.0 {
                return None;
            }
            cameras.push(Camera {
                makers,
                models,
                mount,
                crop,
            });
        }

        let lens_count = reader.count(33)?;
        let mut lenses = Vec::with_capacity(lens_count);
        for _ in 0..lens_count {
            let makers = reader.string_ids(&strings)?;
            let models = reader.string_ids(&strings)?;
            let focal_min = reader.f32()?;
            let focal_max = reader.f32()?;
            let aperture_min = reader.f32()?;
            let aperture_max = reader.f32()?;
            let center_x = reader.f32()?;
            let center_y = reader.f32()?;
            let mounts = reader.string_ids(&strings)?;
            let fixed = match reader.u8()? {
                0 => false,
                1 => true,
                _ => return None,
            };
            let calibration_count = usize::from(reader.u8()?);
            if calibration_count > reader.remaining() / 18
                || makers.is_empty()
                || models.is_empty()
                || focal_min < 0.0
                || focal_max < focal_min
                || aperture_min < 0.0
                || aperture_max < aperture_min
            {
                return None;
            }
            let mut calibrations = Vec::with_capacity(calibration_count);
            for _ in 0..calibration_count {
                let crop = reader.f32()?;
                let aspect = reader.f32()?;
                if crop <= 0.0 || aspect < 1.0 {
                    return None;
                }
                let distortion_count = reader.count(29)?;
                let mut distortion = Vec::with_capacity(distortion_count);
                for _ in 0..distortion_count {
                    let model = reader.u8()?;
                    let focal = reader.f32()?;
                    let real_focal = reader.f32()?;
                    let terms = reader.terms()?;
                    if model > 3 || focal < 0.0 || real_focal < 0.0 {
                        return None;
                    }
                    distortion.push(DistortionSample {
                        model,
                        focal,
                        terms,
                    });
                }

                let tca_count = reader.count(29)?;
                let mut tca = Vec::with_capacity(tca_count);
                for _ in 0..tca_count {
                    let model = reader.u8()?;
                    let focal = reader.f32()?;
                    let terms = reader.terms()?;
                    if model > 2 || focal < 0.0 {
                        return None;
                    }
                    tca.push(TcaSample {
                        model,
                        focal,
                        terms,
                    });
                }

                let vignetting_count = reader.count(25)?;
                let mut vignetting = Vec::with_capacity(vignetting_count);
                for _ in 0..vignetting_count {
                    let model = reader.u8()?;
                    let focal = reader.f32()?;
                    let aperture = reader.f32()?;
                    let distance = reader.f32()?;
                    let terms = reader.terms()?;
                    if model > 1 || focal < 0.0 || aperture < 0.0 || distance < 0.0 {
                        return None;
                    }
                    vignetting.push(VignetteSample {
                        model,
                        focal,
                        aperture,
                        distance,
                        terms,
                    });
                }
                calibrations.push(Calibration {
                    crop,
                    aspect,
                    distortion,
                    tca,
                    vignetting,
                });
            }
            lenses.push(LensEntry {
                makers,
                models,
                focal_min,
                focal_max,
                mounts,
                fixed,
                center_x,
                center_y,
                calibrations,
            });
        }
        if reader.remaining() != 0 {
            return None;
        }
        Some(List {
            mounts,
            cameras,
            lenses,
        })
    }

    /// Find a lens only when the camera, mount, name and focal length agree.
    pub fn find(&self, taken: &Taken<'_>) -> Option<Lens> {
        if !taken.focal.is_finite() || taken.focal <= 0.0 {
            return None;
        }

        let mut camera_matches = self.cameras.iter().filter(|camera| {
            maker_matches(taken.maker, &camera.makers)
                && camera
                    .models
                    .iter()
                    .any(|model| same_camera_model(taken.model, model, taken.maker, &camera.makers))
        });
        let camera = camera_matches.next()?;
        if camera_matches
            .any(|other| other.mount != camera.mount || (other.crop - camera.crop).abs() > 0.001)
        {
            return None;
        }

        let compatible = self
            .mounts
            .iter()
            .find(|mount| mount.name == camera.mount)
            .map(|mount| mount.compatible.as_slice())
            .unwrap_or(&[]);
        let mut best_score = 0;
        let mut best: Option<Lens> = None;
        let mut best_entry: Option<&LensEntry> = None;
        let mut ambiguous = false;
        // (one with a stabiliser, or a newer one, that the photo's short name may mean as well)
        let mut rivals = Vec::new();
        for entry in &self.lenses {
            if taken.focal < entry.focal_min - 0.001
                || taken.focal > entry.focal_max + 0.001
                || entry.focal_min <= 0.0
            {
                continue;
            }
            let fixed_for_camera = entry.fixed
                && maker_matches(taken.maker, &entry.makers)
                && entry.models.iter().any(|model| {
                    same_camera_model(taken.model, model, taken.maker, &camera.makers)
                });
            // (a lens that can't come off needs no name: the photo may call it anything)
            let built_in = entry.mounts.contains(&camera.mount) && never_comes_off(&camera.mount);
            if built_in
                && entry.models.iter().any(|m| {
                    [", with ", "lens-to-subject", ", macro"]
                        .iter()
                        .any(|other| m.contains(other))
                })
            {
                continue;
            }
            if !fixed_for_camera
                && !entry
                    .mounts
                    .iter()
                    .any(|mount| mount == &camera.mount || compatible.contains(mount))
            {
                continue;
            }
            let score = entry
                .models
                .iter()
                .filter_map(|model| lens_name_score(taken.lens, model, &entry.makers))
                .max()
                .filter(|score| *score > 0 || !built_in)
                .or(built_in.then_some(1));
            let Some(score) = score else {
                continue;
            };
            if score > 0 && score < best_score {
                continue;
            }
            let Some(candidate) = make_lens(entry, taken.focal, taken.aperture, camera.crop) else {
                continue;
            };
            if score == 0 {
                rivals.push(candidate);
            } else if score > best_score {
                best_score = score;
                best = Some(candidate);
                best_entry = Some(entry);
                ambiguous = false;
            } else if score == 2
                && let Some(twin) = best_entry.filter(|twin| twin.makers == entry.makers)
            {
                // (the very same name: one lens, measured twice. What was measured on a sensor like this one counts)
                let (new, old) = (
                    nearest_sensor(entry, camera.crop),
                    nearest_sensor(twin, camera.crop),
                );
                if new < old {
                    best = Some(candidate);
                    best_entry = Some(entry);
                    ambiguous = false;
                } else if new == old
                    && best
                        .as_ref()
                        .is_some_and(|b| !same_correction(b, &candidate))
                {
                    ambiguous = true;
                }
            } else if let Some(previous) = best.as_ref()
                && !same_correction(previous, &candidate)
            {
                ambiguous = true;
            }
        }
        if best_score < 2
            && let Some(one) = &best
        {
            ambiguous |= rivals.iter().any(|other| !same_correction(one, other));
        }
        if ambiguous { None } else { best }
    }
}

fn make_lens(entry: &LensEntry, focal: f32, aperture: f32, camera_crop: f32) -> Option<Lens> {
    let name = entry.models.first()?.clone();
    let distortion = best_calibration(&entry.calibrations, camera_crop, |cal| {
        !cal.distortion.is_empty()
    })
    .and_then(|cal| interpolate_distortion(&cal.distortion, focal))
    .map(|(model, terms)| Distortion {
        model,
        crop: best_calibration(&entry.calibrations, camera_crop, |cal| {
            !cal.distortion.is_empty()
        })
        .map_or(camera_crop, |cal| cal.crop),
        aspect: best_calibration(&entry.calibrations, camera_crop, |cal| {
            !cal.distortion.is_empty()
        })
        .map_or(1.5, |cal| cal.aspect),
        terms,
    });
    let tca = best_calibration(&entry.calibrations, camera_crop, |cal| !cal.tca.is_empty())
        .and_then(|cal| interpolate_tca(&cal.tca, focal))
        .map(|(model, terms)| Tca {
            model,
            crop: best_calibration(&entry.calibrations, camera_crop, |cal| !cal.tca.is_empty())
                .map_or(camera_crop, |cal| cal.crop),
            aspect: best_calibration(&entry.calibrations, camera_crop, |cal| !cal.tca.is_empty())
                .map_or(1.5, |cal| cal.aspect),
            terms,
        });
    let vignetting = best_calibration(&entry.calibrations, camera_crop, |cal| {
        !cal.vignetting.is_empty()
    })
    .and_then(|cal| {
        interpolate_vignetting(
            &cal.vignetting,
            focal,
            aperture,
            entry.focal_min,
            entry.focal_max,
        )
        .map(|terms| Vignetting {
            crop: cal.crop,
            terms,
        })
    });
    Some(Lens {
        name,
        crop: camera_crop,
        center_x: entry.center_x,
        center_y: entry.center_y,
        distortion: distortion.filter(|model| !model.is_identity()),
        tca: tca.filter(|model| !model.is_identity()),
        vignetting: vignetting.filter(|model| !model.is_identity()),
    })
}

/// How unlike the sensor is that the lens was measured on (or the picture was bent on, if anything says that).
fn nearest_sensor(entry: &LensEntry, camera_crop: f32) -> f32 {
    let unlike = |bent: bool| {
        best_calibration(&entry.calibrations, camera_crop, |c| {
            !bent || !c.distortion.is_empty()
        })
        .map(|c| (camera_crop / c.crop).ln().abs())
    };
    // (ten: one that says nothing of what's bent comes after any that does)
    unlike(true)
        .or_else(|| unlike(false).map(|u| u + 10.0))
        .unwrap_or(f32::INFINITY)
}

/// Lensfun's rule: the mount of a camera whose lens is built in begins with a small letter.
fn never_comes_off(mount: &str) -> bool {
    mount.starts_with(|c: char| c.is_lowercase())
}

fn best_calibration(
    calibrations: &[Calibration],
    camera_crop: f32,
    has: impl Fn(&Calibration) -> bool,
) -> Option<&Calibration> {
    calibrations
        .iter()
        // (what lies further out than the sensor it was measured on, nobody measured. Lensfun's own tolerance: the
        // same kind of sensor has a few sizes)
        .filter(|calibration| has(calibration) && camera_crop >= calibration.crop * 0.96)
        .min_by(|a, b| {
            let a_scale = (camera_crop / a.crop).ln().abs();
            let b_scale = (camera_crop / b.crop).ln().abs();
            a_scale.total_cmp(&b_scale)
        })
}

fn interpolate_distortion(samples: &[DistortionSample], focal: f32) -> Option<(u8, [f32; 5])> {
    let model = nearest_model(
        samples.iter().map(|sample| (sample.model, sample.focal)),
        focal,
    )?;
    let values: Vec<_> = samples
        .iter()
        .filter(|sample| sample.model == model && sample.focal > 0.0)
        .collect();
    let terms = interpolate_by_focal(&values, focal, |sample| sample.focal, |sample| sample.terms)?;
    Some((model, terms))
}

fn interpolate_tca(samples: &[TcaSample], focal: f32) -> Option<(u8, [f32; 6])> {
    let model = nearest_model(
        samples.iter().map(|sample| (sample.model, sample.focal)),
        focal,
    )?;
    let values: Vec<_> = samples
        .iter()
        .filter(|sample| sample.model == model && sample.focal > 0.0)
        .collect();
    let terms = interpolate_by_focal(&values, focal, |sample| sample.focal, |sample| sample.terms)?;
    Some((model, terms))
}

fn nearest_model(samples: impl Iterator<Item = (u8, f32)>, focal: f32) -> Option<u8> {
    let mut nearest = None;
    let mut nearest_distance = f32::INFINITY;
    let mut conflict = false;
    for (model, sample_focal) in samples.filter(|(model, sample_focal)| {
        *model > 0 && sample_focal.is_finite() && *sample_focal > 0.0
    }) {
        let distance = (sample_focal - focal).abs();
        if distance + 0.000_001 < nearest_distance {
            nearest = Some(model);
            nearest_distance = distance;
            conflict = false;
        } else if (distance - nearest_distance).abs() <= 0.000_001
            && nearest.is_some_and(|found| found != model)
        {
            conflict = true;
        }
    }
    if conflict { None } else { nearest }
}

fn interpolate_by_focal<const N: usize, T>(
    samples: &[&T],
    focal: f32,
    sample_focal: impl Fn(&T) -> f32,
    sample_terms: impl Fn(&T) -> [f32; N],
) -> Option<[f32; N]>
where
    T: ?Sized,
{
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| sample_focal(a).total_cmp(&sample_focal(b)));
    let first = *sorted.first()?;
    let last = *sorted.last()?;
    if focal <= sample_focal(first) {
        return Some(sample_terms(first));
    }
    if focal >= sample_focal(last) {
        return Some(sample_terms(last));
    }
    for pair in sorted.windows(2) {
        let (Some(left), Some(right)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let (left_focal, right_focal) = (sample_focal(left), sample_focal(right));
        if (focal - left_focal).abs() <= 0.000_001 {
            return Some(sample_terms(left));
        }
        if (focal - right_focal).abs() <= 0.000_001 {
            return Some(sample_terms(right));
        }
        if left_focal < focal && focal < right_focal {
            let t = (focal - left_focal) / (right_focal - left_focal);
            let a = sample_terms(left);
            let b = sample_terms(right);
            return Some(std::array::from_fn(|i| lerp(a[i], b[i], t)));
        }
    }
    None
}

fn interpolate_vignetting(
    samples: &[VignetteSample],
    focal: f32,
    aperture: f32,
    lens_min_focal: f32,
    lens_max_focal: f32,
) -> Option<[f32; 3]> {
    if !aperture.is_finite() || aperture <= 0.0 {
        return None;
    }
    let supported: Vec<_> = samples
        .iter()
        .filter(|sample| {
            sample.model == 1
                && sample.focal > 0.0
                && sample.aperture > 0.0
                && sample.distance > 0.0
        })
        .collect();
    if supported.is_empty() {
        return None;
    }
    let min_focal = supported
        .iter()
        .fold(f32::INFINITY, |min, sample| min.min(sample.focal));
    let max_focal = supported
        .iter()
        .fold(f32::NEG_INFINITY, |max, sample| max.max(sample.focal));
    let min_aperture = supported
        .iter()
        .fold(f32::INFINITY, |min, sample| min.min(sample.aperture));
    let max_aperture = supported
        .iter()
        .fold(f32::NEG_INFINITY, |max, sample| max.max(sample.aperture));
    let focal = focal.clamp(min_focal, max_focal);
    let aperture = aperture.clamp(min_aperture, max_aperture);
    if let Some(exact) = supported.iter().find(|sample| {
        (sample.focal - focal).abs() < 0.000_1 && (sample.aperture - aperture).abs() < 0.000_1
    }) {
        return Some(exact.terms);
    }

    let max_distance = supported
        .iter()
        .fold(0.0f32, |max, sample| max.max(sample.distance));
    let focal_span = lens_max_focal - lens_min_focal;
    let target_focal_axis = if focal_span > 0.0 {
        (focal - lens_min_focal) / focal_span
    } else {
        0.0
    };
    let target_aperture_axis = 4.0 / aperture;
    let target_distance_axis = 0.1 / max_distance;
    let mut sum = [0.0f64; 3];
    let mut total = 0.0f64;
    for sample in supported {
        let sample_focal_axis = if focal_span > 0.0 {
            (sample.focal - lens_min_focal) / focal_span
        } else {
            0.0
        };
        let df = sample_focal_axis - target_focal_axis;
        let da = 4.0 / sample.aperture - target_aperture_axis;
        let dd = 0.1 / sample.distance - target_distance_axis;
        let distance = (df * df + da * da + dd * dd).sqrt();
        if distance < 0.000_1 {
            return Some(sample.terms);
        }
        let weight = f64::from(distance).powf(-3.5);
        for (to, value) in sum.iter_mut().zip(sample.terms) {
            *to += f64::from(value) * weight;
        }
        total += weight;
    }
    (total > 0.0).then(|| sum.map(|value| (value / total) as f32))
}

impl Distortion {
    fn is_identity(&self) -> bool {
        self.terms.iter().all(|term| term.abs() < f32::EPSILON)
    }
}

impl Tca {
    fn is_identity(&self) -> bool {
        if self.model == 1 {
            (self.terms[0] - 1.0).abs() < f32::EPSILON && (self.terms[1] - 1.0).abs() < f32::EPSILON
        } else {
            (self.terms[0] - 1.0).abs() < f32::EPSILON
                && (self.terms[1] - 1.0).abs() < f32::EPSILON
                && self.terms[2..].iter().all(|term| term.abs() < f32::EPSILON)
        }
    }
}

impl Vignetting {
    fn is_identity(&self) -> bool {
        self.terms.iter().all(|term| term.abs() < f32::EPSILON)
    }
}

impl Lens {
    /// Where the green of output pixel `(x, y)` is read from the source.
    #[cfg(test)]
    pub fn point(&self, w: usize, h: usize, x: f32, y: f32) -> (f32, f32) {
        let Some(mapping) = self.mapping(w, h) else {
            return (x, y);
        };
        let zoom = self.zoom(&mapping);
        mapping.source(x, y, zoom, 1)
    }

    /// Correct one full sensor frame in a single sampling pass. Lighter corners may need more room than
    /// there is: then the whole picture is made darker by the factor that comes with it, so that no colour
    /// is cut off before the others.
    pub fn straighten(&self, w: usize, h: usize, px: &[[u16; 3]]) -> (Vec<[u16; 3]>, f32) {
        let Some(size) = w.checked_mul(h) else {
            return (px.to_vec(), 1.0);
        };
        if size != px.len() || w < 2 || h < 2 {
            return (px.to_vec(), 1.0);
        }
        if !self.has_effect() {
            return (px.to_vec(), 1.0);
        }
        let Some(mapping) = self.mapping(w, h) else {
            return (px.to_vec(), 1.0);
        };
        let zoom = self.zoom(&mapping);
        let by = mapping.room(px);
        let made = rows::made(w, h, |y, row: &mut [[u16; 3]]| {
            for (x, output) in row.iter_mut().enumerate() {
                let green = mapping.source(x as f32, y as f32, zoom, 1);
                if mapping.tca.is_some() {
                    let red = mapping.source(x as f32, y as f32, zoom, 0);
                    let blue = mapping.source(x as f32, y as f32, zoom, 2);
                    let samples = [
                        sample_channel(px, w, h, red.0, red.1, 0),
                        sample_channel(px, w, h, green.0, green.1, 1),
                        sample_channel(px, w, h, blue.0, blue.1, 2),
                    ];
                    *output = std::array::from_fn(|channel| {
                        let point = match channel {
                            0 => red,
                            1 => green,
                            _ => blue,
                        };
                        let gain = by * mapping.vignette_gain(point.0, point.1);
                        (samples[channel] * gain).round().clamp(0.0, 65535.0) as u16
                    });
                } else {
                    let sample = sample_rgb(px, w, h, green.0, green.1);
                    let gain = by * mapping.vignette_gain(green.0, green.1);
                    *output = sample.map(|value| (value * gain).round().clamp(0.0, 65535.0) as u16);
                }
            }
        });
        (made, by)
    }

    /// For the tests: a lens that only darkens its corners, to less than half.
    #[cfg(test)]
    pub(super) fn dark_corners() -> Self {
        Lens {
            name: "Dark".into(),
            crop: 1.0,
            center_x: 0.0,
            center_y: 0.0,
            distortion: None,
            tca: None,
            vignetting: Some(Vignetting {
                crop: 1.0,
                terms: [-0.6, 0.0, 0.0],
            }),
        }
    }

    /// What `straighten` makes lighter in a picture this big, of which only the middle is kept.
    pub fn corners(&self, (w, h): (usize, usize), kept: (usize, usize)) -> Option<Corners> {
        self.vignetting.as_ref()?;
        let mapping = self.mapping(w, h)?;
        Some(Corners {
            zoom: self.zoom(&mapping),
            mapping,
            from: ((w - kept.0.min(w)) / 2, (h - kept.1.min(h)) / 2),
        })
    }

    fn has_effect(&self) -> bool {
        self.distortion.is_some() || self.tca.is_some() || self.vignetting.is_some()
    }

    fn mapping(&self, w: usize, h: usize) -> Option<Mapping> {
        if w < 2 || h < 2 || self.crop <= 0.0 {
            return None;
        }
        let frame_x = (w - 1) as f32 / 2.0;
        let frame_y = (h - 1) as f32 / 2.0;
        let half_short = frame_x.min(frame_y);
        let aspect = frame_x.max(frame_y) / half_short;
        let center_offset = half_short;
        let center_x = frame_x + center_offset * self.center_x;
        let center_y = frame_y + center_offset * self.center_y;
        let distortion_scale = self
            .distortion
            .as_ref()
            .map(|cal| crop_scale(cal.crop, cal.aspect, self.crop, aspect))
            .unwrap_or(1.0);
        let tca_scale = self
            .tca
            .as_ref()
            .map(|cal| crop_scale(cal.crop, cal.aspect, self.crop, aspect))
            .unwrap_or(1.0);
        let vignette_scale = self
            .vignetting
            .as_ref()
            .map_or(1.0, |cal| cal.crop / self.crop);
        if !distortion_scale.is_finite()
            || distortion_scale <= 0.0
            || !tca_scale.is_finite()
            || tca_scale <= 0.0
            || !vignette_scale.is_finite()
            || vignette_scale <= 0.0
        {
            return None;
        }
        Some(Mapping {
            width: w,
            height: h,
            center_x,
            center_y,
            frame_x,
            frame_y,
            half_short,
            distortion_scale,
            tca_scale,
            vignette_scale,
            distortion: self.distortion.clone(),
            tca: self.tca.clone(),
            vignetting: self.vignetting.clone(),
        })
    }

    fn zoom(&self, mapping: &Mapping) -> f32 {
        if mapping.distortion.is_none() && mapping.tca.is_none() {
            return 1.0;
        }
        // (below 1: what a barrel pushed inwards gets its place at the edge back)
        let (mut low, mut high) = (0.5, 1.0);
        while high < 1024.0 && !mapping.fits(high) {
            low = high;
            high *= 2.0;
        }
        if !mapping.fits(high) {
            return high;
        }
        for _ in 0..20 {
            let middle = (low + high) * 0.5;
            if mapping.fits(middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    }
}

impl Mapping {
    /// The most that a dark corner gets lighter.
    const MOST: f32 = 4.0;

    fn source(&self, x: f32, y: f32, zoom: f32, channel: usize) -> (f32, f32) {
        if self.distortion.is_none() && self.tca.is_none() {
            return (x, y);
        }
        let out_x = self.frame_x + (x - self.frame_x) / zoom;
        let out_y = self.frame_y + (y - self.frame_y) / zoom;
        let mut dx = out_x - self.center_x;
        let mut dy = out_y - self.center_y;
        let radius = dx.hypot(dy);
        if radius <= f32::EPSILON {
            return (self.center_x, self.center_y);
        }
        let mut radius_scale = 1.0;
        if let Some(calibration) = &self.distortion {
            let r = radius / self.half_short * self.distortion_scale;
            let r2 = r * r;
            let factor = match calibration.model {
                1 => {
                    let k1 = calibration.terms[0];
                    let d = 1.0 - k1;
                    if d.abs() > 0.000_1 {
                        1.0 + k1 / (d * d * d) * r2
                    } else {
                        1.0
                    }
                }
                2 => 1.0 + calibration.terms[0] * r2 + calibration.terms[1] * r2 * r2,
                3 => {
                    let [a, b, c] = [
                        calibration.terms[0],
                        calibration.terms[1],
                        calibration.terms[2],
                    ];
                    let d = 1.0 - a - b - c;
                    if d.abs() > 0.000_1 {
                        1.0 + c / (d * d) * r + b / (d * d * d) * r2 + a / (d * d * d * d) * r2 * r
                    } else {
                        1.0
                    }
                }
                _ => 1.0,
            };
            if factor.is_finite() && factor > 0.0 {
                radius_scale *= factor;
            }
        }
        dx *= radius_scale;
        dy *= radius_scale;
        if channel != 1
            && let Some(calibration) = &self.tca
        {
            let radius = dx.hypot(dy);
            if radius > f32::EPSILON {
                let r = radius / self.half_short * self.tca_scale;
                let terms = &calibration.terms;
                let factor = match calibration.model {
                    1 => terms[usize::from(channel == 2)],
                    2 if channel == 0 => terms[4] * r * r + terms[2] * r + terms[0],
                    2 => terms[5] * r * r + terms[3] * r + terms[1],
                    _ => 1.0,
                };
                if factor.is_finite() && factor > 0.0 {
                    dx *= factor;
                    dy *= factor;
                }
            }
        }
        (self.center_x + dx, self.center_y + dy)
    }

    fn fits(&self, zoom: f32) -> bool {
        let right = (self.width - 1) as f32;
        let bottom = (self.height - 1) as f32;
        for x in 0..self.width {
            for y in [0.0, bottom] {
                if !self.point_fits(x as f32, y, zoom) {
                    return false;
                }
            }
        }
        for y in 1..self.height.saturating_sub(1) {
            for x in [0.0, right] {
                if !self.point_fits(x, y as f32, zoom) {
                    return false;
                }
            }
        }
        true
    }

    fn point_fits(&self, x: f32, y: f32, zoom: f32) -> bool {
        (0..3).all(|channel| {
            let (sx, sy) = self.source(x, y, zoom, channel);
            sx.is_finite()
                && sy.is_finite()
                && sx >= 0.0
                && sy >= 0.0
                && sx <= (self.width - 1) as f32
                && sy <= (self.height - 1) as f32
        })
    }

    fn vignette_gain(&self, x: f32, y: f32) -> f32 {
        let Some(calibration) = &self.vignetting else {
            return 1.0;
        };
        let half_diagonal = self.frame_x.hypot(self.frame_y);
        if half_diagonal <= 0.0 {
            return 1.0;
        }
        let radius =
            (x - self.center_x).hypot(y - self.center_y) / half_diagonal * self.vignette_scale;
        let radius2 = radius * radius;
        let terms = &calibration.terms;
        let light = 1.0
            + terms[0] * radius2
            + terms[1] * radius2 * radius2
            + terms[2] * radius2 * radius2 * radius2;
        // (past two stops there's only noise, and some measured curves go below nothing at the very corner)
        if light.is_finite() {
            1.0 / light.max(1.0 / Self::MOST)
        } else {
            1.0
        }
    }

    /// How much darker everything has to be for the lightest thing to fit in once the corners are lighter.
    fn room(&self, px: &[[u16; 3]]) -> f32 {
        if self.vignetting.is_none() {
            return 1.0;
        }
        let mut most = vec![0.0f32; self.height];
        rows::each(&mut most, 1, |y, most| {
            for (x, p) in px[y * self.width..][..self.width].iter().enumerate() {
                let light = f32::from(p[0].max(p[1]).max(p[2]));
                most[0] = most[0].max(light * self.vignette_gain(x as f32, y as f32));
            }
        });
        let most = most.into_iter().fold(0.0, f32::max);
        if most > 65535.0 { 65535.0 / most } else { 1.0 }
    }
}

fn crop_scale(
    calibration_crop: f32,
    calibration_aspect: f32,
    camera_crop: f32,
    aspect: f32,
) -> f32 {
    calibration_crop / camera_crop * (calibration_aspect.hypot(1.0) / aspect.hypot(1.0))
}

fn sample_rgb(px: &[[u16; 3]], w: usize, h: usize, x: f32, y: f32) -> [f32; 3] {
    let (x0, wx) = cubic_weights(x);
    let (y0, wy) = cubic_weights(y);
    let mut sum = [0.0; 3];
    for (row, y_weight) in (0..4).zip(wy) {
        let sy = (y0 + row as isize - 1).clamp(0, h as isize - 1) as usize;
        for (column, x_weight) in (0..4).zip(wx) {
            let sx = (x0 + column as isize - 1).clamp(0, w as isize - 1) as usize;
            if let Some(pixel) = px.get(sy * w + sx) {
                for channel in 0..3 {
                    sum[channel] += f32::from(pixel[channel]) * x_weight * y_weight;
                }
            }
        }
    }
    sum
}

fn sample_channel(px: &[[u16; 3]], w: usize, h: usize, x: f32, y: f32, channel: usize) -> f32 {
    let (x0, wx) = cubic_weights(x);
    let (y0, wy) = cubic_weights(y);
    let mut sum = 0.0;
    for (row, y_weight) in (0..4).zip(wy) {
        let sy = (y0 + row as isize - 1).clamp(0, h as isize - 1) as usize;
        for (column, x_weight) in (0..4).zip(wx) {
            let sx = (x0 + column as isize - 1).clamp(0, w as isize - 1) as usize;
            if let Some(pixel) = px.get(sy * w + sx) {
                sum += f32::from(pixel[channel]) * x_weight * y_weight;
            }
        }
    }
    sum
}

fn cubic_weights(position: f32) -> (isize, [f32; 4]) {
    let floor = position.floor();
    let t = position - floor;
    let t2 = t * t;
    let t3 = t2 * t;
    (
        floor as isize,
        [
            -0.5 * t + t2 - 0.5 * t3,
            1.0 - 2.5 * t2 + 1.5 * t3,
            0.5 * t + 2.0 * t2 - 1.5 * t3,
            -0.5 * t2 + 0.5 * t3,
        ],
    )
}

fn same_correction(a: &Lens, b: &Lens) -> bool {
    a.crop == b.crop
        && a.center_x == b.center_x
        && a.center_y == b.center_y
        && a.distortion == b.distortion
        && a.tca == b.tca
        && a.vignetting == b.vignetting
}

fn maker_matches(taken: &str, makers: &[String]) -> bool {
    let wanted = maker_tokens(taken);
    !wanted.is_empty() && makers.iter().any(|maker| maker_tokens(maker) == wanted)
}

fn maker_tokens(maker: &str) -> Vec<String> {
    tokens(maker)
        .into_iter()
        .filter(|token| {
            !matches!(
                token.as_str(),
                "inc"
                    | "incorporated"
                    | "corporation"
                    | "corp"
                    | "co"
                    | "company"
                    | "ltd"
                    | "limited"
                    | "gmbh"
                    | "ag"
                    | "imaging"
            )
        })
        .collect()
}

fn same_camera_model(taken: &str, model: &str, maker: &str, makers: &[String]) -> bool {
    let mut wanted = tokens(taken);
    let mut known = tokens(model);
    let maker_tokens = makers
        .iter()
        .flat_map(|name| maker_tokens(name))
        .chain(maker_tokens(maker))
        .collect::<Vec<_>>();
    wanted.retain(|word| !maker_tokens.contains(word));
    known.retain(|word| !maker_tokens.contains(word));
    !wanted.is_empty() && wanted == known
}

/// 2: the same name. 1: the photo's name says less. 0: it says less, and leaves out something that makes it another lens.
fn lens_name_score(taken: &str, model: &str, makers: &[String]) -> Option<usize> {
    let mut wanted = tokens(taken);
    let mut known = tokens(model);
    let makers = makers
        .iter()
        .flat_map(|maker| tokens(maker))
        .collect::<Vec<_>>();
    wanted.retain(|word| !makers.contains(word) && !matches!(word.as_str(), "f" | "mm"));
    known.retain(|word| !makers.contains(word) && !matches!(word.as_str(), "f" | "mm"));
    if wanted.is_empty() {
        return None;
    }
    // (an entry for both versions)
    if model.contains("I/II") {
        let version = |word: &String| matches!(word.as_str(), "i" | "ii");
        wanted.retain(|word| !version(word));
        known.retain(|word| !version(word));
    }
    let mut wanted_words = Vec::new();
    let mut wanted_numbers = Vec::new();
    let mut known_words = Vec::new();
    let mut known_numbers = Vec::new();
    for token in wanted {
        if is_number(&token) {
            wanted_numbers.push(token);
        } else {
            wanted_words.push(token);
        }
    }
    for token in known {
        if is_number(&token) {
            known_numbers.push(token);
        } else {
            known_words.push(token);
        }
    }
    if !is_multiset_subset(&wanted_words, &known_words)
        || !is_number_subset(&wanted_numbers, &known_numbers)
    {
        return None;
    }
    // Another generation, one with a stabiliser or a motor of its own, or another reach or aperture, that the photo's name doesn't mention: it may not be this one.
    // (a maker's own long number for it, like B070, doesn't matter)
    let more = |known: &[String], wanted: &[String], what: fn(&String) -> bool| {
        known.iter().filter(|t| what(t)).count() > wanted.iter().filter(|t| what(t)).count()
    };
    let generation = |t: &String| {
        matches!(t.as_str(), "ii" | "iii" | "iv" | "vi" | "mark" | "mk")
            || matches!(
                t.as_str(),
                "is" | "vr" | "vc" | "os" | "oss" | "stm" | "macro" | "micro"
            )
    };
    let plain = |t: &String| !(t.len() > 2 && t.starts_with('0') && !t.contains('.'));
    if more(&known_numbers, &wanted_numbers, plain) {
        return None;
    }
    if more(&known_words, &wanted_words, generation) {
        return Some(0);
    }
    let mut wanted_key = wanted_words;
    // (4.0 is 4)
    let short = |number: String| match number.contains('.') {
        true => number.trim_end_matches('0').trim_end_matches('.').into(),
        false => number,
    };
    wanted_key.extend(wanted_numbers.into_iter().map(short));
    let mut known_key = known_words;
    known_key.extend(known_numbers.into_iter().map(short));
    wanted_key.sort();
    known_key.sort();
    Some(1 + usize::from(wanted_key == known_key))
}

fn is_multiset_subset(wanted: &[String], known: &[String]) -> bool {
    let mut used = vec![false; known.len()];
    wanted.iter().all(|word| {
        if let Some(index) = known
            .iter()
            .enumerate()
            .find_map(|(index, value)| (value == word && !used[index]).then_some(index))
        {
            used[index] = true;
            true
        } else {
            false
        }
    })
}

fn is_number_subset(wanted: &[String], known: &[String]) -> bool {
    let mut used = vec![false; known.len()];
    wanted.iter().all(|number| {
        let Ok(number) = number.parse::<f32>() else {
            return false;
        };
        if let Some(index) = known.iter().enumerate().find_map(|(index, value)| {
            let value = value.parse::<f32>().ok()?;
            ((value - number).abs() < 0.000_1 && !used[index]).then_some(index)
        }) {
            used[index] = true;
            true
        } else {
            false
        }
    })
}

fn is_number(token: &str) -> bool {
    token.chars().any(|character| character.is_ascii_digit())
        && token
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
}

fn tokens(value: &str) -> Vec<String> {
    let characters: Vec<char> = value.chars().collect();
    let mut result = Vec::new();
    let mut current = String::new();
    let mut current_kind = 0;
    for (index, character) in characters.iter().copied().enumerate() {
        let decimal = character == '.'
            && index > 0
            && index + 1 < characters.len()
            && characters[index - 1].is_ascii_digit()
            && characters[index + 1].is_ascii_digit();
        let kind = if character.is_ascii_digit() || decimal {
            1
        } else if character.is_alphabetic() {
            2
        } else {
            0
        };
        if kind != 0 {
            if current_kind != 0 && current_kind != kind {
                result.push(std::mem::take(&mut current));
            }
            current.extend(character.to_lowercase());
            current_kind = kind;
        } else if !current.is_empty() {
            result.push(std::mem::take(&mut current));
            current_kind = 0;
        }
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut checksum = !0u32;
    for byte in bytes {
        checksum ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(checksum & 1);
            checksum = (checksum >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !checksum
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const DATA: &[u8] = include_bytes!("../../../data/lenses.ddp");

    fn from_data() -> List {
        let Some(list) = List::read(DATA) else {
            panic!("the packed Lensfun list should be readable");
        };
        list
    }

    fn test_distortion(model: u8, terms: [f32; 5], aspect: f32) -> Lens {
        Lens {
            name: "test".to_owned(),
            crop: 1.0,
            center_x: 0.0,
            center_y: 0.0,
            distortion: Some(Distortion {
                model,
                crop: 1.0,
                aspect,
                terms,
            }),
            tca: None,
            vignetting: None,
        }
    }

    fn test_tca(model: u8, terms: [f32; 6], aspect: f32) -> Lens {
        Lens {
            name: "test".to_owned(),
            crop: 1.0,
            center_x: 0.0,
            center_y: 0.0,
            distortion: None,
            tca: Some(Tca {
                model,
                crop: 1.0,
                aspect,
                terms,
            }),
            vignetting: None,
        }
    }

    fn independent_distortion(
        model: u8,
        terms: [f32; 5],
        dx: f32,
        dy: f32,
        half_short: f32,
    ) -> (f32, f32) {
        let radius = dx.hypot(dy);
        if radius == 0.0 {
            return (0.0, 0.0);
        }
        let r = radius / half_short;
        let r2 = r * r;
        let scale = match model {
            1 => {
                let d = 1.0 - terms[0];
                1.0 + terms[0] / (d * d * d) * r2
            }
            2 => 1.0 + terms[0] * r2 + terms[1] * r2 * r2,
            3 => {
                let [a, b, c] = [terms[0], terms[1], terms[2]];
                let d = 1.0 - a - b - c;
                1.0 + c / (d * d) * r + b / (d * d * d) * r2 + a / (d * d * d * d) * r2 * r
            }
            _ => 1.0,
        };
        (dx * scale, dy * scale)
    }

    fn independent_tca(
        model: u8,
        terms: [f32; 6],
        channel: usize,
        dx: f32,
        dy: f32,
        half_short: f32,
    ) -> (f32, f32) {
        let radius = dx.hypot(dy);
        if radius == 0.0 || channel == 1 {
            return (dx, dy);
        }
        let r = radius / half_short;
        let factor = match (model, channel) {
            (1, 0) => terms[0],
            (1, 2) => terms[1],
            (2, 0) => terms[4] * r * r + terms[2] * r + terms[0],
            (2, 2) => terms[5] * r * r + terms[3] * r + terms[1],
            _ => 1.0,
        };
        (dx * factor, dy * factor)
    }

    fn axis(size: usize) -> Vec<usize> {
        let mut points = vec![4, size / 4, size / 2, size * 3 / 4, size - 5];
        points.sort_unstable();
        points.dedup();
        points
    }

    fn draw_dot(px: &mut [[u16; 3]], w: usize, h: usize, x: f32, y: f32, channel: usize) {
        for iy in (y.floor() as isize - 4).max(0)..=(y.ceil() as isize + 4).min(h as isize - 1) {
            for ix in (x.floor() as isize - 4).max(0)..=(x.ceil() as isize + 4).min(w as isize - 1)
            {
                let dx = ix as f32 - x;
                let dy = iy as f32 - y;
                let value = (50_000.0 * (-(dx * dx + dy * dy) / 1.2).exp()) as u16;
                let index = iy as usize * w + ix as usize;
                px[index][channel] = px[index][channel].max(value);
            }
        }
    }

    fn centroid(
        px: &[[u16; 3]],
        w: usize,
        h: usize,
        x: usize,
        y: usize,
        channel: usize,
    ) -> (f32, f32) {
        let mut sum = 0.0f64;
        let mut sum_x = 0.0f64;
        let mut sum_y = 0.0f64;
        for iy in y.saturating_sub(3)..=(y + 3).min(h - 1) {
            for ix in x.saturating_sub(3)..=(x + 3).min(w - 1) {
                let value = f64::from(px[iy * w + ix][channel]);
                sum += value;
                sum_x += value * ix as f64;
                sum_y += value * iy as f64;
            }
        }
        if sum == 0.0 {
            return (f32::INFINITY, f32::INFINITY);
        }
        ((sum_x / sum) as f32, (sum_y / sum) as f32)
    }

    fn grid_round_trip(lens: &Lens, kind: u8, channel: Option<usize>, w: usize, h: usize) {
        let center_x = (w - 1) as f32 / 2.0;
        let center_y = (h - 1) as f32 / 2.0;
        let half_short = center_x.min(center_y);
        let mut source = vec![[0u16; 3]; w * h];
        let xs = axis(w);
        let ys = axis(h);
        for y in &ys {
            for x in &xs {
                let dx = *x as f32 - center_x;
                let dy = *y as f32 - center_y;
                let (mut sx, mut sy) = independent_distortion(
                    lens.distortion.as_ref().map_or(0, |model| model.model),
                    lens.distortion
                        .as_ref()
                        .map_or([0.0; 5], |model| model.terms),
                    dx,
                    dy,
                    half_short,
                );
                if let (Some(tca), Some(channel)) = (&lens.tca, channel) {
                    (sx, sy) = independent_tca(tca.model, tca.terms, channel, sx, sy, half_short);
                }
                let output_channel = channel.unwrap_or(1);
                draw_dot(
                    &mut source,
                    w,
                    h,
                    center_x + sx,
                    center_y + sy,
                    output_channel,
                );
            }
        }
        let (corrected, _) = lens.straighten(w, h, &source);
        let zoom = lens.zoom(&lens.mapping(w, h).unwrap());
        for y in &ys {
            for x in &xs {
                let at_x = center_x + (*x as f32 - center_x) * zoom;
                let at_y = center_y + (*y as f32 - center_y) * zoom;
                let (near_x, near_y) = (at_x.round() as usize, at_y.round() as usize);
                let (cx, cy) = centroid(&corrected, w, h, near_x, near_y, channel.unwrap_or(1));
                let distance = (cx - at_x).hypot(cy - at_y);
                assert!(
                    distance <= 0.3,
                    "model {}, frame {w}x{h}, channel {channel:?}, dot ({x},{y}) moved to ({cx:.3},{cy:.3}), distance {distance:.3}",
                    kind
                );
            }
        }
    }

    #[test]
    fn the_packed_list_is_readable_and_names_are_recognized() {
        let list = from_data();
        assert!(list.cameras.len() > 1000);
        assert!(list.lenses.len() > 1500);
        assert!(list.mounts.len() > 40);

        let cases = [
            (
                "Mamiya",
                "Mamiya 645",
                "Schneider 28mm Digitar f/2.8",
                28.0,
                2.8,
                "Schneider 28mm Digitar f/2.8",
            ),
            (
                "Mamiya",
                "Mamiya 645",
                "Mamiya 35mm f/3.5",
                35.0,
                3.5,
                "Mamiya 35mm f/3.5",
            ),
            (
                "Contax",
                "35mm film: full frame",
                "Zeiss 21mm f/2.8 Distagon",
                21.0,
                2.8,
                "Zeiss 21mm f/2.8 Distagon",
            ),
            (
                "Canon",
                "Canon EOS M",
                "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
                18.0,
                3.5,
                "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
            ),
            (
                "Fujifilm",
                "X-Pro1",
                "XF18-55mmF2.8-4 R LM OIS",
                18.0,
                2.8,
                "XF18-55mmF2.8-4 R LM OIS",
            ),
            (
                "Leica Camera AG",
                "Leica SL (Typ 601)",
                "Summicron-TL 1:2/23 Asph.",
                23.0,
                2.0,
                "Summicron-TL 1:2/23 Asph.",
            ),
            (
                "Nikon Corporation",
                "Nikon 1 S1",
                "1 Nikkor VR 10-30mm f/3.5-5.6",
                10.0,
                3.5,
                "1 Nikkor VR 10-30mm f/3.5-5.6",
            ),
            (
                "Nikon Corporation",
                "Nikon Z 5",
                "Viltrox AF 85mm f/1.8 Z",
                85.0,
                1.8,
                "Viltrox AF 85mm f/1.8 Z",
            ),
            (
                "Leica",
                "Digilux 3",
                "Olympus M.Zuiko Digital ED 12mm f/2.0",
                12.0,
                2.0,
                "Olympus M.Zuiko Digital ED 12mm f/2.0",
            ),
            (
                "Leica",
                "Digilux 3",
                "Lumix G 14mm f/2.5 Asph.",
                14.0,
                2.5,
                "Lumix G 14mm f/2.5 Asph.",
            ),
            (
                "Pentax",
                "Pentax Q",
                "01 Standard Prime 8.5mm f/1.9 AL [IF]",
                8.5,
                1.9,
                "01 Standard Prime 8.5mm f/1.9 AL [IF]",
            ),
            (
                "Samsung",
                "EK-GN120",
                "Samsung NX 20-50mm f/3.5-5.6 ED",
                20.0,
                3.5,
                "Samsung NX 20-50mm f/3.5-5.6 ED",
            ),
            (
                "Leica",
                "Digilux 3",
                "Samyang 7.5mm f/3.5 UMC Fish-eye MFT",
                7.5,
                3.5,
                "Samyang 7.5mm f/3.5 UMC Fish-eye MFT",
            ),
            (
                "Leica",
                "Digilux 3",
                "E 30mm f/2.8",
                30.0,
                2.8,
                "E 30mm f/2.8",
            ),
            ("Sony", "NEX-3", "E 16mm f/2.8", 16.0, 2.8, "E 16mm f/2.8"),
            (
                "Canon",
                "Canon EOS R7",
                "Tamron 17-70mm F2.8 B070 Z/RF/X/E",
                17.0,
                2.8,
                "Tamron 17-70mm F2.8 B070 Z/RF/X/E",
            ),
            ("Sony", "NEX-3", "E 20mm f/2", 20.0, 2.0, "E 20mm f/2"),
            (
                "Fujifilm",
                "X-Pro1",
                "Touit 1.8/32",
                32.0,
                1.8,
                "Touit 1.8/32",
            ),
            (
                "Apple",
                "iPhone XS",
                "iPhone XS back camera 4.25mm f/1.8 & compatibles",
                4.25,
                1.8,
                "iPhone XS back camera 4.25mm f/1.8 & compatibles",
            ),
            (
                "KMZ",
                "Zenit 122",
                "Pentacon 50mm f/1.8 auto multi coating",
                50.0,
                1.8,
                "Pentacon 50mm f/1.8 auto multi coating",
            ),
            (
                "KMZ",
                "Zenit 122K",
                "Cosina Cosinon-S 50mm 1:2",
                50.0,
                2.0,
                "Cosina Cosinon-S 50mm 1:2",
            ),
            (
                "KMZ",
                "Zenit 122K",
                "Mitakon wide MC f=24mm 1:2.8",
                24.0,
                2.8,
                "Mitakon wide MC f=24mm 1:2.8",
            ),
            (
                "Canon",
                "Canon EOS 5DS",
                "Zenitar MC 16mm f/2.8",
                16.0,
                2.8,
                "Zenitar MC 16mm f/2.8",
            ),
            (
                "KMZ",
                "Zenit 122",
                "Fotasy M3517 35mm f/1.7",
                35.0,
                1.7,
                "Fotasy M3517 35mm f/1.7",
            ),
            (
                "Leica",
                "Digilux 3",
                "Nokton 25mm f/0.95 II",
                25.0,
                0.95,
                "Nokton 25mm f/0.95 II",
            ),
        ];
        for (maker, model, lens_name, focal, aperture, expected) in cases {
            let photo = Taken {
                maker,
                model,
                lens: lens_name,
                focal,
                aperture,
            };
            let found = list.find(&photo);
            assert_eq!(
                found.as_ref().map(|lens| lens.name.as_str()),
                Some(expected),
                "{maker} {model}: {lens_name}"
            );
        }
        let upper = Taken {
            maker: "CANON",
            model: "CANON EOS M",
            lens: "CANON EF-M 18-55MM F/3.5-5.6 IS STM",
            focal: 24.0,
            aperture: 4.0,
        };
        assert!(list.find(&upper).is_some());

        let alternate_names = [
            Taken {
                maker: "Canon",
                model: "Canon EOS 5DS",
                lens: "EF24-105mm f/4L IS USM",
                focal: 50.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Sony",
                model: "NEX-3",
                lens: "FE 28-70mm F3.5-5.6 OSS",
                focal: 35.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Leica",
                model: "Digilux 3",
                lens: "LUMIX G 20/F1.7 II",
                focal: 20.0,
                aperture: 1.7,
            },
        ];
        assert_eq!(
            list.find(&alternate_names[0])
                .as_ref()
                .map(|lens| lens.name.as_str()),
            Some("Canon EF 24-105mm f/4L IS USM")
        );
        assert_eq!(
            list.find(&alternate_names[1])
                .as_ref()
                .map(|lens| lens.name.as_str()),
            Some("FE 28-70mm f/3.5-5.6 OSS")
        );
        assert_eq!(
            list.find(&alternate_names[2])
                .as_ref()
                .map(|lens| lens.name.as_str()),
            Some("Lumix G 20mm f/1.7 II Asph.")
        );
        assert!(
            lens_name_score(
                "24.0-70.0 mm f/2.8",
                "Canon EF 24-70mm f/2.8L USM",
                &["Canon".to_owned()]
            )
            .is_some()
        );
    }

    /// A name that says less than the list's doesn't say which of two generations it was.
    #[test]
    fn a_newer_generation_is_another_lens() {
        let canon = ["Canon".to_owned()];
        let like = |a: &str, b: &str| lens_name_score(a, b, &canon).is_some_and(|s| s > 0);
        for newer in ["II", "III", "Mark II", "G2"] {
            let known = format!("Canon EF 70-200mm f/2.8L IS USM {newer}");
            assert!(!like("EF70-200mm f/2.8L IS USM", &known), "{newer}");
            assert!(like(&known, &known), "{newer}");
        }
        assert!(!like("EF 50mm", "Canon EF 50mm f/1.8"));
        assert!(!like(
            "EF70-200mm f/2.8L USM",
            "Canon EF 70-200mm f/2.8L IS USM"
        ));
        assert!(!like(
            "EF-S 18-55mm f/3.5-5.6 IS",
            "Canon EF-S 18-55mm f/3.5-5.6 IS STM"
        ));
        assert!(!like("EF 70mm f/2.8", "Canon EF 70-200mm f/2.8"));
        // (a maker's own number for it says nothing about which one it is)
        assert!(like("17-70mm F2.8", "17-70mm F2.8 B070"));
    }

    /// The list has some lenses twice, measured on a small and on a large sensor.
    #[test]
    fn a_lens_that_is_listed_twice_is_one_lens() {
        let list = from_data();
        for (maker, model, lens, focal) in [
            (
                "NIKON CORPORATION",
                "NIKON D600",
                "AF-S Nikkor 50mm f/1.8G",
                50.0,
            ),
            (
                "NIKON CORPORATION",
                "NIKON D600",
                "AF-S Nikkor 50mm f/1.4G",
                50.0,
            ),
            (
                "NIKON CORPORATION",
                "NIKON D500",
                "AF-S Nikkor 200-500mm f/5.6E ED VR",
                200.0,
            ),
            ("Canon", "Canon EOS 80D", "24-70mm f/2.8 IF EX DG HSM", 24.0),
        ] {
            let photo = Taken {
                maker,
                model,
                lens,
                focal,
                aperture: 4.0,
            };
            assert!(list.find(&photo).is_some(), "{lens} on {model}");
        }
    }

    fn taken<'a>(maker: &'a str, model: &'a str, lens: &'a str, focal: f32) -> Taken<'a> {
        Taken {
            maker,
            model,
            lens,
            focal,
            aperture: 4.0,
        }
    }

    #[test]
    fn which_lens_it_is_from_the_real_list() {
        let list = from_data();
        let nikon = "NIKON CORPORATION";
        for (photo, want) in [
            // (two names that say the same in other digits)
            (
                taken(nikon, "NIKON D600", "AF-S Nikkor 50.0mm f/1.80G", 50.0),
                true,
            ),
            // (both versions in one entry)
            (
                taken("SONY", "ILCE-6000", "E PZ 16-50mm F3.5-5.6 OSS", 16.0),
                true,
            ),
            (
                taken("SONY", "ILCE-6700", "E PZ 16-50mm F3.5-5.6 OSS II", 16.0),
                true,
            ),
            // (measured on a sensor of the same kind, whose size is given a little differently)
            (
                taken("Canon", "Canon EOS 10D", "EF 100mm f/2.8 Macro USM", 100.0),
                true,
            ),
            // (there are four of these, and only one without a stabiliser)
            (
                taken(nikon, "NIKON D7000", "18.0-55.0 mm f/3.5-5.6", 18.0),
                false,
            ),
            // (built in, with its close-up settings as lenses of their own)
            (taken("SONY", "DSC-F828", "", 20.0), true),
        ] {
            let got = list.find(&photo);
            assert_eq!(got.is_some(), want, "{photo:?}: {got:?}");
        }
    }

    #[test]
    fn without_an_aperture_only_the_corners_stay() {
        let list = from_data();
        let mut photo = taken(
            "NIKON CORPORATION",
            "NIKON D600",
            "AF-S Nikkor 50mm f/1.8G",
            50.0,
        );
        let all = list.find(&photo).unwrap();
        assert!(all.vignetting.is_some() && all.distortion.is_some());
        for no in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            photo.aperture = no;
            let got = list.find(&photo).unwrap();
            assert!(got.vignetting.is_none());
            assert_eq!(got.distortion, all.distortion);
        }
    }

    #[test]
    fn lighter_corners_keep_their_colour() {
        let (w, h) = (90, 60);
        let mut lens = test_distortion(1, [0.0; 5], 1.5);
        lens.distortion = None;
        lens.vignetting = Some(Vignetting {
            crop: 1.0,
            terms: [-0.5, 0.0, 0.0],
        });
        let sky = [30_000u16, 52_000, 20_000];
        let (got, by) = lens.straighten(w, h, &vec![sky; w * h]);
        assert!((by - 65_535.0 / 104_000.0).abs() < 0.01, "{by}");
        for p in &got {
            let share = f32::from(p[0]) / f32::from(p[1]);
            assert!((share - 30.0 / 52.0).abs() < 0.001, "{p:?}");
        }
        // (the middle is as much darker as is said)
        let middle = f32::from(got[h / 2 * w + w / 2][1]);
        assert!((middle / (52_000.0 * by) - 1.0).abs() < 0.01);
        // (with room enough, nothing gets darker)
        let (got, by) = lens.straighten(w, h, &vec![[9000u16, 15_000, 6000]; w * h]);
        assert_eq!(by, 1.0);
        assert!(got[0][1] > 28_000);
    }

    #[test]
    fn the_darkest_corners_have_no_edge() {
        let mut lens = test_distortion(1, [0.0; 5], 1.5);
        lens.distortion = None;
        lens.vignetting = Some(Vignetting {
            crop: 1.0,
            terms: [-1.4, 0.0, 0.0],
        });
        let map = lens.mapping(600, 400).unwrap();
        let mut last = 0.0;
        for i in 0..=300 {
            let gain = map.vignette_gain(299.5 + i as f32, 199.5 + i as f32 * 2.0 / 3.0);
            assert!(gain >= last && gain <= 4.0, "{i}: {last} {gain}");
            last = gain;
        }
    }

    #[test]
    fn a_barrel_keeps_its_edges() {
        let lens = test_distortion(1, [-0.04, 0.0, 0.0, 0.0, 0.0], 1.5);
        let map = lens.mapping(600, 400).unwrap();
        let zoom = lens.zoom(&map);
        assert!(zoom < 0.99, "{zoom}");
        assert!(map.fits(zoom) && !map.fits(zoom - 0.005), "{zoom}");
    }

    /// Nobody measured what's further out than the sensor it was measured on.
    #[test]
    fn a_smaller_sensor_says_nothing_about_the_corners_of_a_larger_one() {
        let one = |crop: f32, k: f32| Calibration {
            crop,
            aspect: 1.5,
            distortion: vec![DistortionSample {
                model: 1,
                focal: 50.0,
                terms: [k, 0.0, 0.0, 0.0, 0.0],
            }],
            tca: Vec::new(),
            vignetting: Vec::new(),
        };
        let found = |sets: &[Calibration], crop: f32| {
            best_calibration(sets, crop, |c| !c.distortion.is_empty()).map(|c| c.crop)
        };
        assert_eq!(found(&[one(1.6, 0.01)], 1.0), None);
        assert_eq!(found(&[one(1.0, 0.01)], 1.6), Some(1.0));
        assert_eq!(found(&[one(1.0, 0.01), one(1.52, 0.02)], 1.6), Some(1.52));
        assert_eq!(found(&[one(1.6, 0.01)], 1.59), Some(1.6));
    }

    /// Measured on a small sensor, and the list says so: taken for full frame, they'd be far off.
    #[test]
    fn the_list_knows_what_each_was_measured_on() {
        let list = from_data();
        let crops = |name: &str| -> Vec<(f32, f32)> {
            let named = list.lenses.iter().filter(|l| l.models[0].contains(name));
            named
                .flat_map(|l| l.calibrations.iter().map(|c| (c.crop, c.aspect)))
                .collect()
        };
        assert_eq!(crops("Canon G7 X & compatibles"), [(2.72, 1.5)]);
        let small = crops("Lumix G 20mm f/1.7 II");
        assert!(!small.is_empty() && small.iter().all(|c| c.0 > 1.9 && c.1 < 1.34));
        let all = list.lenses.iter().flat_map(|l| &l.calibrations);
        let (small, all) = all.fold((0, 0), |n, c| (n.0 + usize::from(c.crop > 1.3), n.1 + 1));
        assert!(small * 3 > all && small < all, "{small} of {all}");
    }

    /// A camera whose lens can't come off: whatever the photo calls it, or nothing at all.
    #[test]
    fn a_built_in_lens_needs_no_name() {
        let list = from_data();
        for (maker, model, lens, focal) in [
            ("Canon", "Canon PowerShot G7 X", "", 8.8),
            ("Canon", "Canon PowerShot G7 X Mark II", "8.8-36.8 mm", 20.0),
            ("Sony", "DSC-RX100M3", "24-70mm F1.8-2.8", 8.8),
            ("FUJIFILM", "X100S", "----", 23.0),
        ] {
            let photo = Taken {
                maker,
                model,
                lens,
                focal,
                aperture: 4.0,
            };
            assert!(list.find(&photo).is_some(), "{model}");
        }
        let (maker, model, lens) = ("Canon", "Canon PowerShot G7 X", "");
        let photo = Taken {
            maker,
            model,
            lens,
            focal: 100.0,
            aperture: 4.0,
        };
        assert!(list.find(&photo).is_none(), "it can't do that");
    }

    #[test]
    fn bad_camera_name_mount_generation_and_focal_are_rejected() {
        let list = from_data();
        let wrong = [
            Taken {
                maker: "Unknown",
                model: "Unknown 1",
                lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "EOS R7",
                lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Nikon",
                model: "Canon EOS M",
                lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "----",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM Mark II",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "Canon EF-M 18-50mm f/3.5-5.6 IS STM",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "Canon EF-M 18-55mm f/4-5.6 IS STM",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
                focal: 56.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "XF18-55mmF2.8-4 R LM OIS",
                focal: 24.0,
                aperture: 4.0,
            },
            Taken {
                maker: "Leica",
                model: "Digilux 3",
                lens: "Nokton 25mm f/0.95 III",
                focal: 25.0,
                aperture: 0.95,
            },
            Taken {
                maker: "Leica",
                model: "Digilux 3",
                lens: "7Artisans 60mm f/2.8 III APS-C",
                focal: 60.0,
                aperture: 2.8,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS 5DS",
                lens: "Viltrox AF 85mm f/1.8 Z",
                focal: 85.0,
                aperture: 1.8,
            },
            Taken {
                maker: "Canon",
                model: "Canon EOS M",
                lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
                focal: f32::INFINITY,
                aperture: 4.0,
            },
        ];
        assert_eq!(wrong.len(), 14);
        for photo in wrong {
            assert!(list.find(&photo).is_none(), "{photo:?}");
        }

        let mut ambiguous = list.clone();
        let Some(mut duplicate) = ambiguous
            .lenses
            .iter()
            .find(|entry| {
                entry
                    .models
                    .iter()
                    .any(|model| model == "Canon EF-M 18-55mm f/3.5-5.6 IS STM")
            })
            .cloned()
        else {
            panic!("the Canon lens should exist in the packed database");
        };
        let mut changed = false;
        for sample in duplicate
            .calibrations
            .iter_mut()
            .flat_map(|calibration| calibration.distortion.iter_mut())
            .filter(|sample| sample.model > 0)
        {
            sample.terms[0] += 0.02;
            changed = true;
        }
        assert!(
            changed,
            "the Canon lens should have a supported distortion model"
        );
        ambiguous.lenses.push(duplicate);
        let photo = Taken {
            maker: "Canon",
            model: "Canon EOS M",
            lens: "Canon EF-M 18-55mm f/3.5-5.6 IS STM",
            focal: 24.0,
            aperture: 4.0,
        };
        assert!(ambiguous.find(&photo).is_none());
    }

    #[test]
    fn each_distortion_and_tca_model_restores_a_dot_grid_in_both_orientations() {
        let aspect = 4.0 / 3.0;
        let distortion_cases = [
            (1, [-0.018, 0.0, 0.0, 0.0, 0.0]),
            (2, [-0.014, 0.002, 0.0, 0.0, 0.0]),
            (3, [0.001, -0.008, 0.002, 0.0, 0.0]),
        ];
        for (model, terms) in distortion_cases {
            for (w, h) in [(241, 181), (181, 241)] {
                grid_round_trip(&test_distortion(model, terms, aspect), model, None, w, h);
            }
        }
        let tca_cases = [
            (1, [0.994, 0.991, 0.0, 0.0, 0.0, 0.0]),
            (2, [0.994, 0.993, 0.000_1, 0.000_2, -0.000_1, -0.000_2]),
        ];
        for (model, terms) in tca_cases {
            for (w, h) in [(241, 181), (181, 241)] {
                let lens = test_tca(model, terms, aspect);
                grid_round_trip(&lens, model, Some(0), w, h);
                grid_round_trip(&lens, model, Some(2), w, h);
            }
        }
    }

    #[test]
    fn dark_corners_are_lifted_evenly() {
        let w = 128;
        let h = 96;
        let calibration = Vignetting {
            crop: 1.0,
            terms: [-0.22, 0.08, -0.015],
        };
        let lens = Lens {
            name: "test".to_owned(),
            crop: 1.0,
            center_x: 0.0,
            center_y: 0.0,
            distortion: None,
            tca: None,
            vignetting: Some(calibration.clone()),
        };
        let half_diagonal =
            (((w - 1) as f32 / 2.0).powi(2) + ((h - 1) as f32 / 2.0).powi(2)).sqrt();
        let source: Vec<_> = (0..w * h)
            .map(|index| {
                let x = (index % w) as f32 - (w - 1) as f32 / 2.0;
                let y = (index / w) as f32 - (h - 1) as f32 / 2.0;
                let radius = x.hypot(y) / half_diagonal;
                let r2 = radius * radius;
                let falloff = 1.0
                    + calibration.terms[0] * r2
                    + calibration.terms[1] * r2 * r2
                    + calibration.terms[2] * r2 * r2 * r2;
                let value = (30_000.0 * falloff) as u16;
                [value; 3]
            })
            .collect();
        let (corrected, _) = lens.straighten(w, h, &source);
        let (min, max) = corrected
            .iter()
            .fold((u16::MAX, u16::MIN), |(min, max), pixel| {
                (min.min(pixel[0]), max.max(pixel[0]))
            });
        assert!(
            f32::from(max - min) / f32::from(max) < 0.01,
            "corrected grey field varied from {min} to {max}"
        );
    }

    #[test]
    fn an_ineffective_lens_is_an_exact_copy() {
        let lens = Lens {
            name: "uncalibrated".to_owned(),
            crop: 1.0,
            center_x: 0.0,
            center_y: 0.0,
            distortion: None,
            tca: None,
            vignetting: None,
        };
        let pixels: Vec<_> = (0..91).map(|i| [i * 701, i * 313, i * 19]).collect();
        assert_eq!(lens.straighten(13, 7, &pixels), (pixels, 1.0));
        assert_eq!(lens.point(13, 7, 3.25, 4.75), (3.25, 4.75));
    }

    #[test]
    fn distortion_does_not_leave_empty_or_repeated_edges() {
        for k1 in [-0.08, 0.08] {
            let w = 181;
            let h = 121;
            let lens = test_distortion(1, [k1, 0.0, 0.0, 0.0, 0.0], 1.5);
            let source: Vec<_> = (0..w * h)
                .map(|i| {
                    let x = i % w;
                    let y = i / w;
                    [12_000 + x as u16 * 30, 8_000 + y as u16 * 40, 20_000]
                })
                .collect();
            let (corrected, _) = lens.straighten(w, h, &source);
            for x in 0..w {
                assert!(corrected[x][0] > 0 && corrected[(h - 1) * w + x][0] > 0);
            }
            for y in 0..h {
                assert!(corrected[y * w][1] > 0 && corrected[y * w + w - 1][1] > 0);
            }
            assert_ne!(corrected[0], corrected[w - 1]);
            assert_ne!(corrected[0], corrected[(h - 1) * w]);
        }
    }

    #[test]
    fn crop_factor_rescaling_preserves_physical_correction() {
        let aspect = 1.5;
        let coefficients = [-0.04, 0.0, 0.0, 0.0, 0.0];
        let mut full_frame = test_distortion(1, coefficients, aspect);
        if let Some(calibration) = full_frame.distortion.as_mut() {
            calibration.crop = 1.5;
        }
        let mut apsc = full_frame.clone();
        full_frame.crop = 1.0;
        apsc.crop = 1.5;
        let (w, h) = (601, 401);
        let cx = (w - 1) as f32 / 2.0;
        let cy = (h - 1) as f32 / 2.0;
        let full_point = full_frame.point(w, h, cx + 40.0, cy);
        let apsc_point = apsc.point(w, h, cx + 60.0, cy);
        // (each fills its own frame)
        let zoom = |lens: &Lens| lens.zoom(&lens.mapping(w, h).unwrap());
        let full_ratio = (full_point.0 - cx) / 40.0 * zoom(&full_frame);
        let apsc_ratio = (apsc_point.0 - cx) / 60.0 * zoom(&apsc);
        assert!(
            (full_ratio - apsc_ratio).abs() < 0.001,
            "full-frame ratio {full_ratio}, APS-C ratio {apsc_ratio}"
        );
    }

    #[test]
    fn interpolation_is_exact_at_samples_and_between_them() {
        let samples = [
            DistortionSample {
                model: 1,
                focal: 24.0,
                terms: [-0.02, 0.04, 0.0, 0.0, 0.0],
            },
            DistortionSample {
                model: 1,
                focal: 70.0,
                terms: [0.06, -0.08, 0.0, 0.0, 0.0],
            },
        ];
        assert_eq!(
            interpolate_distortion(&samples, 24.0).map(|value| value.1),
            Some(samples[0].terms)
        );
        assert_eq!(
            interpolate_distortion(&samples, 70.0).map(|value| value.1),
            Some(samples[1].terms)
        );
        let Some((_, middle)) = interpolate_distortion(&samples, 47.0) else {
            panic!("intermediate focal length should be interpolated");
        };
        assert!((middle[0] - 0.02).abs() < 0.000_001);
        assert!((middle[1] + 0.02).abs() < 0.000_001);
        assert_eq!(
            interpolate_distortion(&samples, 100.0).map(|value| value.1),
            Some(samples[1].terms)
        );
    }

    #[test]
    fn vignetting_interpolation_keeps_focal_and_aperture_samples_exact() {
        let samples = [
            VignetteSample {
                model: 1,
                focal: 24.0,
                aperture: 2.8,
                distance: 1000.0,
                terms: [-0.2, 0.03, -0.004],
            },
            VignetteSample {
                model: 1,
                focal: 24.0,
                aperture: 5.6,
                distance: 1000.0,
                terms: [-0.1, 0.02, -0.003],
            },
            VignetteSample {
                model: 1,
                focal: 70.0,
                aperture: 2.8,
                distance: 1000.0,
                terms: [-0.4, 0.06, -0.008],
            },
            VignetteSample {
                model: 1,
                focal: 70.0,
                aperture: 5.6,
                distance: 1000.0,
                terms: [-0.3, 0.05, -0.007],
            },
        ];
        for sample in &samples {
            assert_eq!(
                interpolate_vignetting(&samples, sample.focal, sample.aperture, 24.0, 70.0),
                Some(sample.terms)
            );
        }
        let middle = interpolate_vignetting(&samples, 47.0, 4.2, 24.0, 70.0);
        assert!(middle.is_some_and(|terms| terms.iter().all(|term| term.is_finite())));
        assert_eq!(
            interpolate_vignetting(&samples, 100.0, 8.0, 24.0, 70.0),
            Some(samples[3].terms)
        );
    }

    #[test]
    fn every_truncation_and_two_thousand_mutations_are_safe() {
        let mut valid = HEADER.to_vec();
        valid.extend_from_slice(MAGIC);
        let payload = [0u8; 8];
        valid.extend_from_slice(&crc32(&payload).to_le_bytes());
        valid.extend_from_slice(&payload);
        assert!(List::read(&valid).is_some());
        assert!(List::read(&[]).is_none());
        for length in 0..valid.len() {
            assert!(List::read(&valid[..length]).is_none(), "cutoff {length}");
        }
        let mut seed = 0xA5C3_19D7u32;
        for _ in 0..2000 {
            let mut damaged = valid.clone();
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let index = seed as usize % damaged.len();
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            damaged[index] ^= (seed >> 24) as u8 | 1;
            let read = std::panic::catch_unwind(|| List::read(&damaged));
            let Ok(result) = read else {
                panic!("mutation {index} panicked");
            };
            assert!(result.is_none(), "mutation {index} was accepted");
        }
    }

    #[test]
    fn a_24_megapixel_frame_is_straightened() {
        let w = 6000;
        let h = 4000;
        let mut lens = test_distortion(1, [-0.01, 0.0, 0.0, 0.0, 0.0], 1.5);
        lens.tca = Some(Tca {
            model: 1,
            crop: 1.0,
            aspect: 1.5,
            terms: [1.0002, 0.9998, 0.0, 0.0, 0.0, 0.0],
        });
        lens.vignetting = Some(Vignetting {
            crop: 1.0,
            terms: [-0.2, 0.04, -0.005],
        });
        let source = vec![[24_000u16, 31_000, 17_000]; w * h];
        let start = Instant::now();
        let (corrected, _) = lens.straighten(w, h, &source);
        let elapsed = start.elapsed();
        assert_eq!(corrected.len(), source.len());
        eprintln!("24 MP straighten: {elapsed:?}");
    }
}

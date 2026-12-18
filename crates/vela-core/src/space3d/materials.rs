//! Frozen light and material descriptors. Ambient illumination is additive.
//! Direct illumination combines the oriented face normal, lamp distance
//! and the half-vector from the viewer for specular highlights.

use super::faces::{length, unit_normal};
use super::*;
use crate::render::{add, dot, mul, sub};

const ZERO: V3 = [0.; 3];
const COLOR_ERROR: &str = "Lights and materials require #rgb or #rrggbb colors";

#[derive(Debug, Clone, Copy)]
pub(crate) enum ShadowLight {
    Point(V3),
    Direction(V3),
}

#[derive(Default)]
pub(super) struct Lighting {
    pub simple: Vec<(V3, f64)>,
    pub rigs: Vec<Rig>,
}

impl Lighting {
    pub(super) fn shadows(&self, at: usize) -> Result<Vec<Vec<ShadowLight>>> {
        let no_lights = || invalid(at, "Shadows require a directional or point light");
        if !self.rigs.is_empty() {
            return self
                .rigs
                .iter()
                .enumerate()
                .map(|(i, rig)| {
                    if rig.lamps.is_empty() {
                        let mut e = no_lights();
                        e.frame = Some(i);
                        return Err(e);
                    }
                    Ok(rig
                        .lamps
                        .iter()
                        .filter(|lamp| lamp.color != ZERO)
                        .map(|lamp| {
                            if lamp.point {
                                ShadowLight::Point(lamp.vector)
                            } else {
                                ShadowLight::Direction(lamp.raw)
                            }
                        })
                        .collect())
                })
                .collect();
        }
        if self.simple.is_empty() {
            let mut e = no_lights();
            e.frame = Some(0);
            return Err(e);
        }
        Ok(self
            .simple
            .iter()
            .map(|&(direction, ambient)| {
                if ambient < 1. {
                    vec![ShadowLight::Direction(direction)]
                } else {
                    vec![]
                }
            })
            .collect())
    }
}

pub(super) fn fields(
    value: &Value,
    allowed: &[&str],
    name: &str,
    at: usize,
) -> Result<IndexMap<String, Value>> {
    let Value::Object(obj) = value else {
        return Err(invalid(at, format!("{name} must be an object")));
    };
    let obj = obj.borrow();
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(
                at,
                format!("{name} does not support attribute {key}"),
            ));
        }
    }
    Ok(obj.clone())
}

pub(super) fn rgb(text: &str, at: usize, message: &str) -> Result<V3> {
    let bytes = text.as_bytes();
    if !matches!(bytes.len(), 4 | 7) || bytes[0] != b'#' {
        return Err(invalid(at, message));
    }
    let digit = |i: usize| {
        (bytes[i] as char)
            .to_digit(16)
            .map(f64::from)
            .ok_or_else(|| invalid(at, message))
    };
    let mut channels = [0.; 3];
    for (i, x) in channels.iter_mut().enumerate() {
        *x = if bytes.len() == 4 {
            17. * digit(i + 1)?
        } else {
            16. * digit(2 * i + 1)? + digit(2 * i + 2)?
        };
    }
    Ok(channels)
}

fn color_bytes(value: &Value, at: usize) -> Result<V3> {
    rgb(value.as_str().unwrap_or_default(), at, COLOR_ERROR)
}

pub(super) fn hex_color(color: V3) -> String {
    let [r, g, b] = color.map(|x| x.round_ties_even() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub(super) fn opaque(fill: &str, at: usize) -> Result<()> {
    if fill.eq_ignore_ascii_case("transparent")
        || fill.starts_with("rgba(")
        || fill.starts_with("hsla(")
        || (fill.starts_with('#') && matches!(fill.chars().count(), 5 | 9))
    {
        return Err(invalid(at, "Occluding faces require an opaque fill"));
    }
    Ok(())
}

pub(super) struct Material {
    pub fill: String,
    pub base: V3,
    pub specular: V3,
    pub emissive: V3,
    pub shininess: f64,
}

impl Material {
    pub fn new(fill: &str) -> Self {
        Self {
            fill: fill.into(),
            base: ZERO,
            specular: ZERO,
            emissive: ZERO,
            shininess: 32.,
        }
    }
    pub fn from(value: &Value, fallback: &str, at: usize) -> Result<Self> {
        let mut m = Self::new(fallback);
        if let Value::Str(text) = value {
            color_bytes(value, at)?;
            m.fill = text.clone();
        } else {
            let fields = fields(
                value,
                &["fill", "specular", "shininess", "emissive"],
                "Material",
                at,
            )?;
            for (k, v) in fields {
                match k.as_str() {
                    "shininess" => {
                        m.shininess = scalar(&v, at)?;
                        if m.shininess <= 0. {
                            return Err(invalid(at, "shininess must be positive"));
                        }
                    }
                    "specular" => {
                        m.specular = if let Value::Num(x) = v {
                            if !(0.0..=1.).contains(&x) {
                                return Err(invalid(at, "specular must be between 0 and 1"));
                            }
                            [x * 255.; 3]
                        } else {
                            color_bytes(&v, at)?
                        };
                    }
                    "emissive" => m.emissive = color_bytes(&v, at)?,
                    _ => {
                        color_bytes(&v, at)?;
                        m.fill = v.as_str().unwrap().into();
                    }
                }
            }
        }
        Ok(m)
    }
    pub fn prepare(&mut self, lit: bool, at: usize) -> Result<()> {
        opaque(&self.fill, at)?;
        if lit || self.emissive != ZERO {
            self.base = rgb(&self.fill, at, COLOR_ERROR)?;
        }
        Ok(())
    }
    pub fn unlit(&self) -> String {
        if self.emissive == ZERO {
            self.fill.clone()
        } else {
            hex_color(add(self.base, self.emissive).map(|x| x.min(255.)))
        }
    }
}

struct Lamp {
    point: bool,
    vector: V3,
    raw: V3,
    color: V3,
    decay: f64,
}

#[derive(Default)]
pub(super) struct Rig {
    ambient: V3,
    lamps: Vec<Lamp>,
    pub count: usize,
}

impl Rig {
    pub fn direct(&self) -> bool {
        !self.lamps.is_empty()
    }
    pub fn steps(&self) -> usize {
        4 + 8 * self.lamps.len()
    }
    pub fn single(&(n, a): &(V3, f64)) -> Self {
        Self {
            ambient: [a; 3],
            lamps: vec![Lamp {
                point: false,
                vector: n,
                raw: n,
                color: [1. - a; 3],
                decay: 0.,
            }],
            count: 0,
        }
    }
}

pub(super) fn rig(vm: &mut Vm, value: &Value, at: usize) -> Result<Rig> {
    let Value::Array(sources) = value else {
        return Err(invalid(at, "lights must be an array of lights"));
    };
    let sources = sources.borrow();
    vm.charge(at, 1 + 6 * sources.len(), 384 * sources.len())?;
    let mut result = Rig {
        count: sources.len(),
        ..Default::default()
    };
    for source in sources.iter() {
        let kind = source.field("type");
        let mut allowed = vec!["type", "color", "intensity"];
        match kind.as_str() {
            Some("directional") => allowed.push("direction"),
            Some("point") => allowed.extend(["position", "decay"]),
            Some("ambient") => {}
            _ => {
                return Err(invalid(
                    at,
                    "Light type must be ambient, directional or point",
                ))
            }
        }
        let f = fields(source, &allowed, "Light", at)?;
        let positive = |key: &str, default: f64| {
            let x = f.get(key).map_or(Ok(default), |v| scalar(v, at))?;
            if x < 0. {
                return Err(invalid(at, format!("{key} cannot be negative")));
            }
            Ok(x)
        };
        let color = f
            .get("color")
            .map_or(Ok([255.; 3]), |v| color_bytes(v, at))?;
        let intensity = positive("intensity", 1.)?;
        let color = color.map(|x| x / 255. * intensity);
        if kind.as_str() == Some("ambient") {
            result.ambient = add(result.ambient, color);
            continue;
        }
        let point = kind.as_str() == Some("point");
        let raw = vector(
            &source.field(if point { "position" } else { "direction" }),
            at,
        )?;
        let vector = if point { raw } else { unit_normal(at, raw)? };
        result.lamps.push(Lamp {
            point,
            raw,
            vector,
            color,
            decay: positive("decay", 0.)?,
        });
    }
    Ok(result)
}

fn direction_or_zero(v: V3) -> V3 {
    let d = length(v);
    if d > 1e-30 {
        mul(v, 1. / d)
    } else {
        ZERO
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Viewer {
    pub eye: V3,
    pub ortho: bool,
}
pub(super) fn illuminate(mat: &Material, rig: &Rig, n: V3, center: V3, camera: Viewer) -> String {
    let mut diffuse = rig.ambient;
    let mut shine = ZERO;
    let view = if mat.specular == ZERO {
        ZERO
    } else {
        direction_or_zero(if camera.ortho {
            camera.eye
        } else {
            sub(camera.eye, center)
        })
    };
    let facing = dot(n, view) > 0.0;
    for lamp in &rig.lamps {
        let mut l = lamp.vector;
        let mut power = 1.0;
        if lamp.point {
            l = sub(l, center);
            let distance = length(l);
            if distance <= 1e-30 {
                continue;
            }
            l = mul(l, 1.0 / distance);
            if lamp.decay != 0.0 && distance > 1.0 {
                power = distance.powf(-lamp.decay);
            }
        }
        let cosine = dot(n, l).clamp(0.0, 1.0);
        if cosine == 0.0 {
            continue;
        }
        diffuse = add(diffuse, mul(lamp.color, power * cosine));
        if facing {
            let half = direction_or_zero(add(l, view));
            let h = dot(n, half).clamp(0.0, 1.0);
            shine = add(shine, mul(lamp.color, power * h.powf(mat.shininess)));
        }
    }
    let color = std::array::from_fn(|i| {
        (mat.base[i] * diffuse[i] + mat.specular[i] * shine[i] + mat.emissive[i]).clamp(0.0, 255.0)
    });
    hex_color(color)
}

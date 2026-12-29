//! Small offline reference layer. Coordinates are preprojected by index/map/pack.py.
//! The helper owns the data so a direct image launch never maps it into memory.
use super::{Cluster, Point, View};
use cairo::Context;
use std::io::{self, Read};
use std::process::Command;

struct Shape {
    points: Vec<Point>,
    min: Point,
    max: Point,
}

pub(super) struct World {
    layers: [Vec<Shape>; 3],
    cities: Vec<(Point, u8, String)>,
}

fn word(data: &mut &[u8]) -> io::Result<usize> {
    let mut pair = [0; 2];
    data.read_exact(&mut pair)?;
    Ok(u16::from_le_bytes(pair) as usize)
}

fn point(data: &mut &[u8]) -> io::Result<Point> {
    Ok(Point(
        word(data)? as f64 / 65535.,
        word(data)? as f64 / 65535.,
    ))
}

impl World {
    pub fn load() -> Option<Self> {
        let out = Command::new(super::gallery::helper().ok()?)
            .arg("basemap")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Self::parse(out.stdout.strip_prefix(b"BIV1")?).ok()
    }

    fn parse(mut data: &[u8]) -> io::Result<Self> {
        let mut layers: [Vec<Shape>; 3] = Default::default();
        for layer in layers.iter_mut() {
            for _ in 0..word(&mut data)? {
                let mut min = Point(1., 1.);
                let mut max = Point(0., 0.);
                let mut points = Vec::new();
                for _ in 0..word(&mut data)? {
                    let p = point(&mut data)?;
                    min = Point(min.0.min(p.0), min.1.min(p.1));
                    max = Point(max.0.max(p.0), max.1.max(p.1));
                    points.push(p);
                }
                layer.push(Shape { points, min, max });
            }
        }
        let mut cities = vec![];
        for _ in 0..word(&mut data)? {
            let p = point(&mut data)?;
            let mut header = [0; 2];
            data.read_exact(&mut header)?;
            let mut name = vec![0; header[1] as usize];
            data.read_exact(&mut name)?;
            cities.push((
                p,
                header[0],
                String::from_utf8(name).map_err(io::Error::other)?,
            ));
        }
        Ok(Self { layers, cities })
    }

    pub fn paint(&self, cr: &Context, view: View, pins: &[Cluster]) -> Result<(), cairo::Error> {
        let s = view.scale;
        let Point(w, h) = view.size;
        let top = h / 2. - view.center.1 * s;
        cr.save()?;
        // Longitude wraps, but pins are only drawn on the nearest world.
        cr.rectangle((w - s) / 2., top, s, s);
        cr.clip();
        for copy in [-1., 0., 1.] {
            let left = w / 2. + (copy - view.center.0) * s;
            if left > w || left + s < 0. {
                continue;
            }
            for (i, layer) in self.layers.iter().enumerate() {
                cr.new_path();
                for shape in layer {
                    if left + shape.max.0 * s < 0.
                        || left + shape.min.0 * s > w
                        || top + shape.max.1 * s < 0.
                        || top + shape.min.1 * s > h
                    {
                        continue;
                    }
                    cr.new_sub_path();
                    let mut last = Point(f64::INFINITY, f64::INFINITY);
                    for &Point(x, y) in &shape.points {
                        let p = Point(left + x * s, top + y * s);
                        if (p.0 - last.0).abs() + (p.1 - last.1).abs() > 0.65 {
                            cr.line_to(p.0, p.1);
                            last = p;
                        }
                    }
                    if i != 2 {
                        cr.close_path();
                    }
                }
                if i == 2 {
                    cr.set_source_rgb(0.63, 0.69, 0.64);
                    cr.set_line_width(0.8);
                    cr.stroke()?;
                } else {
                    if i == 0 {
                        cr.set_source_rgb(0.92, 0.93, 0.87)
                    } else {
                        ocean(cr)
                    }
                    cr.set_fill_rule(cairo::FillRule::EvenOdd);
                    cr.fill_preserve()?;
                    cr.set_source_rgb(0.54, 0.70, 0.72);
                    cr.set_line_width(0.7);
                    cr.stroke()?;
                }
            }
        }
        cr.restore()?;
        // Labels arrive in priority order. Reserve their rectangles as we go.
        let mut occupied: Vec<(f64, f64, f64)> = vec![];
        for (city, rank, name) in &self.cities {
            if *rank as f64 > (s / 256.).log2() + 0.5 {
                break;
            }
            let Point(x, y) = view.screen(*city);
            if !view.contains(Point(x, y)) {
                continue;
            }
            cr.set_font_size(if *rank <= 3 { 13. } else { 11. });
            let width = cr.text_extents(name)?.x_advance();
            // Move labels away from nearby photo pins, trying both sides.
            let left = [x + 5., x - 5. - width, x + 25., x - 25. - width]
                .into_iter()
                .find(|&left| {
                    let right = left + width;
                    left >= 3.
                        && right < w - 3.
                        && y >= 9.
                        && y < h - 9.
                        && !occupied.iter().any(|&(a, b, c)| {
                            (b - y).abs() < 19. && right + 6. > a && left < c + 6.
                        })
                        && !pins.iter().any(|pin| {
                            let Point(px, py) = pin.pos;
                            let r = if pin.members.len() > 1 { 21. } else { 14. };
                            (py - y).abs() < r + 8. && px + r > left && px - r < right
                        })
                });
            let Some(left) = left else { continue };
            occupied.push((left, y, left + width));
            cr.set_source_rgb(0.23, 0.34, 0.35);
            cr.arc(x, y, 2., 0., std::f64::consts::TAU);
            cr.fill()?;
            cr.move_to(left, y + 4.);
            cr.show_text(name)?;
        }
        Ok(())
    }
}

pub(super) fn ocean(cr: &Context) {
    cr.set_source_rgb(0.74, 0.86, 0.91);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_map_has_all_layers_and_rejects_truncation() {
        let data = include_bytes!("../../../index/map/world.bin")
            .strip_prefix(b"BIV1")
            .unwrap();
        let world = World::parse(data).unwrap();
        assert!(world.layers.iter().all(|layer| !layer.is_empty()));
        assert!(world.cities.iter().any(|(_, _, name)| name == "Tokyo"));
        assert!(World::parse(&data[..32]).is_err());
    }
}

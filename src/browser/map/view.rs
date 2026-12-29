use std::collections::HashMap;
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Point(pub f64, pub f64);

impl Point {
    pub fn parse(text: &str) -> Option<Self> {
        let (lat, lon) = text.split_once(',')?;
        let lat: f64 = lat.trim().parse().ok()?;
        let lon: f64 = lon.trim().parse().ok()?;
        if !(-90.0..=90.).contains(&lat) || !(-180.0..=180.).contains(&lon) {
            return None;
        }
        let y = 0.5 - lat.to_radians().tan().asinh() / TAU;
        Some(Self((lon / 360. + 0.5).rem_euclid(1.), y.clamp(0., 1.)))
    }

    pub fn distance(self, other: Self) -> f64 {
        (self.0 - other.0).hypot(self.1 - other.1)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct View {
    pub center: Point,
    pub scale: f64,
    pub size: Point,
}

impl View {
    pub fn fit(points: &[Point], size: Point) -> Self {
        let Point(w, h) = size;
        if points.is_empty() {
            return Self {
                center: Point(0.5, 0.46),
                scale: w.max(1.),
                size,
            };
        }
        // Exclude the largest gap on the longitude circle. A collection on
        // both sides of the date line should be centered on the Pacific.
        let mut xs: Vec<_> = points.iter().map(|p| p.0).collect();
        xs.sort_unstable_by(f64::total_cmp);
        let mut start = xs[0];
        let mut gap = 1. + start - xs[xs.len() - 1];
        for pair in xs.windows(2) {
            if pair[1] - pair[0] > gap {
                gap = pair[1] - pair[0];
                start = pair[1];
            }
        }
        let north = points.iter().map(|p| p.1).fold(1., f64::min);
        let south = points.iter().map(|p| p.1).fold(0., f64::max);
        let span = (1. - gap).max(0.);
        let scale = ((w - 76.).max(1.) / span)
            .min((h - 76.).max(1.) / (south - north))
            .min(32768.);
        let center = Point((start + span / 2.).rem_euclid(1.), (north + south) / 2.);
        Self {
            center,
            scale,
            size,
        }
    }

    pub fn screen(&self, p: Point) -> Point {
        let dx = p.0 - self.center.0;
        Point(
            self.size.0 / 2. + (dx - dx.round()) * self.scale,
            self.size.1 / 2. + (p.1 - self.center.1) * self.scale,
        )
    }

    pub fn contains(&self, Point(x, y): Point) -> bool {
        x >= 0. && y >= 0. && x <= self.size.0 && y <= self.size.1
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.center.0 = (self.center.0 - dx / self.scale).rem_euclid(1.);
        self.center.1 = (self.center.1 - dy / self.scale).clamp(0., 1.);
    }

    pub fn zoom(&mut self, factor: f64, anchor: Point) {
        let scale = (self.scale * factor).clamp(self.size.0.max(1.).min(self.scale), 2097152.);
        let d = 1. - scale / self.scale;
        self.scale = scale;
        self.pan(
            (anchor.0 - self.size.0 / 2.) * d,
            (anchor.1 - self.size.1 / 2.) * d,
        );
    }

    pub fn clusters(&self, points: &[Point]) -> Vec<Cluster> {
        const CELL: f64 = 40.;
        let mut cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        let mut clusters: Vec<Cluster> = vec![];
        for (i, p) in points.iter().enumerate() {
            let pos = self.screen(*p);
            if !self.contains(pos) {
                continue;
            }
            let x = (pos.0 / CELL) as i32;
            let y = (pos.1 / CELL) as i32;
            let found = (x - 1..=x + 1).find_map(|a| {
                (y - 1..=y + 1).find_map(|b| {
                    cells
                        .get(&(a, b))?
                        .iter()
                        .copied()
                        .find(|&j| clusters[j].pos.distance(pos) < CELL)
                })
            });
            if let Some(j) = found {
                clusters[j].members.push(i);
            } else {
                cells.entry((x, y)).or_default().push(clusters.len());
                clusters.push(Cluster {
                    pos,
                    members: vec![i],
                });
            }
        }
        clusters
    }
}

pub(super) struct Cluster {
    pub pos: Point,
    pub members: Vec<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_and_wrapped_bounds() {
        for bad in ["", "N/A", "NaN, 1", "-91, 10", "1, 181"] {
            assert!(Point::parse(bad).is_none());
        }
        assert!(Point::parse("0, 0").is_some());
        let points = [
            Point::parse("-17.4, 179.9").unwrap(),
            Point::parse("-17.5, -179.9").unwrap(),
        ];
        let mut view = View::fit(&points, Point(640., 480.));
        assert!(view.scale > 10000.);
        for p in points {
            assert!(view.contains(view.screen(p)))
        }
        let anchor = view.screen(points[0]);
        view.zoom(2., anchor);
        assert!(view.screen(points[0]).distance(anchor) < 1e-6);
    }

    #[test]
    fn pins_cluster_by_distance_and_split_on_zoom() {
        let p = Point::parse("35, 140").unwrap();
        let points = [p, p, Point::parse("35, 140.3").unwrap()];
        let mut view = View::fit(&points, Point(800., 500.));
        assert_eq!(view.clusters(&points)[0].members, [0, 1, 2]);
        view.zoom(4., Point(400., 250.));
        assert_eq!(view.clusters(&points)[0].members, [0, 1]);
        assert_eq!(view.clusters(&points)[1].members, [2]);
    }
}

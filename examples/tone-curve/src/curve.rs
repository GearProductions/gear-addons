//! The curve: points joined smoothly, without going past them.

/// Points from left to right, x and y from 0 to 1 (ACEScct values).
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub points: Vec<[f32; 2]>,
}

impl Default for Curve {
    fn default() -> Curve {
        Curve {
            points: vec![[0.0, 0.0], [1.0, 1.0]],
        }
    }
}

/// Two points are never closer than this from left to right.
const APART: f32 = 0.004;

impl Curve {
    /// Reads `x,y x,y ...`, as the node keeps it. Nothing gives the straight line.
    pub fn parse(text: &str) -> Result<Curve, String> {
        if text.trim().is_empty() {
            return Ok(Curve::default());
        }
        let mut points: Vec<[f32; 2]> = Vec::new();
        for pair in text.split_whitespace() {
            let p = pair
                .split_once(',')
                .and_then(|(x, y)| Some([x.parse::<f32>().ok()?, y.parse::<f32>().ok()?]));
            let p = p
                .filter(|p| p.iter().all(|v| v.is_finite()))
                .ok_or_else(|| format!("\"{pair}\" is not a point of the curve"))?;
            points.push(p.map(|v| v.clamp(0.0, 1.0)));
        }
        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        points.dedup_by(|b, a| b[0] - a[0] < APART * 0.5);
        if points.len() < 2 {
            return Err("a curve needs two points".into());
        }
        Ok(Curve { points })
    }

    /// Adds a point and says which it is.
    pub fn add(&mut self, p: [f32; 2]) -> usize {
        let i = self.points.partition_point(|q| q[0] < p[0]);
        self.points.insert(i, p);
        self.move_point(i, p);
        i
    }

    /// Moves a point, kept between its neighbours.
    pub fn move_point(&mut self, i: usize, p: [f32; 2]) {
        let low = if i > 0 { self.points[i - 1][0] + APART } else { 0.0 };
        let high = self.points.get(i + 1).map_or(1.0, |q| q[0] - APART);
        self.points[i] = [p[0].min(high).max(low), p[1]];
    }

    /// Takes a point away, unless only two are left.
    pub fn remove(&mut self, i: usize) -> bool {
        let can = self.points.len() > 2;
        if can {
            self.points.remove(i);
        }
        can
    }

    /// The curve's height at `x`: cubic between two points, flat where the points turn, so that
    /// it never goes past them (Fritsch and Carlson). Outside the points it goes on straight.
    pub fn at(&self, x: f32) -> f32 {
        let p = &self.points;
        let n = p.len();
        let slope = |i: usize| (p[i + 1][1] - p[i][1]) / (p[i + 1][0] - p[i][0]).max(1e-6);
        let tangent = |i: usize| match i {
            0 => slope(0),
            _ if i == n - 1 => slope(n - 2),
            _ => {
                let (a, b) = (slope(i - 1), slope(i));
                if a * b <= 0.0 {
                    0.0
                } else {
                    2.0 * a * b / (a + b)
                }
            }
        };
        if x <= p[0][0] {
            return p[0][1] + (x - p[0][0]) * tangent(0);
        }
        if x >= p[n - 1][0] {
            return p[n - 1][1] + (x - p[n - 1][0]) * tangent(n - 1);
        }
        let i = p.partition_point(|q| q[0] <= x) - 1;
        let h = p[i + 1][0] - p[i][0];
        let t = (x - p[i][0]) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * p[i][1]
            + (t3 - 2.0 * t2 + t) * h * tangent(i)
            + (3.0 * t2 - 2.0 * t3) * p[i + 1][1]
            + (t3 - t2) * h * tangent(i + 1)
    }
}

impl std::fmt::Display for Curve {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (i, p) in self.points.iter().enumerate() {
            let space = if i > 0 { " " } else { "" };
            write!(f, "{space}{:.4},{:.4}", p[0], p[1])?;
        }
        Ok(())
    }
}

/// Light to ACEScct (S-2016-001).
pub fn to_log(v: f32) -> f32 {
    if v <= 0.0078125 {
        10.540_238 * v + 0.072_905_53
    } else {
        (v.log2() + 9.72) / 17.52
    }
}

pub fn to_light(v: f32) -> f32 {
    if v <= 0.155_251_14 {
        (v - 0.072_905_53) / 10.540_238
    } else {
        (v * 17.52 - 9.72).exp2()
    }
}

/// The curve worked out once, for pixels.
pub struct Table {
    values: Vec<f32>,
}

/// The table goes a little past the curve's 0 and 1.
const FROM: f32 = -0.5;
const TO: f32 = 1.5;
const STEPS: usize = 8192;

impl Table {
    pub fn new(curve: &Curve) -> Table {
        Table {
            values: (0..=STEPS).map(|i| curve.at(FROM + (TO - FROM) * i as f32 / STEPS as f32)).collect(),
        }
    }

    /// The curve on a value of light.
    pub fn light(&self, v: f32) -> f32 {
        if !v.is_finite() {
            return v;
        }
        let x = ((to_log(v) - FROM) / (TO - FROM) * STEPS as f32).clamp(0.0, STEPS as f32 - 1.0);
        let i = x as usize;
        let y = self.values[i] + (self.values[i + 1] - self.values[i]) * (x - i as f32);
        to_light(y.clamp(FROM, TO))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_straight_curve_changes_nothing() {
        let t = Table::new(&Curve::default());
        for v in [-0.02f32, 0.0, 0.001, 0.0078, 0.18, 1.0, 4.0, 60.0] {
            assert!((t.light(v) - v).abs() <= 1e-4 + v.abs() * 2e-3, "{v} became {}", t.light(v));
        }
    }

    #[test]
    fn the_curve_goes_through_its_points_and_not_past_them() {
        let c = Curve::parse("0,0 0.4,0.1 0.5,0.9 1,1").unwrap();
        for p in &c.points {
            assert!((c.at(p[0]) - p[1]).abs() < 1e-5);
        }
        let ys: Vec<f32> = (0..=1000).map(|i| c.at(i as f32 / 1000.0)).collect();
        assert!(ys.windows(2).all(|w| w[1] >= w[0] - 1e-5) && ys.iter().all(|y| (-1e-5..=1.00001).contains(y)));
    }

    #[test]
    fn a_curve_comes_back_from_its_text_and_bad_text_is_refused() {
        let c = Curve {
            points: vec![[0.0, 0.16], [0.3, 0.33], [1.0, 0.9]],
        };
        assert_eq!(Curve::parse(&c.to_string()).unwrap(), c);
        assert_eq!(Curve::parse("").unwrap(), Curve::default());
        for bad in ["0,0", "0,0 x,1", "0,0 1", "0,nan 1,1", "0.5,0 0.5,1"] {
            assert!(Curve::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn points_stay_in_order() {
        let mut c = Curve::default();
        let i = c.add([0.5, 0.5]);
        c.move_point(i, [2.0, 0.2]);
        assert!(c.points[1][0] < c.points[2][0]);
        c.move_point(i, [-1.0, 0.2]);
        assert!(c.points[1][0] > c.points[0][0]);
        assert!(c.remove(1) && !c.remove(0));
    }
}

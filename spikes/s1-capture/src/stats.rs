use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Stats {
    pub n: usize,
    pub median: f64,
    pub p95: f64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}

impl Stats {
    pub fn of(values: &[f64]) -> Self {
        let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
        if v.is_empty() {
            return Self::default();
        }
        v.sort_by(f64::total_cmp);
        let pct = |p: f64| {
            let idx = ((v.len() - 1) as f64 * p).round() as usize;
            v[idx.min(v.len() - 1)]
        };
        Self {
            n: v.len(),
            median: pct(0.5),
            p95: pct(0.95),
            min: v[0],
            max: v[v.len() - 1],
            mean: v.iter().sum::<f64>() / v.len() as f64,
        }
    }

    pub fn cell(&self) -> String {
        if self.n == 0 {
            return "—".into();
        }
        format!("{:.1} / {:.1}", self.median, self.p95)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_and_p95() {
        let v: Vec<f64> = (1..=20).map(f64::from).collect();
        let s = Stats::of(&v);
        assert_eq!(s.n, 20);
        assert_eq!(s.median, 11.0); // round(9.5) = 10 → v[10]
        assert_eq!(s.p95, 19.0);
        assert_eq!(s.min, 1.0);
    }
}

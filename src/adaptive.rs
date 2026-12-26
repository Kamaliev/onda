use onda_core::Mode;

/// Decisions use processed 10 ms blocks. Loader warm-up is excluded.
pub struct Adaptive {
    preferred: Mode,
    target: Mode,
    pressure: u8,
    stable: usize,
    wait: usize,
}
impl Adaptive {
    pub fn new(mode: Mode) -> Self {
        Self {
            preferred: mode,
            target: mode,
            pressure: 0,
            stable: 0,
            wait: 1500,
        }
    }
    pub fn target(&mut self, preferred: Mode, enabled: bool) -> Mode {
        if preferred != self.preferred || !enabled {
            *self = Self::new(preferred);
        }
        self.target
    }
    pub fn failed(&mut self, active: Mode) {
        self.target = active;
        self.stable = 0;
        self.pressure = 0;
        self.wait = (self.wait * 2).min(12000);
    }
    pub fn observe(&mut self, ms: f32) {
        if ms >= 7.5 {
            self.pressure = self.pressure.saturating_add(1);
        } else {
            self.pressure = self.pressure.saturating_sub(1);
        }
        if self.pressure >= 5 {
            if self.target != self.preferred || self.wait > 1500 {
                self.wait = (self.wait * 2).min(12000);
            }
            self.target = match self.target {
                Mode::Studio if ms < 12. => Mode::Balanced,
                _ => Mode::Eco,
            };
            self.pressure = 0;
            self.stable = 0;
        } else if ms < 5. {
            self.stable = self.stable.saturating_add(1);
            if self.target != self.preferred && self.stable >= self.wait {
                self.target = match self.target {
                    Mode::Eco if self.preferred == Mode::Studio => Mode::Balanced,
                    _ => self.preferred,
                };
                self.stable = 0;
                self.wait = (self.wait * 2).min(12000);
            } else if self.target == self.preferred && self.stable >= 3000 {
                self.wait = 1500;
            }
        } else {
            self.stable = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Mode::*;
    fn frames(a: &mut Adaptive, n: usize, ms: f32) {
        for _ in 0..n {
            a.observe(ms);
        }
    }
    #[test]
    fn spikes_and_recovery() {
        let mut a = Adaptive::new(Studio);
        frames(&mut a, 4, 11.);
        frames(&mut a, 10, 2.);
        assert_eq!(a.target, Studio);
        frames(&mut a, 5, 11.);
        assert_eq!(a.target, Balanced);
        frames(&mut a, 1499, 2.);
        assert_eq!(a.target, Balanced);
        a.observe(2.);
        assert_eq!(a.target, Studio);
        frames(&mut a, 5, 11.);
        frames(&mut a, 1500, 2.);
        assert_eq!(a.target, Balanced);
    }
    #[test]
    fn respect_user_and_cooldown() {
        let mut a = Adaptive::new(Studio);
        frames(&mut a, 10, 14.);
        assert_eq!(a.target, Eco);
        assert_eq!(a.target(Studio, false), Studio);
        assert_eq!(a.target(Balanced, true), Balanced);
        a.failed(Eco);
        frames(&mut a, 2999, 1.);
        assert_eq!(a.target, Eco);
        frames(&mut a, 5000, 1.);
        assert_eq!(a.target, Balanced);
        assert_eq!(a.target(Eco, true), Eco);
        a.failed(Studio);
        frames(&mut a, 3000, 1.);
        assert_eq!(a.target, Eco);
    }
}

#[test]
fn early_pressure_and_emergency() {
    let mut a = Adaptive::new(Mode::Studio);
    for _ in 0..5 {
        a.observe(7.6);
    }
    assert_eq!(a.target, Mode::Balanced);
    let mut a = Adaptive::new(Mode::Studio);
    for _ in 0..5 {
        a.observe(13.);
    }
    assert_eq!(a.target, Mode::Eco);
}

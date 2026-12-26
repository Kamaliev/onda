use crate::Settings;

/// Always recalculate from the original settings, including after clipping at a limit.
#[derive(Default)]
pub struct Tone {
    pub values: [f32; 3],
    pub base: Option<Settings>,
    preview: Option<Settings>,
}
impl Tone {
    pub fn sync(&mut self, s: Settings) {
        if self.preview.is_some_and(|p| p != s) {
            *self = Self::default();
        }
    }
    pub fn adjust(&mut self, s: Settings, i: usize, value: f32) -> Settings {
        self.sync(s);
        let mut next = *self.base.get_or_insert(s);
        self.values[i] = value.clamp(-100., 100.);
        let [warm, clear, dense] = self.values.map(|v| v / 100.);
        if warm != 0. || clear != 0. {
            next.on[3] = true;
            for (band, delta) in
                next.eq
                    .iter_mut()
                    .zip([warm, 4. * warm, -2. * clear, clear, 3. * clear, clear])
            {
                band[1] = (band[1] + delta).clamp(-12., 12.);
            }
        }
        if dense != 0. {
            next.on[4] = true;
            next.comp[0] = (next.comp[0] - 8. * dense).clamp(-50., 0.);
            next.comp[1] = (next.comp[1] + 2. * dense).clamp(1., 12.);
            next.comp[4] = (next.comp[4] + 3. * dense).clamp(0., 20.);
        }
        self.preview = Some(next);
        next
    }
}
#[test]
fn reversible_and_bounded() {
    let mut t = Tone::default();
    let mut s = Settings::default();
    s.eq[1][1] = 11.;
    let mut out = s;
    for v in [100., -100., 0.] {
        for i in 0..3 {
            out = t.adjust(out, i, v);
            out.validate().unwrap();
        }
    }
    assert!(s == out);
    t.sync(rustcuster_core::preset(1));
    assert!(t.base.is_none());
}

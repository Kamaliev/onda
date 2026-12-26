use crate::{Parameter, Settings};

// The same binding describes a row and edits its backing value.
pub fn controls(s: &mut Settings, change: Option<(usize, f32)>) -> Vec<Parameter> {
    let mut rows = parameters(s, change);
    if change.is_none() {
        for (row, default) in rows
            .iter_mut()
            .zip(parameters(&mut Settings::default(), None))
        {
            row.reset = default.value;
        }
    }
    rows
}
fn parameters(s: &mut Settings, change: Option<(usize, f32)>) -> Vec<Parameter> {
    let mut rows = Vec::new();
    let mut index = 0;
    let mut add = |value: &mut f32, label: &str, low: f32, high: f32, unit: &str| {
        if let Some((id, v)) = change {
            if index == id && v.is_finite() {
                *value = v.clamp(low, high)
            }
            index += 1;
            return;
        }
        rows.push(Parameter {
            label: label.into(),
            reset: 0.,
            value: *value,
            low,
            high,
            unit: unit.into(),
        });
    };
    add(&mut s.mix, "Шумоподавление", 0., 100., "%");
    add(&mut s.output, "Громкость выхода", -24., 12., "дБ");
    add(&mut s.input, "Вход", -24., 24., "дБ");
    add(&mut s.hp, "Частота среза", 40., 200., "Гц");
    add(&mut s.gate[0], "Порог", -80., -20., "дБ");
    add(&mut s.gate[1], "Глубина", 0., 50., "дБ");
    add(&mut s.gate[2], "Атака", 0.5, 50., "мс");
    add(&mut s.gate[3], "Спад", 20., 600., "мс");
    add(&mut s.comp[0], "Порог", -50., 0., "дБ");
    add(&mut s.comp[1], "Соотношение", 1., 12., ": 1");
    add(&mut s.comp[2], "Атака", 0.5, 100., "мс");
    add(&mut s.comp[3], "Спад", 10., 600., "мс");
    add(&mut s.comp[4], "Компенсация", 0., 20., "дБ");
    add(&mut s.de[0], "Частота", 3500., 11000., "Гц");
    add(&mut s.de[1], "Глубина", 0., 15., "дБ");
    add(&mut s.agc[0], "Цель RMS", -35., -10., "дБ");
    add(&mut s.agc[1], "Максимум", 0., 20., "дБ");
    add(&mut s.limit, "Потолок", -12., 0., "дБ");
    for [freq, gain, q] in &mut s.eq {
        add(freq, "Частота", 20., 20000., "Гц");
        add(gain, "Усиление", -12., 12., "дБ");
        add(q, "Добротность", 0.2, 8., "Q");
    }
    add(&mut s.room[0], "Глубина", 0., 18., "дБ");
    add(&mut s.room[1], "Затухание", 150., 1200., "мс");
    rows
}

#[test]
fn all_controls_round_trip() {
    let mut s = Settings::default();
    let rows = controls(&mut s, None);
    assert_eq!(rows.len(), 38);
    for (i, r) in rows.iter().enumerate() {
        for v in [r.low, r.high] {
            controls(&mut s, Some((i, v)));
            assert_eq!(controls(&mut s, None)[i].value, v);
            s.validate().unwrap();
        }
    }
}

use onda_core::Mode;
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub queue_ms: u32,
    pub buffer_ms: u32,
    pub interval_ms: f32,
    pub frames: u64,
    pub late: u64,
    pub p95: f32,
    pub p99: f32,
    pub errors: [usize; 3],
    pub changes: [Option<(u64, Mode)>; 5],
}
impl Health {
    pub fn history(&self) -> String {
        self.changes
            .iter()
            .flatten()
            .map(|(n, m)| format!("{:.1} с · {m:?}", *n as f64 / 100.))
            .collect::<Vec<_>>()
            .join("   →   ")
    }
    pub fn report(&self) -> String {
        let [input, cable, phones] = self.errors;
        format!("Onda {}\nБлоков по 10 мс — {}\nДольше 10 мс — {}\nИнтервал блоков — {:.2} мс\nОчереди — {} мс, буферы устройств — {} мс\nDSP за последние 10 секунд, обновление раз в секунду\np95 — {:.2} мс\np99 — {:.2} мс\nОшибки входа — {input}\nОшибки передачи — {cable}\nОшибки наушников — {phones}\nПоследние режимы — {}\n",env!("CARGO_PKG_VERSION"),self.frames,self.late,self.interval_ms,self.queue_ms,self.buffer_ms,self.p95,self.p99,self.history())
    }
    pub fn export(&self) -> anyhow::Result<std::path::PathBuf> {
        use std::{
            io::Write,
            time::{SystemTime, UNIX_EPOCH},
        };
        let dir = dirs::download_dir()
            .or_else(dirs::document_dir)
            .ok_or_else(|| anyhow::anyhow!("Папка загрузок недоступна"))?;
        let path = dir.join(format!(
            "Onda-{}.txt",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
        ));
        let mut file = std::fs::File::create_new(&path)?;
        file.write_all(self.report().as_bytes())?;
        Ok(path)
    }
}
pub struct Timing {
    values: [f32; 1000],
    current: Option<Mode>,
    summary: Health,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            values: [0.; 1000],
            current: None,
            summary: Health::default(),
        }
    }
}
impl Timing {
    pub fn push(&mut self, ms: f32, mode: Mode, errors: [usize; 3]) -> Health {
        let h = &mut self.summary;
        if self.current != Some(mode) {
            self.current = Some(mode);
            h.changes.rotate_left(1);
            h.changes[4] = Some((h.frames, mode));
        }
        self.values[(h.frames % 1000) as usize] = ms;
        h.frames += 1;
        h.late += u64::from(ms > 10.);
        h.errors = errors;
        if h.frames.is_multiple_of(100) {
            let mut sorted = self.values;
            let len = h.frames.min(1000) as usize;
            sorted[..len].sort_unstable_by(f32::total_cmp);
            h.p95 = sorted[len * 95 / 100 - 1];
            h.p99 = sorted[len * 99 / 100 - 1];
        }
        *h
    }
}
#[test]
fn rolling_percentiles_and_modes() {
    let mut t = Timing::default();
    for i in 1..100 {
        t.push(i as f32, Mode::Studio, [0; 3]);
    }
    let h = t.push(100., Mode::Eco, [3, 4, 5]);
    assert_eq!((h.p95, h.p99, h.late), (95., 99., 90));
    assert_eq!(h.errors, [3, 4, 5]);
    assert_eq!(h.changes[4], Some((99, Mode::Eco)));
    for _ in 0..1000 {
        t.push(1., Mode::Eco, [3, 4, 5]);
    }
    assert_eq!(t.summary.p99, 1.);
    assert_eq!(t.summary.late, 90);
}

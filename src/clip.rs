use rustcuster_core::Frame;
use std::collections::VecDeque;

#[derive(Default)]
pub struct Clip {
    frames: VecDeque<[Frame; 2]>,
    energy: [f64; 2],
}
fn energy(frame: &Frame) -> f64 {
    frame.iter().map(|x| x * x).sum::<f32>() as f64
}
impl Clip {
    pub fn len(&self) -> usize {
        self.frames.len()
    }
    pub fn push(&mut self, pair: [Frame; 2], limit: usize) {
        if self.frames.capacity() == 0 {
            self.frames.reserve_exact(limit);
        }
        if self.len() == limit {
            let old = self.frames.pop_front().unwrap();
            for (sum, frame) in self.energy.iter_mut().zip(&old) {
                *sum -= energy(frame);
            }
        }
        for (sum, frame) in self.energy.iter_mut().zip(&pair) {
            *sum += energy(frame);
        }
        self.frames.push_back(pair);
    }
    pub fn scale(&self) -> [f32; 2] {
        let r = self.energy.map(|e| (e.max(0.).sqrt() as f32).max(0.00001));
        r.map(|v| r[0].min(r[1]) / v)
    }
    pub fn get(&self, frame: usize, channel: usize) -> Option<&Frame> {
        self.frames.get(frame).map(|p| &p[channel])
    }
}
#[test]
fn rollover_and_snapshot() {
    let mut ring = Clip::default();
    for x in [0.8, 0.1, 0.2] {
        ring.push([[x; 480], [x * 0.5; 480]], 2);
    }
    let frozen = std::mem::take(&mut ring);
    assert_eq!(ring.len(), 0);
    assert_eq!(frozen.len(), 2);
    assert_eq!(frozen.get(0, 0).unwrap()[0], 0.1);
    assert_eq!(frozen.get(1, 1).unwrap()[0], 0.1);
    assert_eq!(frozen.scale(), [0.5, 1.]);
}

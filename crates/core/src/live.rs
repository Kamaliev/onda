use crate::{Frame, Mode, Onda, Settings};
use anyhow::Result;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Ready,
    Loading,
    Switched,
}
/// Load at most one replacement at a time. Poll by calling process once per input block.
pub struct LiveProcessor {
    active: Onda,
    pending: Option<(Mode, Receiver<Result<Box<Onda>>>)>,
    warming: Option<(Box<Onda>, usize)>,
}
impl LiveProcessor {
    pub fn new(active: Onda) -> Self {
        Self {
            active,
            pending: None,
            warming: None,
        }
    }
    pub fn active(&self) -> &Onda {
        &self.active
    }
    /// On a failed update the current processor remains usable. Revert the requested
    /// settings to active().settings() before submitting the same frame again.
    pub fn process(&mut self, requested: Settings, frame: &mut Frame) -> Result<Update> {
        requested.validate()?;
        self.active.chain.live = true;
        let wanted = requested.model_mode();
        let ready = wanted.is_none()
            || (self.active.chain.model.is_some() && self.active.settings.model_mode() == wanted);
        let mut outgoing = None;
        if ready {
            if !requested.bypass && wanted.is_none() && self.active.chain.model.is_some() {
                let mut old = *frame;
                self.active.process(&mut old)?;
                outgoing = Some(old);
            }
            if wanted.is_none() {
                if let Some(model) = self.active.chain.model.take() {
                    // Session destruction can outlast the audio budget.
                    let _ = std::thread::Builder::new()
                        .name("model-release".into())
                        .spawn(move || drop(model));
                }
            }
            self.active.configure(requested)?;
        }
        if self
            .warming
            .as_ref()
            .is_some_and(|(next, _)| next.settings.model_mode() != wanted)
        {
            self.warming = None
        }
        if let Some((target, rx)) = &self.pending {
            let target = *target;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.pending = None;
                    if Some(target) == wanted {
                        let loaded = result??;
                        self.warming = Some((loaded, target.delay_frames()));
                    }
                }
            }
        }
        if ready {
            self.active.process(frame)?;
            if let Some(old) = outgoing {
                for (i, v) in frame.iter_mut().enumerate() {
                    let t = (i + 1) as f32 / crate::FRAME_SIZE as f32;
                    *v = old[i] * (1. - t) + *v * t;
                }
            }
            return Ok(Update::Ready);
        }
        if self.pending.is_none() && self.warming.is_none() {
            let (tx, rx) = mpsc::sync_channel(1);
            let dir = self.active.dir.clone();
            std::thread::Builder::new()
                .name("model-loader".into())
                .spawn(move || {
                    let _ = tx.send(Onda::with_models(requested, dir).map(Box::new));
                })?;
            self.pending = Some((requested.mode, rx));
        }
        if let Some((next, left)) = &mut self.warming {
            let mut wet = *frame;
            next.configure(requested)?;
            next.chain.live = true;
            next.process(&mut wet)?;
            self.active.process(frame)?;
            if *left == 0 {
                // A short fade limits clicks. Different network delays still shift the timeline.
                for (i, (a, b)) in frame.iter_mut().zip(wet).enumerate() {
                    *a += (b - *a) * (i + 1) as f32 / crate::FRAME_SIZE as f32
                }
                let (replacement, _) = self.warming.take().unwrap();
                self.active = *replacement;
                return Ok(Update::Switched);
            }
            *left -= 1;
        } else {
            self.active.process(frame)?
        }
        Ok(Update::Loading)
    }
}

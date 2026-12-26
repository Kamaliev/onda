//! Check the recent speaker off the audio thread. Reuse a single work buffer.
//! An overloaded verifier can never accumulate a backlog of old decisions.
use anyhow::{Context, Result};
use rustcuster_core::{
    verifier::{MatchWindow, SpeakerVerifier},
    voice::VoiceBlock,
};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

const WINDOW: usize = 80 * 160;
type Work = (usize, Vec<f32>);
pub struct SpeakerCheck {
    send: SyncSender<Work>,
    receive: Receiver<(Work, Result<f32>)>,
    buffer: Option<Vec<f32>>,
    window: MatchWindow,
}
impl SpeakerCheck {
    pub fn new(reference: &[f32]) -> Result<Self> {
        let mut verifier = SpeakerVerifier::enroll(reference)?;
        let (send, rx) = mpsc::sync_channel::<Work>(1);
        let (tx, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("voice-match".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let score = verifier.similarity(&job.1);
                    if tx.send((job, score)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            buffer: Some(Vec::with_capacity(WINDOW)),
            window: MatchWindow::default(),
        })
    }
    pub fn attenuating(&self) -> bool {
        self.window.attenuating()
    }
    pub fn apply(&mut self, raw: &VoiceBlock, isolated: &mut VoiceBlock) -> Result<()> {
        match self.receive.try_recv() {
            Ok(((at, buf), score)) => {
                self.buffer = Some(buf);
                self.window.observe(at, score?);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => anyhow::bail!("Проверка диктора прервана"),
        }
        if let Some(at) = self.window.process(raw, isolated, self.buffer.as_mut()) {
            let buf = self.buffer.take().context("Нет буфера сравнения")?;
            self.send
                .try_send((at, buf))
                .ok()
                .context("Проверка диктора недоступна")?;
        }
        Ok(())
    }
}

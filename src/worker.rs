use crate::{
    context::{Context, safe_suffix},
    model::Model,
};
use anyhow::Result;
use std::{
    io::Write,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

pub struct Prompt {
    pub cwd: String,
    pub history: Vec<String>,
    pub screen: String,
    pub status: String,
}

enum Work {
    Stop,
    Warm(Prompt),
    Edit(u64, String),
}

pub struct Prediction {
    pub id: u64,
    pub line: String,
    pub suffix: String,
}

pub struct Worker {
    handle: Option<thread::JoinHandle<()>>,
    generation: Arc<AtomicU64>,
    tx: mpsc::Sender<Work>,
    pub wake: UnixStream,
    pub results: mpsc::Receiver<Prediction>,
}

impl Worker {
    pub fn start(path: PathBuf) -> Result<Self> {
        let (tx, input) = mpsc::channel();
        let (out, results) = mpsc::channel();
        let (wake, mut notify) = UnixStream::pair()?;
        let generation = Arc::new(AtomicU64::new(0));
        let current = generation.clone();
        let handle = thread::spawn(move || {
            let mut run = || -> Result<()> {
                let model = Model::load(&path)?;
                let mut session = model.session()?;
                let mut ctx = Context::default();
                while let Ok(work) = input.recv() {
                    match work {
                        Work::Stop => break,
                        Work::Warm(p) => {
                            ctx = Context::new(&p.cwd, &p.history, &p.screen, &p.status);
                            let _ = session.prefill(&ctx.base);
                        }
                        Work::Edit(id, line) => {
                            let stale = || current.load(Ordering::Relaxed) != id;
                            if stale() {
                                continue;
                            }
                            let mut matches = ctx
                                .matches(&line)
                                .map(|h| &h[line.len()..])
                                .filter(|s| safe_suffix(&line, s));
                            let first = matches.next();
                            // Long, unique history hits avoid both inference and subtle
                            // misspellings when copying paths or user-defined names.
                            let suffix = if let Some(hit) = first
                                && line.len() >= 8
                                && matches.next().is_none()
                            {
                                hit.to_owned()
                            } else {
                                let generated = session
                                    .generate(&ctx.prompt(&line), stale)
                                    .unwrap_or_default();
                                if stale() {
                                    continue;
                                }
                                if safe_suffix(&line, &generated) {
                                    generated
                                } else if let Some(hit) = first {
                                    hit.to_owned()
                                } else {
                                    continue;
                                }
                            };
                            drop(matches);
                            out.send(Prediction { id, line, suffix })?;
                            notify.write_all(&[1])?;
                        }
                    }
                }
                Ok(())
            };
            if run().is_err() {
                eprintln!("\r\nllmfish: local inference stopped. Exit to return to normal Fish.\r");
            }
        });
        Ok(Self {
            handle: Some(handle),
            generation,
            tx,
            wake,
            results,
        })
    }
    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
    pub fn id(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
    pub fn warm(&self, p: Prompt) {
        let _ = self.tx.send(Work::Warm(p));
    }
    pub fn edit(&self, line: &str) {
        let _ = self.tx.send(Work::Edit(self.id(), line.to_owned()));
    }
}

// llama.cpp must finish decoding before process-wide C++ teardown.
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
        let _ = self.tx.send(Work::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

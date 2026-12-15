use crate::{
    collector::{self, Request},
    full_history,
    profile::Profile,
};
use anyhow::Result;
use llmfish::{
    Backend, Context, Engine,
    sources::{Catalog, files},
};
use std::{
    collections::BTreeMap,
    io::Write,
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub struct Seed {
    pub store: String,
    pub older: Vec<String>,
}

pub struct Prompt {
    pub cwd: String,
    pub history: Vec<String>,
    pub screen: String,
    pub status: String,
    pub seed: Option<Seed>,
}

pub(crate) enum Work {
    Stop,
    Begin(u64, Arc<Prompt>),
    Edit(u64, String),
    Local(u64, Box<Context>),
    Personal(u64, Box<Profile>),
    Project(u64, Arc<Catalog>),
    Git(u64, Arc<Catalog>),
    Paths(u64, String, Arc<Catalog>),
    Ready(u64),
    History(u64, u64, String),
}

pub struct Prediction {
    pub id: u64,
    pub line: String,
    pub suffix: String,
}

pub struct Worker {
    handle: Option<thread::JoinHandle<()>>,
    context_handle: Option<thread::JoinHandle<()>>,
    generation: Arc<AtomicU64>,
    epoch: Arc<AtomicU64>,
    tx: mpsc::Sender<Work>,
    context: mpsc::Sender<Request>,
    pub wake: UnixStream,
    pub results: mpsc::Receiver<Prediction>,
}

impl Worker {
    pub fn start(backend: Backend) -> Result<Self> {
        let compact = !matches!(backend, Backend::Gguf(_));
        let pause = Duration::from_micros(
            std::env::var("LLMFISH_FALLBACK_DELAY_US")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(400)
                .min(10_000),
        );
        let paths = compact && collector::enabled("LLMFISH_PATHS");
        let (tx, input) = mpsc::channel();
        let (context, requests) = mpsc::channel();
        let (out, results) = mpsc::channel();
        let (wake, mut notify) = UnixStream::pair()?;
        let generation = Arc::new(AtomicU64::new(0));
        let current = generation.clone();
        let fallback = full_history::enabled()
            .then(|| full_history::Search::start(tx.clone(), current.clone()))
            .and_then(Result::ok);
        let epoch = Arc::new(AtomicU64::new(0));
        let latest = epoch.clone();
        let publish = tx.clone();
        let context_handle = thread::Builder::new()
            .name("llmfish-context".into())
            .spawn(move || collector::run(requests, publish, latest, compact))?;
        let probe = context.clone();
        let handle = thread::Builder::new()
            .name("llmfish-predict".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    // A damaged fallback cache must not disable compact suggestions.
                    // Keep explicit GGUF-only sessions and offline replay strict.
                    let hybrid = matches!(backend, Backend::Fallback(_));
                    let model = match Engine::load(backend) {
                        Err(_) if hybrid => {
                            eprintln!("\r\nllmfish: could not load fallback weights. Using compact predictions. Run ./setup.sh to restore v5.\r");
                            Engine::load(Backend::Compact)?
                        }
                        result => result?,
                    };
                    let mut session = model.session()?;
                    let mut ctx = Context::default();
                    let mut profile = Box::<Profile>::default();
                    let mut prompt = 0;
                    let mut local_ready = false;
                    let mut ready = false;
                    let mut looked_up = false;
                    let mut edit = None;
                    let mut sent = None;
                    // At most eight directories, including in-flight requests, per prompt.
                    let mut dirs = BTreeMap::<String, Option<Arc<Catalog>>>::new();
                    while let Ok(work) = input.recv() {
                        // A supplemental snapshot never needs to repeat a
                        // compact search or a potentially expensive GGUF miss.
                        let supplemental = !matches!(work, Work::Edit(..) | Work::Local(..));
                        let mut history = None;
                        match work {
                            Work::Stop => break,
                            Work::Begin(id, p) => {
                                prompt = id;
                                local_ready = false;
                                ready = false;
                                if let Some(search) = &fallback {
                                    search.refresh(p.clone());
                                }
                                dirs.clear();
                                edit = None;
                                *profile = Default::default();
                                ctx = Context::from_parts(
                                    &p.cwd,
                                    vec![],
                                    &p.history,
                                    &p.screen,
                                    &p.status,
                                );
                                continue;
                            }
                            Work::Edit(id, line) => {
                                edit = Some((id, line));
                                sent = None;
                                looked_up = false;
                            }
                            Work::Local(id, snapshot) if id == prompt => {
                                local_ready = true;
                                ctx = *snapshot;
                                session.warm(&ctx);
                            }
                            Work::Personal(id, p) if id == prompt => profile = p,
                            Work::Git(id, git) if id == prompt => ctx.sources.git = git,
                            Work::Project(id, project) if id == prompt => {
                                ctx.sources.project = project
                            }
                            Work::Paths(id, name, catalog) if id == prompt => {
                                dirs.insert(name, Some(catalog));
                            }
                            Work::Ready(id) if id == prompt => {
                                ready = true;
                                if sent.is_some() || looked_up || fallback.is_none() {
                                    continue;
                                }
                            }
                            Work::History(epoch, id, suffix)
                                if epoch == prompt
                                    && edit.as_ref().is_some_and(|(active, _)| *active == id)
                                    && sent.is_none() =>
                            {
                                history = Some(suffix);
                            }
                            _ => continue,
                        }
                        let Some((id, line)) = &edit else { continue };
                        let stale = || current.load(Ordering::Relaxed) != *id;
                        if stale() || (!compact && !local_ready) {
                            continue;
                        }
                        let mut waiting = false;
                        if paths {
                            ctx.sources.nested = if let Some(dir) = files::parent_query(line) {
                                if !dirs.contains_key(dir) && dirs.len() < 8 {
                                    dirs.insert(dir.to_owned(), None);
                                    let _ = probe.send(Request::Directory(prompt, dir.to_owned()));
                                }
                                waiting = matches!(dirs.get(dir), Some(None));
                                dirs.get(dir).cloned().flatten().unwrap_or_default()
                            } else {
                                Arc::default()
                            };
                        }
                        // A late snapshot may improve an outstanding edit. Reuse
                        // its generation, so the very next key invalidates it.
                        let result = history.or_else(|| profile.predict(line)).or_else(|| {
                            if supplemental || sent.is_some() {
                                // Keep the same recent-history precedence as
                                // Session::predict even when metadata is late.
                                if line.len() >= 8 && ctx.matches(line).take(2).count() == 1 {
                                    None
                                } else {
                                    ctx.sources.predict(&ctx, line)
                                }
                            } else {
                                session.predict_with_fallback_gate(&ctx, line, stale, || {
                                    // Fish often sends several edits for one burst. A
                                    // decode already in progress cannot stop mid-batch.
                                    // Only wait on a miss, outside the terminal relay.
                                    let until = Instant::now() + pause;
                                    while let Some(left) =
                                        until.checked_duration_since(Instant::now())
                                    {
                                        if stale() {
                                            return false;
                                        }
                                        thread::sleep(left.min(Duration::from_micros(100)));
                                    }
                                    !stale()
                                })
                            }
                        });
                        if result.is_none()
                            && sent.is_none()
                            && ready
                            && !waiting
                            && !looked_up
                            && let Some(search) = &fallback
                            && !stale()
                        {
                            looked_up = true;
                            search.miss(prompt, *id, line);
                        }
                        if let Some(suffix) = result
                            && !stale()
                            && sent.as_ref() != Some(&suffix)
                        {
                            sent = Some(suffix.clone());
                            out.send(Prediction {
                                id: *id,
                                line: line.clone(),
                                suffix,
                            })?;
                            notify.write_all(&[1])?;
                        }
                    }
                    Ok(())
                };
                if run().is_err() {
                    eprintln!(
                        "\r\nllmfish: local inference stopped. Exit to return to normal Fish.\r"
                    );
                }
            })?;
        Ok(Self {
            handle: Some(handle),
            context_handle: Some(context_handle),
            generation,
            epoch,
            tx,
            context,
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
        let id = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let prompt = Arc::new(p);
        let _ = self.tx.send(Work::Begin(id, prompt.clone()));
        let _ = self.context.send(Request::Prompt(id, prompt));
    }
    pub fn learn(&self, line: &str) {
        let _ = self.context.send(Request::Learn(line.to_owned()));
    }
    pub fn edit(&self, line: &str) {
        let _ = self.tx.send(Work::Edit(self.id(), line.to_owned()));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
        self.epoch.fetch_add(1, Ordering::AcqRel);
        let _ = self.context.send(Request::Stop);
        let _ = self.tx.send(Work::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.context_handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llmfish::sources::Kind;
    use std::time::Duration;

    #[test]
    fn late_snapshots_only_update_the_current_prompt_and_edit() {
        let worker = Worker::start(Backend::Compact).unwrap();
        let catalog = |name| {
            let mut c = Catalog::default();
            c.add(Kind::NpmScript, name);
            Arc::new(c)
        };
        for id in [1, 2] {
            let p = Prompt {
                cwd: ".".into(),
                history: vec![],
                screen: String::new(),
                status: "0".into(),
                seed: None,
            };
            worker.tx.send(Work::Begin(id, Arc::new(p))).unwrap();
        }
        worker.edit("npm run quartz-");
        worker
            .tx
            .send(Work::Project(1, catalog("quartz-obsolete")))
            .unwrap();
        worker
            .tx
            .send(Work::Project(2, catalog("quartz-current")))
            .unwrap();
        let next = || worker.results.recv_timeout(Duration::from_secs(2)).unwrap();
        loop {
            let suffix = next().suffix;
            assert_ne!(suffix, "obsolete");
            if suffix == "current" {
                break;
            }
        }
        worker.cancel();
        worker
            .tx
            .send(Work::Project(2, catalog("quartz-late")))
            .unwrap();
        worker.edit("npm run quartz-l");
        let p = next();
        assert_eq!(p.id, worker.id());
        assert_eq!(p.suffix, "ate");
    }
}

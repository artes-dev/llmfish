//! Own all potentially blocking context work here. Never wait for a file
//! or a subprocess on the relay or prediction threads.
use crate::{
    profile::Profile,
    worker::{Prompt, Work},
};
use llmfish::{
    Context,
    sources::{files, git, history::History, project::Projects},
};
use std::{
    env,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

pub enum Request {
    Prompt(u64, Arc<Prompt>),
    Learn(String),
    Directory(u64, String),
    Stop,
}

pub fn enabled(name: &str) -> bool {
    env::var(name).as_deref() != Ok("0")
}

pub fn run(
    input: mpsc::Receiver<Request>,
    publish: mpsc::Sender<Work>,
    current: Arc<AtomicU64>,
    compact: bool,
) {
    let mut profile = if compact {
        Profile::local()
    } else {
        Profile::default()
    };
    let mut projects = Projects::default();
    let history = Arc::new(Mutex::new(History::default()));
    let cap = crate::history_limit();
    let mut cwd = PathBuf::new();
    let mut prompt_id = 0;
    let project_on = compact && enabled("LLMFISH_PROJECT");
    let git_on = compact && enabled("LLMFISH_GIT");
    let full = crate::full_history::enabled();
    while let Ok(request) = input.recv() {
        match request {
            Request::Stop => break,
            Request::Learn(command) => profile.learn(&command),
            Request::Directory(id, dir) => {
                if id == prompt_id && current.load(Ordering::Acquire) == id && cwd.is_absolute() {
                    let found = files::list(&cwd, &dir);
                    if publish.send(Work::Paths(id, dir, Arc::new(found))).is_err() {
                        break;
                    }
                }
            }
            Request::Prompt(id, p) => {
                let stale = || current.load(Ordering::Acquire) != id;
                if cap > 20
                    && compact
                    && let Ok(mut index) = history.lock()
                {
                    index.refresh(&p.history, p.seed.as_ref().map(|s| s.older.as_slice()), cap);
                }
                // Even a superseded prompt establishes the directory for its
                // following successful command. Do not drop queued learning.
                let dir = if llmfish::context::valid_directory(&p.cwd) {
                    &p.cwd
                } else {
                    "."
                };
                profile.prepare(dir, &p.history);
                if stale() {
                    continue;
                }
                prompt_id = id;
                cwd = PathBuf::from(dir);
                let mut ctx = Context::new(dir, &p.history, &p.screen, &p.status);
                if cap > 20 && compact {
                    ctx.sources.history = Some(history.clone());
                }
                if stale() {
                    continue;
                }
                if publish.send(Work::Local(id, Box::new(ctx))).is_err() {
                    break;
                }
                if profile.enabled() {
                    profile.read();
                    if publish
                        .send(Work::Personal(id, Box::new(profile.clone())))
                        .is_err()
                    {
                        break;
                    }
                }
                if project_on && cwd.is_absolute() && !stale() {
                    let project = projects.load(&cwd);
                    if publish.send(Work::Project(id, Arc::new(project))).is_err() {
                        break;
                    }
                }
                if git_on && cwd.is_absolute() && !stale() {
                    let git = git::inspect(&cwd, &stale);
                    if publish.send(Work::Git(id, Arc::new(git))).is_err() {
                        break;
                    }
                }
                if full && !stale() && publish.send(Work::Ready(id)).is_err() {
                    break;
                }
            }
        }
    }
}

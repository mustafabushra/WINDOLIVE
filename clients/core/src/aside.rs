//! Reading and pressing a window's controls on a thread of their own.
//!
//! A program that is busy or hung answers UI Automation late or never. Read
//! in the session's loop, one such window held everything: no command, no
//! answer and no stop was handled until it answered (0.9.18, 24 to 84 s a
//! turn). Here the loop asks and goes on; the answer is picked up when it is
//! there, and what nobody waits for any more is dropped.
//!
//! What was asked but not begun can still be taken back (`give_up`): a press
//! that waited behind a slow window never runs after the person was told that
//! it did not.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::backend::{APP_BUSY, APP_SLOW, Accessibility, Asked, AxAction, AxAsk, AxSaid};
use crate::privacy::{AxNode, TargetBinding};
use crate::protocol::AxElement;

/// The longest anyone waits for one answer. The reader's own limits are
/// shorter, so mostly it says itself what happened.
pub const AX_WAIT: Duration = Duration::from_secs(4);

const WAITS: u8 = 0;
const RUNS: u8 = 1;
const GIVEN_UP: u8 = 2;

struct Job {
    id: u64,
    what: AxAsk,
    state: Arc<AtomicU8>,
}

struct Open {
    id: u64,
    state: Arc<AtomicU8>,
}

/// What the loop reads itself: plain window lists, which ask no program.
pub struct Near {
    pub front: fn() -> Option<TargetBinding>,
    pub open_windows: fn() -> Vec<(String, String, bool)>,
    /// The program's name, for the log on this PC.
    pub app: fn(TargetBinding) -> Option<String>,
}

pub struct Aside {
    near: Near,
    to: Sender<Job>,
    from: Receiver<(u64, AxSaid)>,
    ids: u64,
    /// Asked and not answered, oldest first.
    open: VecDeque<Open>,
    /// Answers not handed over yet.
    got: VecDeque<(u64, AxSaid)>,
}

fn refuse(what: &AxAsk, why: &str) -> AxSaid {
    match what {
        AxAsk::Tree { .. } => AxSaid::Tree(Err(why.into())),
        AxAsk::Act { .. } => AxSaid::Act(Err(why.into())),
    }
}

impl Aside {
    /// `make` builds the real reader on the new thread, which keeps it.
    pub fn new(
        make: impl FnOnce() -> Result<Box<dyn Accessibility>, String> + Send + 'static,
        near: Near,
    ) -> Result<Aside, String> {
        let (to, jobs) = channel::<Job>();
        let (say, from) = channel();
        let (up, ready) = channel();
        std::thread::Builder::new()
            .name("controls".into())
            .spawn(move || {
                let mut ax = match make() {
                    Ok(ax) => ax,
                    Err(e) => {
                        let _ = up.send(Err(e));
                        return;
                    }
                };
                let _ = up.send(Ok(()));
                while let Ok(job) = jobs.recv() {
                    if job
                        .state
                        .compare_exchange(WAITS, RUNS, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        continue; // taken back before it began
                    }
                    if say.send((job.id, ax.run(job.what))).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("controls: {e}"))?;
        ready.recv().map_err(|_| "controls: the reader ended".to_string())??;
        Ok(Aside {
            near,
            to,
            from,
            ids: 0,
            open: VecDeque::new(),
            got: VecDeque::new(),
        })
    }

    /// Keep an answer, unless nobody waits for it any more.
    fn keep(&mut self, id: u64, said: AxSaid) {
        let at = self.open.iter().position(|o| o.id == id);
        if at
            .and_then(|i| self.open.remove(i))
            .is_some_and(|o| o.state.load(Ordering::SeqCst) != GIVEN_UP)
        {
            self.got.push_back((id, said));
        }
    }

    /// Ask and wait, for whoever cannot do anything meanwhile.
    fn wait(&mut self, what: AxAsk) -> AxSaid {
        let slow = refuse(&what, APP_SLOW);
        let busy = refuse(&what, APP_BUSY);
        let id = match self.ask(what) {
            Asked::Now(said) => return said,
            Asked::Later(id) => id,
        };
        let end = Instant::now() + AX_WAIT;
        while let Ok((of, said)) = self.from.recv_timeout(end.saturating_duration_since(Instant::now())) {
            self.keep(of, said);
            if of == id
                && let Some((_, said)) = self.got.pop_back()
            {
                return said;
            }
        }
        if self.give_up(id) { slow } else { busy }
    }
}

impl Accessibility for Aside {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        match self.wait(AxAsk::Tree { target, region, frame }) {
            AxSaid::Tree(tree) => tree,
            AxSaid::Act(_) => Err(APP_SLOW.into()),
        }
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let what = AxAsk::Act {
            target,
            element: Box::new(element.clone()),
            action: action.clone(),
        };
        match self.wait(what) {
            AxSaid::Act(done) => done,
            AxSaid::Tree(_) => Err(APP_SLOW.into()),
        }
    }

    fn front(&mut self) -> Option<TargetBinding> {
        (self.near.front)()
    }

    fn open_windows(&mut self) -> Vec<(String, String, bool)> {
        (self.near.open_windows)()
    }

    fn app(&mut self, target: TargetBinding) -> Option<String> {
        (self.near.app)(target)
    }

    fn ask(&mut self, what: AxAsk) -> Asked {
        while let Ok((id, said)) = self.from.try_recv() {
            self.keep(id, said);
        }
        // The thread is still held by something nobody waits for any more:
        // more work behind it would only wait too.
        if self
            .open
            .front()
            .is_some_and(|o| o.state.load(Ordering::SeqCst) == GIVEN_UP)
        {
            return Asked::Now(refuse(&what, APP_BUSY));
        }
        self.ids += 1;
        let state = Arc::new(AtomicU8::new(WAITS));
        let job = Job {
            id: self.ids,
            what,
            state: state.clone(),
        };
        if let Err(back) = self.to.send(job) {
            return Asked::Now(refuse(&back.0.what, "controls: the reader ended"));
        }
        self.open.push_back(Open { id: self.ids, state });
        Asked::Later(self.ids)
    }

    fn said(&mut self) -> Option<(u64, AxSaid)> {
        while let Ok((id, said)) = self.from.try_recv() {
            self.keep(id, said);
        }
        self.got.pop_front()
    }

    fn give_up(&mut self, id: u64) -> bool {
        let Some(i) = self.open.iter().position(|o| o.id == id) else {
            return true; // answered meanwhile
        };
        let begun = self.open[i].state.swap(GIVEN_UP, Ordering::SeqCst) == RUNS;
        if !begun {
            self.open.remove(i); // the thread passes over it
        }
        begun
    }
}

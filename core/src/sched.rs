//! Schemaläggare för bakgrundsjobb (SPEC 4.6).
//! - Prioritet 0 (bilden som visas) till 6 (skärpeanalys), FIFO inom samma prioritet.
//! - En uppgift per nyckel: samma nyckel igen höjer bara prioriteten om den nya är högre.
//! - Köade uppgifter kan avbrytas (t.ex. P0/P1 för bilder användaren har bläddrat förbi).
//! - Läsningar från samma enhet går en i taget via `Io::read` (kortläsare vill läsa sekventiellt);
//!   CPU-arbetet efteråt körs parallellt på kärnor − 1 trådar.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

pub type Prio = u8;
pub const P_VISIBLE: Prio = 0;
pub const P_NEIGHBOR: Prio = 1;
pub const P_THUMBS: Prio = 2;
pub const P_IMPORT: Prio = 3;
pub const P_BACKGROUND: Prio = 4;
pub const P_SHARPNESS: Prio = 6;

type Job = Box<dyn FnOnce(&Io) + Send>;

struct Queued {
    prio: Prio,
    seq: u64,
    device: Option<String>,
    job: Job,
}

#[derive(Default)]
struct State {
    order: BTreeMap<(Prio, u64), String>,
    tasks: HashMap<String, Queued>,
    running: HashSet<String>,
    /// Hur många av de pågående som är bakgrundsjobb, och hur många det får vara.
    background: usize,
    max_background: usize,
    seq: u64,
    shutdown: bool,
}

impl State {
    fn promote(&mut self, key: &str, prio: Prio) {
        let Some(q) = self.tasks.get_mut(key) else { return };
        if prio < q.prio {
            self.order.remove(&(q.prio, q.seq));
            self.order.insert((prio, q.seq), key.to_string());
            q.prio = prio;
        }
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    idle: Condvar,
    devices: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// Ges till varje uppgift: lås för enhetens läsningar.
pub struct Io {
    lock: Option<Arc<Mutex<()>>>,
}

impl Io {
    /// Utan enhetslås, för anrop utanför schemaläggaren.
    pub fn none() -> Io {
        Io { lock: None }
    }

    /// Kör `f` med enhetens lås, så att bara en uppgift i taget läser från samma enhet.
    pub fn read<T>(&self, f: impl FnOnce() -> T) -> T {
        match &self.lock {
            Some(l) => {
                let _g = l.lock().unwrap_or_else(|e| e.into_inner());
                f()
            }
            None => f(),
        }
    }
}

pub struct Scheduler {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl Scheduler {
    pub fn new(threads: usize) -> Self {
        // Tre arbetare hålls lediga för det man tittar på, så att en analys i bakgrunden inte fördröjer bildbytet.
        let state = State { max_background: threads.saturating_sub(3).max(1), ..State::default() };
        let shared = Arc::new(Shared { state: Mutex::new(state), wake: Condvar::new(), idle: Condvar::new(), devices: Mutex::default() });
        let workers = (0..threads.max(1))
            .map(|_| {
                let s = shared.clone();
                std::thread::spawn(move || worker(&s))
            })
            .collect();
        Scheduler { shared, workers }
    }

    /// Kärnor − 1, minst 1.
    pub fn default_threads() -> usize {
        std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(1).max(1)
    }

    /// Lägger till en uppgift. Returnerar false om nyckeln redan är köad (då höjs ev. prioriteten) eller körs.
    pub fn submit(&self, key: &str, prio: Prio, device: Option<&str>, job: impl FnOnce(&Io) + Send + 'static) -> bool {
        let mut st = self.shared.state.lock().unwrap();
        if st.running.contains(key) {
            return false;
        }
        if st.tasks.contains_key(key) {
            st.promote(key, prio);
            return false;
        }
        st.seq += 1;
        let seq = st.seq;
        st.order.insert((prio, seq), key.to_string());
        st.tasks.insert(key.to_string(), Queued { prio, seq, device: device.map(str::to_string), job: Box::new(job) });
        self.shared.wake.notify_one();
        true
    }

    /// Höjer prioriteten för en köad uppgift. Skapar aldrig en uppgift.
    pub(crate) fn promote(&self, key: &str, prio: Prio) {
        self.shared.state.lock().unwrap().promote(key, prio);
    }

    /// Avbryter köade uppgifter där `drop(nyckel, prioritet)` är sant. Pågående uppgifter körs klart.
    pub fn cancel_where(&self, mut drop: impl FnMut(&str, Prio) -> bool) -> usize {
        let mut st = self.shared.state.lock().unwrap();
        let gone: Vec<(Prio, u64, String)> = st.order.iter().filter(|((p, _), k)| drop(k, *p)).map(|((p, s), k)| (*p, *s, k.clone())).collect();
        for (p, s, k) in &gone {
            st.order.remove(&(*p, *s));
            st.tasks.remove(k);
        }
        if st.order.is_empty() && st.running.is_empty() {
            self.shared.idle.notify_all();
        }
        gone.len()
    }

    pub fn queued(&self) -> usize {
        self.shared.state.lock().unwrap().order.len()
    }

    /// Väntar tills kön är tom och inget körs.
    pub fn wait_idle(&self) {
        let mut st = self.shared.state.lock().unwrap();
        while !(st.order.is_empty() && st.running.is_empty()) {
            st = self.shared.idle.wait(st).unwrap();
        }
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        {
            let mut st = self.shared.state.lock().unwrap();
            st.shutdown = true;
            st.order.clear();
            st.tasks.clear();
        }
        self.shared.wake.notify_all();
        for w in self.workers.drain(..) {
            w.join().ok();
        }
    }
}

fn worker(s: &Shared) {
    loop {
        let (key, q) = {
            let mut st = s.state.lock().unwrap();
            loop {
                if st.shutdown {
                    return;
                }
                // Kön är sorterad efter prioritet: står ett bakgrundsjobb först finns inget brådskare.
                let full = st.background >= st.max_background;
                if st.order.first_key_value().is_some_and(|((p, _), _)| !(full && *p >= P_BACKGROUND)) {
                    let (_, key) = st.order.pop_first().unwrap();
                    let q = st.tasks.remove(&key).unwrap();
                    st.running.insert(key.clone());
                    st.background += usize::from(q.prio >= P_BACKGROUND);
                    break (key, q);
                }
                st = s.wake.wait(st).unwrap();
            }
        };
        let io = Io { lock: q.device.as_ref().map(|d| s.devices.lock().unwrap().entry(d.clone()).or_default().clone()) };
        // En uppgift som får panik får inte ta ner arbetaren eller lämna nyckeln som "körs" för alltid.
        let (job, q_prio) = (q.job, q.prio);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&io)));
        let mut st = s.state.lock().unwrap();
        st.running.remove(&key);
        st.background -= usize::from(q_prio >= P_BACKGROUND);
        if st.order.is_empty() && st.running.is_empty() {
            s.idle.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Bakgrundsjobb (analys) får inte ta alla arbetare: det man tittar på ska kunna börja direkt.
    #[test]
    fn background_jobs_leave_workers_for_the_viewer() {
        let s = Scheduler::new(4);
        let (release, wait) = mpsc::channel::<()>();
        let wait = Arc::new(Mutex::new(wait));
        let (started, seen) = mpsc::channel();
        for i in 0..8 {
            let (wait, started) = (wait.clone(), started.clone());
            s.submit(&format!("bg{i}"), P_SHARPNESS, None, move |_| {
                started.send("bakgrund").unwrap();
                let _ = wait.lock().unwrap().recv();
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        s.submit("visad", P_VISIBLE, None, move |_| started.send("visad").unwrap());
        let order: Vec<&str> = std::iter::from_fn(|| seen.recv_timeout(std::time::Duration::from_secs(1)).ok()).collect();
        assert_eq!(order, ["bakgrund", "visad"], "en bakgrundsarbetare av fyra, och den visade går före");
        drop(release);
        s.wait_idle();
    }

    /// En arbetare som hålls upptagen tills `release` skickas, så att kön kan byggas upp deterministiskt.
    fn blocked() -> (Scheduler, mpsc::Sender<()>, Arc<Mutex<Vec<String>>>) {
        let s = Scheduler::new(1);
        let (tx, rx) = mpsc::channel::<()>();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        s.submit("block", 0, None, move |_| {
            started_tx.send(()).unwrap();
            rx.recv().ok();
        });
        started_rx.recv().unwrap();
        (s, tx, Arc::new(Mutex::new(vec![])))
    }

    fn push(s: &Scheduler, log: &Arc<Mutex<Vec<String>>>, key: &str, prio: Prio) -> bool {
        let (l, k) = (log.clone(), key.to_string());
        s.submit(key, prio, None, move |_| l.lock().unwrap().push(k))
    }

    #[test]
    fn runs_by_priority_then_fifo_with_dedup_raise_and_cancel() {
        let (s, release, log) = blocked();
        assert!(push(&s, &log, "bg1", 4));
        assert!(push(&s, &log, "thumb1", 2));
        assert!(push(&s, &log, "bg2", 4));
        assert!(push(&s, &log, "thumb2", 2));
        assert!(!push(&s, &log, "bg2", 6), "samma nyckel ska inte köas två gånger");
        assert!(!push(&s, &log, "bg2", 0), "högre prioritet ska flytta fram den köade uppgiften");
        let queued = s.queued();
        s.promote("not-queued", P_VISIBLE);
        assert_eq!(s.queued(), queued, "att höja prioriteten ska inte skapa en uppgift");
        assert!(push(&s, &log, "old-neighbor", 1));
        assert_eq!(s.cancel_where(|k, p| p == 1 && k.starts_with("old")), 1);
        release.send(()).unwrap();
        s.wait_idle();
        assert_eq!(*log.lock().unwrap(), ["bg2", "thumb1", "thumb2", "bg1"]);
    }

    #[test]
    fn reads_on_same_device_never_overlap_but_cpu_work_does() {
        let s = Scheduler::new(4);
        let active = Arc::new(Mutex::new((0usize, 0usize))); // (pågående läsningar, högsta samtidiga)
        for i in 0..12 {
            let a = active.clone();
            s.submit(&format!("t{i}"), 2, Some("kort-A"), move |io| {
                io.read(|| {
                    let mut g = a.lock().unwrap();
                    g.0 += 1;
                    g.1 = g.1.max(g.0);
                    drop(g);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    a.lock().unwrap().0 -= 1;
                });
            });
        }
        s.wait_idle();
        assert_eq!(active.lock().unwrap().1, 1);
    }

    #[test]
    fn panicking_task_does_not_stop_the_scheduler() {
        let s = Scheduler::new(1);
        s.submit("boom", 0, None, |_| panic!("avsiktligt"));
        let ok = Arc::new(Mutex::new(false));
        let o = ok.clone();
        s.submit("after", 0, None, move |_| *o.lock().unwrap() = true);
        s.wait_idle();
        assert!(*ok.lock().unwrap());
    }
}

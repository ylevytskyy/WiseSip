//! Name lookups. The system looks a name up on a thread that nothing can stop, and that may not
//! return for a long time; what waits for it can be given up, and the thread cannot.

use std::{
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Semaphore, SemaphorePermit, watch},
    task::JoinSet,
};

/// How many names are looked up at once, in the whole process: a name's lookup takes a place
/// until its thread has ended. Another name waits for a place (and gives up the wait when its
/// future is dropped). These are the servers of the accounts that a program has, and a lookup
/// that hangs holds its place for as long as the system takes (its own timeout, tens of
/// seconds), so a few more than any program has accounts are enough.
const MAX_PENDING: usize = 16;

/// A lookup that has run for longer than this is not joined by a new asker. The system answers
/// in well under a second when it answers at all, and the next try of a resolver comes after
/// 1 to 5 s: past 3 s the lookup is probably stuck on a server or a network that is gone (a
/// network change), and its late error is not the answer that a lookup of its own would get.
const JOIN_WITHIN: Duration = Duration::from_secs(3);

/// How many lookups of one name and port run at once: the old one that hangs, and the one that
/// was started when it was too old to join.
const PER_NAME: usize = 2;

/// What a lookup found; an error as its kind and words, so that every asker can have one.
type Found = Result<Vec<SocketAddr>, (io::ErrorKind, String)>;

/// The answer to come of a lookup that runs.
type Answer = watch::Receiver<Option<Found>>;

/// A lookup that runs, by its own id: its name can be asked for again while it runs.
struct Running {
    id: u64,
    name: String,
    port: u16,
    started: Instant,
    answer: Answer,
}

#[derive(Default)]
struct Table {
    next_id: u64,
    running: Vec<Running>,
}

struct Lookups {
    table: Mutex<Table>,
    /// The places: one for each lookup that runs.
    places: Semaphore,
    join_within: Duration,
    /// How many askers wait for a place (test observation).
    #[cfg(test)]
    waiting: std::sync::atomic::AtomicUsize,
    /// A lookup that has told its answer waits here before it goes on (test hook).
    #[cfg(test)]
    after_answer: Mutex<Option<std::sync::Arc<hooks::Hung>>>,
}

static LOOKUPS: Lookups = Lookups::new(MAX_PENDING, JOIN_WITHIN);

/// What an asker is to do: wait for these answers, or wait for a place to start a lookup.
enum Next {
    Answers(Vec<Answer>),
    /// A place is needed to start a lookup; the old lookup of the name that runs meanwhile, if
    /// there is one, may still give the answer.
    Place(Vec<Answer>),
}

/// The addresses of host, as the system's resolver finds them; an IP address is not looked up.
///
/// The system does this on a thread that nothing can stop. Waiting for it can be given up, by
/// dropping the future, and that is all: the thread goes on until the system is done. It is a
/// thread of its own and not one of the runtime's blocking pool, which a runtime that is dropped
/// waits for. A name that is asked for again while its thread runs shares it, unless it has run
/// for [`JOIN_WITHIN`]: then the asker starts a lookup of its own, and when two run already
/// (both old) it waits for both and takes the first that finds the name. No more than
/// [`MAX_PENDING`] threads run at once, and an asker that finds none free waits for one. So
/// a dial and a hang-up that repeat during a lookup that hangs do not pile up threads: two for
/// the name, and 16 in all.
///
/// What stays. An asker that has joined a lookup keeps waiting for it, also after it has become
/// old, and can get its late error. An asker that waits for a place has the answer of the old
/// lookup of its name that ran when it began to wait, and of no other: it does not see a lookup
/// of its name that another asker starts later, until it has its place and looks again. The age
/// of a lookup is read from the monotonic clock, which may not count the time that the machine
/// is asleep.
pub(crate) async fn lookup(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    LOOKUPS.lookup(host, port).await
}

/// How many askers of the whole process wait for a place (test observation).
#[cfg(test)]
pub(crate) fn waiting_now() -> usize {
    LOOKUPS.waiting.load(std::sync::atomic::Ordering::SeqCst)
}

/// How many lookups of the whole process run (test observation).
#[cfg(test)]
pub(crate) fn running_now() -> usize {
    LOOKUPS.running()
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lookups {
    const fn new(most: usize, join_within: Duration) -> Lookups {
        Lookups {
            table: Mutex::new(Table {
                next_id: 0,
                running: Vec::new(),
            }),
            places: Semaphore::const_new(most),
            join_within,
            #[cfg(test)]
            waiting: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            after_answer: Mutex::new(None),
        }
    }

    /// Make every lookup that runs older by this much (test observation).
    #[cfg(test)]
    fn backdate(&self, by: Duration) {
        for lookup in &mut locked(&self.table).running {
            lookup.started = lookup
                .started
                .checked_sub(by)
                .expect("a clock far enough on");
        }
    }

    /// How many askers wait for a place (test observation).
    #[cfg(test)]
    fn waiting(&self) -> usize {
        self.waiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// How many lookups run (test observation).
    #[cfg(test)]
    fn running(&self) -> usize {
        locked(&self.table).running.len()
    }

    /// Tell the answer to whoever waits for it.
    fn tell(&self, told: &watch::Sender<Option<Found>>, found: Found) {
        told.send_replace(Some(found));
        #[cfg(test)]
        {
            let pause = locked(&self.after_answer).clone();
            if let Some(pause) = pause {
                pause.wait();
            }
        }
    }

    async fn lookup(&'static self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        let mut place = None;
        let answers = loop {
            match self.join_or_start(host, port, place.take())? {
                Next::Answers(answers) => break answers,
                // Looked at again when a place is there: a lookup of the name may run by then.
                // Until then the old lookup of the name may find it, and is then the answer
                // (its place may go to an asker that came before); when it ends with an error
                // the wait goes on, with the same turn.
                Next::Place(old) => {
                    let has_old = !old.is_empty();
                    tokio::select! {
                        biased;
                        Ok(found) = first_found(old), if has_old => return Ok(found),
                        free = self.wait_for_a_place() => place = Some(free?),
                    }
                }
            }
        };
        first_found(answers).await
    }

    async fn wait_for_a_place(&'static self) -> io::Result<SemaphorePermit<'static>> {
        #[cfg(test)]
        let _waiting = Waiting::begin(&self.waiting);
        self.places
            .acquire()
            .await
            .map_err(|_| io::Error::other("the places for lookups are gone"))
    }

    /// What the asker of host is to wait for: a lookup that runs and is not old, else both
    /// that run, else the lookup that is started now with its place; with no place, to wait
    /// for one.
    fn join_or_start(
        &'static self,
        host: &str,
        port: u16,
        place: Option<SemaphorePermit<'static>>,
    ) -> io::Result<Next> {
        let mut table = locked(&self.table);
        let mut same: Vec<&Running> = table
            .running
            .iter()
            .filter(|r| r.name == host && r.port == port)
            .collect();
        // The newest first.
        same.sort_by_key(|r| std::cmp::Reverse(r.started));
        if let Some(newest) = same.first()
            && newest.started.elapsed() < self.join_within
        {
            return Ok(Next::Answers(vec![newest.answer.clone()]));
        }
        if same.len() >= PER_NAME {
            return Ok(Next::Answers(
                same.iter().map(|r| r.answer.clone()).collect(),
            ));
        }
        let Some(place) = place else {
            return Ok(Next::Place(same.iter().map(|r| r.answer.clone()).collect()));
        };
        let (told, answer) = watch::channel(None);
        let id = table.next_id;
        table.next_id += 1;
        table.running.push(Running {
            id,
            name: host.to_string(),
            port,
            started: Instant::now(),
            answer: answer.clone(),
        });
        let name = host.to_string();
        let thread = std::thread::Builder::new()
            .name("wisesip-lookup".into())
            .spawn(move || {
                // Whatever ends the thread, its entry is gone, and its place is free.
                let free = Free(self, id);
                let found = system_lookup(&name, port).map_err(|e| (e.kind(), e.to_string()));
                // Before the answer: whoever asks again on an error does not find this one.
                drop(free);
                self.tell(&told, found);
                drop(place);
            });
        if let Err(e) = thread {
            table.running.pop();
            return Err(e);
        }
        Ok(Next::Answers(vec![answer]))
    }
}

/// The addresses from the first of these lookups that finds the name; when every one ends with
/// an error, the error of the first to end.
async fn first_found(mut answers: Vec<Answer>) -> io::Result<Vec<SocketAddr>> {
    let found = if answers.len() == 1 {
        settled(answers.remove(0)).await
    } else {
        let mut set = JoinSet::new();
        for answer in answers {
            set.spawn(settled(answer));
        }
        let mut first_error = None;
        let mut found = None;
        while let Some(done) = set.join_next().await {
            match done {
                Ok(Ok(addresses)) => {
                    found = Some(Ok(addresses));
                    break;
                }
                Ok(Err(error)) => {
                    first_error.get_or_insert(error);
                }
                Err(_) => {}
            }
        }
        found.unwrap_or_else(|| {
            Err(first_error.unwrap_or((io::ErrorKind::Other, "no lookup ended".to_string())))
        })
    };
    found.map_err(|(kind, why)| io::Error::new(kind, why))
}

/// What one lookup came to; a thread that ended without an answer (it panicked) is an error.
async fn settled(mut answer: Answer) -> Found {
    let ended = || {
        (
            io::ErrorKind::Other,
            "the lookup ended without an answer".to_string(),
        )
    };
    match answer.wait_for(Option::is_some).await {
        Ok(found) => found.clone().unwrap_or_else(|| Err(ended())),
        Err(_) => Err(ended()),
    }
}

/// The entry of a lookup that has ended is gone, by its id: its name may run again.
struct Free(&'static Lookups, u64);

impl Drop for Free {
    fn drop(&mut self) {
        locked(&self.0.table).running.retain(|r| r.id != self.1);
    }
}

/// An asker that waits for a place, counted while it does (test observation).
#[cfg(test)]
struct Waiting<'a>(&'a std::sync::atomic::AtomicUsize);

#[cfg(test)]
impl<'a> Waiting<'a> {
    fn begin(count: &'a std::sync::atomic::AtomicUsize) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Waiting(count)
    }
}

#[cfg(test)]
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn system_lookup(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    #[cfg(test)]
    if let Some(hook) = hooks::of(host) {
        return hook();
    }
    (host, port).to_socket_addrs().map(Iterator::collect)
}

/// What a lookup of a name does instead of asking the system, for the names a test made up.
#[cfg(test)]
pub(crate) mod hooks {
    use std::{
        future::Future,
        io,
        net::SocketAddr,
        sync::{
            Arc, Condvar, Mutex, MutexGuard, PoisonError,
            atomic::{AtomicUsize, Ordering},
        },
        task::{Context, Poll, Waker},
    };

    pub(crate) type Hook = Arc<dyn Fn() -> io::Result<Vec<SocketAddr>> + Send + Sync>;

    static HOOKS: Mutex<Vec<(String, Hook)>> = Mutex::new(Vec::new());

    /// Held by every test that uses the lookups of the whole process: what one of them keeps
    /// running would be counted by the others.
    pub(crate) static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set(host: &str, hook: Hook) {
        locked(&HOOKS).push((host.to_string(), hook));
    }

    pub(super) fn of(host: &str) -> Option<Hook> {
        let hooks = locked(&HOOKS);
        hooks
            .iter()
            .find(|(name, _)| name == host)
            .map(|(_, h)| h.clone())
    }

    /// Poll a future once, with no one to wake: it is asked, and goes on being asked later.
    pub(crate) fn poll_once<F: Future + Unpin>(future: &mut F) -> Option<F::Output> {
        let mut context = Context::from_waker(Waker::noop());
        match std::pin::Pin::new(future).poll(&mut context) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        }
    }

    /// Ask once, and give up if there is no answer at once: what a hang-up does to a lookup.
    pub(crate) fn once<F: Future>(future: F) -> Option<F::Output> {
        let mut future = std::pin::pin!(future);
        let mut context = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        }
    }

    /// A lookup that does not end until it is opened, and counts how often it was asked.
    #[derive(Default)]
    pub(crate) struct Hung {
        open: Mutex<bool>,
        opened: Condvar,
        asked: AtomicUsize,
        started: tokio::sync::Notify,
    }

    impl Hung {
        pub(crate) fn wait(&self) {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.started.notify_waiters();
            let mut open = locked(&self.open);
            while !*open {
                open = self
                    .opened
                    .wait(open)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }

        pub(crate) fn open(&self) {
            *locked(&self.open) = true;
            self.opened.notify_all();
        }

        pub(crate) fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        /// Wait until it has been asked this many times.
        pub(crate) async fn asked_reaches(&self, times: usize) {
            loop {
                let started = self.started.notified();
                tokio::pin!(started);
                started.as_mut().enable();
                if self.asked() >= times {
                    return;
                }
                started.await;
            }
        }
    }

    /// Hung lookups, opened when the test ends, however it ends.
    pub(crate) struct Opening(pub(crate) Vec<Arc<Hung>>);

    impl Drop for Opening {
        fn drop(&mut self) {
            for hung in &self.0 {
                hung.open();
            }
        }
    }

    /// The hung lookup of a name that ends with these addresses once it is opened.
    pub(crate) fn hung(host: &str) -> Opening {
        let hung = Arc::new(Hung::default());
        let hook = hung.clone();
        set(
            host,
            Arc::new(move || {
                hook.wait();
                Ok(vec![SocketAddr::from(([127, 0, 0, 7], 5060))])
            }),
        );
        Opening(vec![hung])
    }
}

#[cfg(test)]
mod tests {
    use super::hooks::{self, Hung, Opening, SERIAL, hung, once, poll_once};
    use super::*;
    use std::{
        future::Future,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    const HOUR: Duration = Duration::from_secs(3600);

    fn instance(most: usize, join_within: Duration) -> &'static Lookups {
        Box::leak(Box::new(Lookups::new(most, join_within)))
    }

    fn addresses(last: u8) -> Vec<SocketAddr> {
        vec![SocketAddr::from(([127, 0, 0, last], 5060))]
    }

    /// A failure bound, not a wait that a test counts on.
    async fn within<T>(future: impl Future<Output = T>) -> T {
        let limit = Duration::from_secs(10);
        tokio::time::timeout(limit, future)
            .await
            .expect("within 10 s")
    }

    async fn until(wanted: impl Fn() -> bool) {
        within(async {
            while !wanted() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
    }

    #[tokio::test]
    async fn a_lookup_that_ends_gives_its_addresses_and_an_ip_address_is_not_looked_up() {
        let _serial = SERIAL.lock().await;
        hooks::set(
            "ends.lookup.test",
            Arc::new(|| Ok(vec![SocketAddr::from(([127, 0, 0, 9], 1))])),
        );
        let found = lookup("ends.lookup.test", 5060).await.unwrap();
        assert_eq!(found, [SocketAddr::from(([127, 0, 0, 9], 1))]);
        let ip = lookup("10.1.2.3", 5070).await.unwrap();
        assert_eq!(ip, [SocketAddr::from(([10, 1, 2, 3], 5070))]);
        hooks::set(
            "fails.lookup.test",
            Arc::new(|| Err(io::Error::new(io::ErrorKind::NotFound, "no such name"))),
        );
        let failed = lookup("fails.lookup.test", 5060).await.unwrap_err();
        assert_eq!(failed.kind(), io::ErrorKind::NotFound);
    }

    /// A runtime that is dropped waits for its blocking threads: a lookup that was given up and
    /// does not end must not be one of them.
    #[test]
    fn a_lookup_that_was_given_up_does_not_keep_its_runtime_from_shutting_down() {
        let _serial = SERIAL.blocking_lock();
        let hung = hung("shutdown.lookup.test");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(once(lookup("shutdown.lookup.test", 5060)).is_none());
            within(hung.0[0].asked_reaches(1)).await;
        });
        let (done, dropped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(runtime);
            let _ = done.send(());
        });
        let in_time = dropped.recv_timeout(Duration::from_secs(2));
        drop(hung);
        assert!(in_time.is_ok(), "the runtime waited for the lookup");
    }

    /// A dial and a hang-up that repeat during a lookup that hangs ask for one lookup, not one
    /// each: the threads that cannot be stopped do not pile up.
    #[tokio::test]
    async fn lookups_of_one_name_that_hangs_share_one_thread() {
        let hung = hung("same.lookup.test");
        let lookups = instance(16, HOUR);
        for _ in 0..50 {
            assert!(once(lookups.lookup("same.lookup.test", 5060)).is_none());
        }
        within(hung.0[0].asked_reaches(1)).await;
        assert_eq!(lookups.running(), 1);
        assert_eq!(hung.0[0].asked(), 1);
        // The one lookup ends: whoever asks then has its answer.
        hung.0[0].open();
        let found = within(lookups.lookup("same.lookup.test", 5060)).await;
        assert_eq!(found.unwrap(), addresses(7));
    }

    #[tokio::test]
    async fn the_same_name_at_another_port_is_another_lookup() {
        let hung = hung("ports.lookup.test");
        let lookups = instance(16, HOUR);
        assert!(once(lookups.lookup("ports.lookup.test", 5060)).is_none());
        assert!(once(lookups.lookup("ports.lookup.test", 5070)).is_none());
        within(hung.0[0].asked_reaches(2)).await;
        assert_eq!(lookups.running(), 2);
    }

    /// With every place taken the next name waits for one, and goes on when one is free. One
    /// that was given up while it waited takes no place and starts no thread.
    #[tokio::test]
    async fn a_name_that_finds_every_place_taken_waits_for_one() {
        let lookups = instance(3, HOUR);
        let taken: Vec<_> = (0..3)
            .map(|i| hung(&format!("full{i}.lookup.test")))
            .collect();
        for (i, one) in taken.iter().enumerate() {
            assert!(once(lookups.lookup(&format!("full{i}.lookup.test"), 5060)).is_none());
            within(one.0[0].asked_reaches(1)).await;
        }
        let waits = hung("waits.lookup.test");
        let given_up = hung("given-up.lookup.test");
        let waiting = tokio::spawn(lookups.lookup("waits.lookup.test", 5060));
        until(|| lookups.waiting() == 1).await;
        assert!(once(lookups.lookup("given-up.lookup.test", 5060)).is_none());
        assert_eq!(lookups.running(), 3);
        assert_eq!(waits.0[0].asked(), 0);
        // A place is free: the one that waits has it.
        taken[0].0[0].open();
        within(waits.0[0].asked_reaches(1)).await;
        waits.0[0].open();
        let found = within(waiting).await.unwrap();
        assert_eq!(found.unwrap(), addresses(7));
        for one in &taken {
            one.0[0].open();
        }
        until(|| lookups.running() == 0).await;
        assert_eq!(given_up.0[0].asked(), 0);
    }

    /// A lookup that the system has not answered for a while is not joined by a new asker, who
    /// would get its late error: it starts one of its own, at most one more for the name. When
    /// both are old an asker joins both and takes the first that finds the name.
    #[tokio::test]
    async fn a_new_asker_does_not_wait_for_an_old_lookup_and_does_not_get_its_late_error() {
        let (old, new) = (Arc::new(Hung::default()), Arc::new(Hung::default()));
        let calls = AtomicUsize::new(0);
        let (first, second) = (old.clone(), new.clone());
        hooks::set(
            "old.lookup.test",
            Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    first.wait();
                    Err(io::Error::new(io::ErrorKind::TimedOut, "the late error"))
                } else {
                    second.wait();
                    Ok(addresses(2))
                }
            }),
        );
        let _opening = Opening(vec![old.clone(), new.clone()]);
        // Whatever has run for any time is old.
        let lookups = instance(16, Duration::ZERO);
        assert!(once(lookups.lookup("old.lookup.test", 5060)).is_none());
        within(old.asked_reaches(1)).await;
        let mut asker = Box::pin(lookups.lookup("old.lookup.test", 5060));
        assert!(poll_once(&mut asker).is_none());
        within(new.asked_reaches(1)).await;
        assert_eq!(lookups.running(), 2);
        // Many more ask: no third thread.
        for _ in 0..50 {
            assert!(once(lookups.lookup("old.lookup.test", 5060)).is_none());
        }
        let mut both = Box::pin(lookups.lookup("old.lookup.test", 5060));
        assert!(poll_once(&mut both).is_none());
        assert_eq!(lookups.running(), 2);
        assert_eq!(old.asked() + new.asked(), 2);
        // The old one ends with its error: it does not reach the others.
        old.open();
        until(|| lookups.running() == 1).await;
        assert!(poll_once(&mut asker).is_none() && poll_once(&mut both).is_none());
        new.open();
        assert_eq!(within(asker).await.unwrap(), addresses(2));
        assert_eq!(within(both).await.unwrap(), addresses(2));
    }

    /// When both lookups are old, an asker takes the first that finds the name, the older too.
    #[tokio::test]
    async fn an_asker_that_joins_both_old_lookups_takes_the_first_that_finds_the_name() {
        let (older, newer) = (Arc::new(Hung::default()), Arc::new(Hung::default()));
        let calls = AtomicUsize::new(0);
        let (first, second) = (older.clone(), newer.clone());
        hooks::set(
            "both.lookup.test",
            Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    first.wait();
                    Ok(addresses(5))
                } else {
                    second.wait();
                    Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "the newer one fails",
                    ))
                }
            }),
        );
        let _opening = Opening(vec![older.clone(), newer.clone()]);
        let lookups = instance(16, Duration::ZERO);
        assert!(once(lookups.lookup("both.lookup.test", 5060)).is_none());
        within(older.asked_reaches(1)).await;
        let mut own = Box::pin(lookups.lookup("both.lookup.test", 5060));
        assert!(poll_once(&mut own).is_none());
        within(newer.asked_reaches(1)).await;
        let mut both = Box::pin(lookups.lookup("both.lookup.test", 5060));
        assert!(poll_once(&mut both).is_none());
        assert_eq!(lookups.running(), 2);
        // The newer one fails first: its own asker has that error, and the one that joined both
        // waits for the older.
        newer.open();
        until(|| lookups.running() == 1).await;
        assert!(within(&mut own).await.is_err());
        assert!(poll_once(&mut both).is_none());
        older.open();
        assert_eq!(within(both).await.unwrap(), addresses(5));
    }

    /// An asker that waits for a place, because the one lookup of its name is old, has the
    /// answer of that lookup when it comes, though the place that it frees goes to an asker that
    /// came before.
    #[tokio::test]
    async fn an_asker_that_waits_for_a_place_has_the_answer_of_the_old_lookup_of_its_name() {
        let lookups = instance(2, Duration::ZERO);
        let (mine, other) = (hung("mine.lookup.test"), hung("other.lookup.test"));
        let earlier = hung("earlier.lookup.test");
        for name in ["mine.lookup.test", "other.lookup.test"] {
            assert!(once(lookups.lookup(name, 5060)).is_none());
        }
        within(mine.0[0].asked_reaches(1)).await;
        within(other.0[0].asked_reaches(1)).await;
        // Every place is taken; one asker is in line, and then the asker of the old name.
        let first = tokio::spawn(lookups.lookup("earlier.lookup.test", 5060));
        until(|| lookups.waiting() == 1).await;
        let asker = tokio::spawn(lookups.lookup("mine.lookup.test", 5060));
        until(|| lookups.waiting() == 2).await;
        // The old lookup finds the name: its place goes to the first in line.
        mine.0[0].open();
        within(earlier.0[0].asked_reaches(1)).await;
        assert_eq!(within(asker).await.unwrap().unwrap(), addresses(7));
        earlier.0[0].open();
        other.0[0].open();
        assert!(within(first).await.unwrap().is_ok());
    }

    /// When the old lookup of its name ends with an error, the asker that waits for a place
    /// goes on waiting, and has its place and a lookup of its own.
    #[tokio::test]
    async fn an_error_of_the_old_lookup_does_not_end_the_wait_for_a_place() {
        let (old, new) = (Arc::new(Hung::default()), Arc::new(Hung::default()));
        let calls = AtomicUsize::new(0);
        let (first, second) = (old.clone(), new.clone());
        hooks::set(
            "errs.lookup.test",
            Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    first.wait();
                    Err(io::Error::new(io::ErrorKind::TimedOut, "the late error"))
                } else {
                    second.wait();
                    Ok(addresses(8))
                }
            }),
        );
        let _opening = Opening(vec![old.clone(), new.clone()]);
        let lookups = instance(1, Duration::ZERO);
        assert!(once(lookups.lookup("errs.lookup.test", 5060)).is_none());
        within(old.asked_reaches(1)).await;
        let asker = tokio::spawn(lookups.lookup("errs.lookup.test", 5060));
        until(|| lookups.waiting() == 1).await;
        old.open();
        within(new.asked_reaches(1)).await;
        new.open();
        assert_eq!(within(asker).await.unwrap().unwrap(), addresses(8));
    }

    /// Askers that have waited for a place and now have one after the other do not start more
    /// lookups of their name than it may have: the checks are made for them too.
    #[tokio::test]
    async fn askers_that_come_by_a_place_start_no_more_lookups_than_the_name_may_have() {
        for (join_within, lookups_of_the_name) in [(HOUR, 1), (Duration::ZERO, 2)] {
            let lookups = instance(3, join_within);
            let tag = lookups_of_the_name;
            let full: Vec<_> = (0..3)
                .map(|i| hung(&format!("fill{tag}-{i}.lookup.test")))
                .collect();
            for (i, one) in full.iter().enumerate() {
                let name = format!("fill{tag}-{i}.lookup.test");
                assert!(once(lookups.lookup(&name, 5060)).is_none());
                within(one.0[0].asked_reaches(1)).await;
            }
            let name: &'static str = Box::leak(format!("fourth{tag}.lookup.test").into_boxed_str());
            let fourth = hung(name);
            let askers: Vec<_> = (0..8)
                .map(|_| tokio::spawn(lookups.lookup(name, 5060)))
                .collect();
            until(|| lookups.waiting() == 8).await;
            for one in &full {
                one.0[0].open();
            }
            until(|| lookups.waiting() == 0).await;
            within(fourth.0[0].asked_reaches(lookups_of_the_name)).await;
            until(|| lookups.running() == lookups_of_the_name).await;
            assert_eq!(fourth.0[0].asked(), lookups_of_the_name);
            for one in &fourth.0 {
                one.open();
            }
            for asker in askers {
                assert!(within(asker).await.unwrap().is_ok());
            }
        }
    }

    #[test]
    fn a_lookup_older_than_three_seconds_is_not_joined() {
        assert_eq!(JOIN_WITHIN, Duration::from_secs(3));
        assert_eq!(LOOKUPS.join_within, Duration::from_secs(3));
    }

    /// Of an old and a recent lookup of one name the asker joins the recent one, and does not
    /// get what the old one finds.
    #[tokio::test]
    async fn of_an_old_and_a_recent_lookup_the_recent_one_is_joined() {
        let (old, recent) = (Arc::new(Hung::default()), Arc::new(Hung::default()));
        let calls = AtomicUsize::new(0);
        let (first, second) = (old.clone(), recent.clone());
        hooks::set(
            "order.lookup.test",
            Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    first.wait();
                    Ok(addresses(1))
                } else {
                    second.wait();
                    Ok(addresses(2))
                }
            }),
        );
        let _opening = Opening(vec![old.clone(), recent.clone()]);
        let lookups = instance(16, Duration::from_secs(10));
        assert!(once(lookups.lookup("order.lookup.test", 5060)).is_none());
        within(old.asked_reaches(1)).await;
        lookups.backdate(Duration::from_secs(60));
        assert!(once(lookups.lookup("order.lookup.test", 5060)).is_none());
        within(recent.asked_reaches(1)).await;
        let mut asker = Box::pin(lookups.lookup("order.lookup.test", 5060));
        assert!(poll_once(&mut asker).is_none());
        assert_eq!(lookups.running(), 2);
        old.open();
        until(|| lookups.running() == 1).await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(
            poll_once(&mut asker).is_none(),
            "it has the old lookup's answer"
        );
        recent.open();
        assert_eq!(within(asker).await.unwrap(), addresses(2));
    }

    /// The answer comes after the name is free: whoever asks again at once, on an error, does
    /// not get the old one. The thread is held right after it has told the answer.
    #[tokio::test]
    async fn asking_again_as_soon_as_an_error_has_come_gives_a_new_lookup() {
        let calls = AtomicUsize::new(0);
        hooks::set(
            "again.lookup.test",
            Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(io::Error::new(io::ErrorKind::NotFound, "the old error"))
                } else {
                    Ok(addresses(3))
                }
            }),
        );
        let lookups = instance(16, HOUR);
        let held = Opening(vec![Arc::new(Hung::default())]);
        *locked(&lookups.after_answer) = Some(held.0[0].clone());
        let failed = within(lookups.lookup("again.lookup.test", 5060)).await;
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::NotFound);
        // The thread of the first has told its answer, and waits.
        within(held.0[0].asked_reaches(1)).await;
        let found = within(lookups.lookup("again.lookup.test", 5060)).await;
        assert_eq!(found.unwrap(), addresses(3));
    }

    /// A lookup whose thread panics frees its name and its place.
    #[tokio::test]
    async fn a_lookup_that_panics_frees_its_name_and_its_place() {
        let calls = AtomicUsize::new(0);
        hooks::set(
            "panics.lookup.test",
            Arc::new(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("a lookup that panics (expected by the test)");
                }
                Ok(addresses(4))
            }),
        );
        let lookups = instance(1, HOUR);
        assert!(lookups.lookup("panics.lookup.test", 5060).await.is_err());
        until(|| lookups.running() == 0).await;
        let found = within(lookups.lookup("panics.lookup.test", 5060)).await;
        assert_eq!(found.unwrap(), addresses(4));
    }
}

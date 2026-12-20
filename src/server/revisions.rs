use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tiny_http::Request;

const TIMEOUT: Duration = Duration::from_secs(15);
const LIMIT: usize = 64;

enum Event {
    Subscribe(u64, Request),
    Changed,
}

#[derive(Clone)]
pub struct Revisions {
    current: Arc<AtomicU64>,
    events: mpsc::SyncSender<Event>,
}

impl Revisions {
    pub fn start() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let current = Arc::new(AtomicU64::new(now.as_millis() as u64));
        let (events, rx) = mpsc::sync_channel(LIMIT);
        let shared = current.clone();
        std::thread::spawn(move || listen(rx, &shared));
        Self { current, events }
    }

    pub fn get(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    pub fn publish(&self) {
        self.current.fetch_add(1, Ordering::Release);
        let _ = self.events.try_send(Event::Changed);
    }

    pub fn subscribe(&self, since: u64, req: Request) {
        match self.events.try_send(Event::Subscribe(since, req)) {
            Err(mpsc::TrySendError::Full(Event::Subscribe(_, req)))
            | Err(mpsc::TrySendError::Disconnected(Event::Subscribe(_, req))) => {
                reply(req, self.get());
            }
            _ => {}
        }
    }
}

fn reply(req: Request, revision: u64) {
    super::send_json(req, 200, revision.into());
}

fn listen(events: mpsc::Receiver<Event>, current: &AtomicU64) {
    let mut waiting: VecDeque<(Instant, Request)> = VecDeque::new();
    let mut revision = current.load(Ordering::Acquire);
    loop {
        let timeout = waiting.front().map_or(TIMEOUT, |(deadline, _)| {
            deadline.saturating_duration_since(Instant::now())
        });
        let event = events.recv_timeout(timeout);
        let latest = current.load(Ordering::Acquire);
        let now = Instant::now();
        while waiting
            .front()
            .is_some_and(|(at, _)| revision != latest || *at <= now)
        {
            let (_, req) = waiting.pop_front().unwrap();
            reply(req, latest);
        }
        revision = latest;
        match event {
            Ok(Event::Subscribe(since, req)) if since == latest && waiting.len() < LIMIT => {
                waiting.push_back((now + TIMEOUT, req));
            }
            Ok(Event::Subscribe(_, req)) => reply(req, latest),
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            _ => {}
        }
    }
}

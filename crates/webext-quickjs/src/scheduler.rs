use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

/// A single-threaded boxed future (`!Send`) scheduled onto a browser engine's main event loop.
pub type LocalBoxFuture = Pin<Box<dyn Future<Output = ()> + 'static>>;

/// Cooperative task spawner implemented by the host event loop (e.g. `glib::MainContext::spawn_local`
/// for GTK/WebKitGTK, `tokio::task::LocalSet::spawn_local`, or the built-in [`LocalTaskQueue`]).
pub trait LocalTaskSpawner {
    fn spawn_local(&self, fut: LocalBoxFuture);
}

/// Polls a pinned future **once** without blocking or parking the current thread.
pub fn poll_future_once<F: Future + ?Sized>(fut: Pin<&mut F>) -> Poll<F::Output> {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    fut.poll(&mut cx)
}

/// Default single-threaded cooperative task queue implementing [`LocalTaskSpawner`].
///
/// Never calls `std::thread::park()`. Tasks that return `Poll::Pending` remain queued until
/// driven by [`Self::poll_once`], [`Self::poll_until_stalled`], or [`Self::drive_pending`].
#[derive(Clone, Default)]
pub struct LocalTaskQueue {
    tasks: Rc<RefCell<VecDeque<LocalBoxFuture>>>,
}

impl LocalTaskQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_pending(&self) -> bool {
        !self.tasks.borrow().is_empty()
    }

    pub fn pending_count(&self) -> usize {
        self.tasks.borrow().len()
    }

    /// Performs a single non-blocking pass over all currently queued tasks.
    /// Returns `(completed_count, any_woken)`.
    pub fn poll_once(&self) -> (usize, bool) {
        struct FlagWaker(AtomicBool);
        impl Wake for FlagWaker {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
        }

        let count = self.tasks.borrow().len();
        let mut completed = 0usize;
        let mut any_woken = false;

        for _ in 0..count {
            let task = self.tasks.borrow_mut().pop_front();
            let Some(mut fut) = task else {
                break;
            };
            let flag = Arc::new(FlagWaker(AtomicBool::new(false)));
            let waker = Waker::from(flag.clone());
            let mut cx = Context::from_waker(&waker);
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(()) => {
                    completed += 1;
                }
                Poll::Pending => {
                    if flag.0.load(Ordering::Acquire) {
                        any_woken = true;
                    }
                    self.tasks.borrow_mut().push_back(fut);
                }
            }
        }

        (completed, any_woken)
    }

    /// Polls queued tasks repeatedly while tasks complete or immediately re-wake,
    /// returning as soon as all remaining tasks are genuinely waiting on external I/O or UI events.
    pub fn poll_until_stalled(&self) {
        for _ in 0..1_000 {
            let before = self.tasks.borrow().len();
            if before == 0 {
                break;
            }
            let (completed, woken) = self.poll_once();
            let after = self.tasks.borrow().len();
            if completed == 0 && !woken && after == before {
                break;
            }
        }
    }

    /// Returns a future that cooperatively polls all queued tasks using the caller's outer
    /// async executor waker until the queue becomes empty.
    pub fn drive_pending(&self) -> DrivePendingFuture {
        DrivePendingFuture {
            queue: self.clone(),
        }
    }
}

impl LocalTaskSpawner for LocalTaskQueue {
    fn spawn_local(&self, fut: LocalBoxFuture) {
        self.tasks.borrow_mut().push_back(fut);
    }
}

pub struct DrivePendingFuture {
    queue: LocalTaskQueue,
}

impl Future for DrivePendingFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        loop {
            let count = self.queue.tasks.borrow().len();
            if count == 0 {
                return Poll::Ready(());
            }
            let mut made_progress = false;
            for _ in 0..count {
                let task = self.queue.tasks.borrow_mut().pop_front();
                let Some(mut fut) = task else {
                    break;
                };
                match fut.as_mut().poll(cx) {
                    Poll::Ready(()) => {
                        made_progress = true;
                    }
                    Poll::Pending => {
                        self.queue.tasks.borrow_mut().push_back(fut);
                    }
                }
            }
            if !made_progress {
                if self.queue.tasks.borrow().is_empty() {
                    return Poll::Ready(());
                }
                return Poll::Pending;
            }
        }
    }
}

//! Locks that outlive a panic.
//!
//! A `std::sync` lock is poisoned when a thread panics while holding it, and `.lock().unwrap()` then panics in every
//! later caller. The node keeps its state for tabs, asks, walks and the chain in process-wide locks, so one panicking
//! request poisoned the lock it held, and each request after it that touched the same state panicked as well, until
//! the node restarted. A guard taken here ignores the poison and hands back the state as the panicking thread left it.
//! Every value kept behind these locks stays usable after a partial update: a list may lack an entry it was about to
//! gain, and the next caller rebuilds or retries it, as it would after a restart.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// `lock()` for a `Mutex`, without poisoning.
pub trait Locked<T: ?Sized> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `read()` and `write()` for an `RwLock`, without poisoning.
pub trait Shared<T: ?Sized> {
    fn reading(&self) -> RwLockReadGuard<'_, T>;
    fn writing(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> Shared<T> for RwLock<T> {
    fn reading(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn writing(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poison<T: Send + Sync>(m: &'static Mutex<T>) {
        let _ = std::thread::spawn(move || {
            let _held = m.lock();
            panic!("a request panics while it holds the lock");
        })
        .join();
        assert!(m.is_poisoned());
    }

    #[test]
    fn a_lock_a_panic_poisoned_still_opens() {
        static LIST: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        LIST.locked().push(1);
        poison(&LIST);
        LIST.locked().push(2);
        assert_eq!(*LIST.locked(), vec![1, 2]);
    }

    #[test]
    fn a_shared_lock_a_panic_poisoned_still_reads_and_writes() {
        static ON: RwLock<bool> = RwLock::new(false);
        let _ = std::thread::spawn(|| {
            let _held = ON.write();
            panic!("a writer panics");
        })
        .join();
        assert!(ON.is_poisoned());
        *ON.writing() = true;
        assert!(*ON.reading());
    }
}

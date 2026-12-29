//! WebKit identifies a main-frame load with the same WKNavigation object in
//! its start, commit and terminal callbacks. Only the latest load may finish
//! the tab's spinner. Even after the callback a new request can arrive before
//! the browser drains the event queue.

use std::cell::Cell;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Requested(usize),
    Provisional(usize),
    Committed(usize),
    Aborted,
    Failed(u64),
}

#[derive(Default)]
pub(super) struct Navigation {
    phase: Cell<Phase>,
    superseded: Cell<Option<usize>>,
    serial: Cell<u64>,
    committed: Cell<bool>,
}

impl Navigation {
    pub fn supersede(&self) {
        if let Phase::Requested(id) = self.phase.replace(Phase::Idle) {
            self.superseded.set(Some(id));
        }
    }

    pub fn request(&self, id: usize) {
        self.supersede();
        if self.superseded.get() == Some(id) {
            self.superseded.set(None);
        }
        self.phase.set(Phase::Requested(id));
    }

    pub fn start(&self, id: usize) -> bool {
        // Ignore WebKit's initial empty document and any provisional start
        // already in flight when the host explicitly requested a newer URL.
        // A same-document request may never start a provisional load. It
        // mustn't suppress the next link clicked inside the document.
        if id == 0 || self.superseded.take() == Some(id) {
            return false;
        }
        self.phase.set(Phase::Provisional(id));
        true
    }

    pub fn is_current(&self, id: usize) -> bool {
        matches!(self.phase.get(), Phase::Requested(n) | Phase::Provisional(n) | Phase::Committed(n) if n == id)
    }

    pub fn is_provisional(&self) -> bool {
        matches!(self.phase.get(), Phase::Provisional(_))
    }

    pub fn commit(&self, id: usize) -> bool {
        if !self.is_current(id) {
            return false;
        }
        self.committed.set(true);
        self.phase.set(Phase::Committed(id));
        true
    }

    pub fn has_page(&self) -> bool {
        self.committed.get()
    }

    pub fn crash(&self) {
        self.committed.set(false);
        self.supersede();
    }

    pub fn finish(&self, id: usize) -> bool {
        if !self.is_current(id) {
            return false;
        }
        self.phase.set(Phase::Idle);
        true
    }

    pub fn fail(&self, id: usize) -> Option<u64> {
        if !self.finish(id) {
            return None;
        }
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        self.phase.set(Phase::Failed(serial));
        Some(serial)
    }

    pub fn take_failure(&self, serial: u64) -> bool {
        if self.phase.get() != Phase::Failed(serial) {
            return false;
        }
        self.supersede();
        true
    }

    pub fn stop(&self) -> bool {
        if !matches!(self.phase.get(), Phase::Requested(_) | Phase::Provisional(_) | Phase::Committed(_)) {
            return false;
        }
        self.supersede();
        self.phase.set(Phase::Aborted);
        true
    }

    pub fn take_abort(&self) -> bool {
        if self.phase.get() != Phase::Aborted {
            return false;
        }
        self.supersede();
        true
    }
}

pub(super) fn is_cancellation(domain: &str, code: isize) -> bool {
    // WebKit also interrupts navigation when handing a response to a
    // download (102) or a plug-in (204). Neither is a failed page.
    matches!((domain, code), ("NSURLErrorDomain", -999) | ("WebKitErrorDomain", 102 | 204))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_requests_ignore_the_initial_document_and_stale_starts() {
        let nav = Navigation::default();
        assert!(!nav.start(0));
        nav.request(1);
        nav.request(2);
        assert!(!nav.start(1));
        assert!(!nav.finish(1));
        assert!(!nav.commit(0));
        assert!(nav.start(2));
        assert!(nav.commit(2));
        assert!(nav.finish(2));
        nav.request(3);
        assert!(nav.stop());
        assert!(nav.take_abort());
        assert!(!nav.start(3));
        nav.request(4);
        assert!(nav.start(5));
        assert!(nav.finish(5));
    }

    #[test]
    fn handing_off_a_download_keeps_the_previous_page() {
        let nav = Navigation::default();
        nav.start(1);
        nav.commit(1);
        assert!(!nav.is_provisional());
        nav.finish(1);
        nav.start(2);
        assert!(nav.is_provisional());
        assert!(nav.stop());
        assert!(nav.take_abort());
        assert!(nav.has_page());
        assert!(!nav.is_provisional());
        assert_eq!(nav.fail(2), None);
    }

    #[test]
    fn late_webkit_callbacks_cannot_end_a_replacement_load() {
        let nav = Navigation::default();
        nav.start(1);
        nav.start(2);
        assert!(!nav.commit(1));
        assert!(!nav.finish(1));
        assert_eq!(nav.fail(1), None);
        assert!(!nav.has_page());
        assert!(nav.commit(2));
        assert!(nav.finish(2));
        assert_eq!(nav.fail(2), None);
        assert!(nav.has_page());
    }

    #[test]
    fn failures_are_consumed_once_and_preserve_an_existing_page() {
        let nav = Navigation::default();
        nav.start(1);
        let first = nav.fail(1).unwrap();
        assert!(!nav.has_page());
        nav.start(2);
        assert!(nav.commit(2));
        assert!(nav.finish(2));
        nav.start(3);
        let last = nav.fail(3).unwrap();
        assert!(!nav.take_failure(first));
        assert!(nav.take_failure(last));
        assert!(!nav.take_failure(last));
        assert!(nav.has_page());
        nav.crash();
        assert!(!nav.has_page());
    }

    #[test]
    fn stop_does_not_need_a_failure_callback_and_cannot_cancel_a_retry() {
        let nav = Navigation::default();
        nav.start(1);
        assert!(nav.stop());
        assert_eq!(nav.fail(1), None);
        assert!(nav.take_abort());
        assert!(!nav.take_abort());
        nav.start(2);
        assert!(nav.stop());
        nav.start(3);
        assert!(!nav.take_abort());
        assert!(nav.finish(3));
    }

    #[test]
    fn network_errors_are_distinct_from_downloads_and_cancellations() {
        assert!(is_cancellation("NSURLErrorDomain", -999));
        assert!(is_cancellation("WebKitErrorDomain", 102));
        assert!(!is_cancellation("NSURLErrorDomain", -1009));
        assert!(!is_cancellation("OtherDomain", 102));
    }
}

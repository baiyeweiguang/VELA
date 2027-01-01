use std::collections::HashSet;
thread_local! {
    static READING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static READS: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::default();
}

// Keep inactive execution on the same fast path, including per-sample calls.
#[inline]
pub(crate) fn observe(_scope: usize, name: &str) {
    if READING.get() {
        READS.with_borrow_mut(|set| {
            if !set.contains(name) {
                set.insert(name.to_owned());
            }
        });
    }
}

pub(super) fn start() {
    READS.with_borrow_mut(HashSet::clear);
    READING.set(true);
}

pub(super) fn stop(names: &indexmap::IndexSet<String>) -> Vec<String> {
    READING.set(false);
    READS.with_borrow(|reads| {
        names
            .iter()
            .filter(|name| reads.contains(*name))
            .cloned()
            .collect()
    })
}
